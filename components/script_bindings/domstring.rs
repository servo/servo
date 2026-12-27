/* This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/. */

#![allow(clippy::non_canonical_partial_ord_impl)]
use std::borrow::{Cow, ToOwned};
use std::cell::{OnceCell, Ref, RefCell, RefMut};
use std::default::Default;
use std::ops::Deref;
use std::ptr::{self, NonNull};
use std::str::FromStr;
use std::sync::{Arc, LazyLock};
use std::{fmt, slice, str};

use html5ever::{LocalName, Namespace};
use js::context::{JSContext, NoGC};
use js::conversions::{ToJSValConvertible, jsstr_to_string};
use js::gc::{Handle, HandleValue, MutableHandleValue};
use js::jsapi::{
    Heap, JS_DeprecatedStringHasLatin1Chars, JS_GetLatin1StringCharsAndLength, JSString,
};
use js::jsval::StringValue;
use js::rust::wrappers2::JS_GetTwoByteStringCharsAndLength;
use js::rust::{Runtime, Trace};
use malloc_size_of::MallocSizeOfOps;
use num_traits::{ToPrimitive, Zero};
use regex::Regex;
use servo_base::text::{AssumeUnder4GB, Utf8CodeUnits, Utf16CodeUnits};
use style::Atom;
use style::str::HTML_SPACE_CHARACTERS;
use zeroize::Zeroize;

use crate::trace::RootedTraceableBox;

const ASCII_END: u8 = 0x7E;
const ASCII_CAPITAL_A: u8 = 0x41;
const ASCII_CAPITAL_Z: u8 = 0x5A;
const ASCII_LOWERCASE_A: u8 = 0x61;
const ASCII_LOWERCASE_Z: u8 = 0x7A;
const ASCII_TAB: u8 = 0x09;
const ASCII_NEWLINE: u8 = 0x0A;
const ASCII_FORMFEED: u8 = 0x0C;
const ASCII_CR: u8 = 0x0D;
const ASCII_SPACE: u8 = 0x20;

/// Return the Latin1 string bytes of the given `JSString`. As a garbage collection
/// can move or collect this string's buffer, the returned slice must be bound to the
/// lifetime of a provided `NoGC` parameter. This function will never GC.
///
/// # Safety
///
/// `string.get()` must be non-null and have Latin1 characters. The resulting slice is
/// guaranteed to live as long as no garbage collection operation happens. Afterwards this
/// pointer can point to arbitrary memory. Callers should enforce this using `NoGC`. It is
/// essential for callers that this function not trigger a garbage collection.
unsafe fn get_latin1_string_bytes<'a>(string: Handle<'a, *mut JSString>) -> &'a [u8] {
    let string = string.get();
    debug_assert!(!string.is_null());
    let mut length = 0;
    unsafe {
        let chars = JS_GetLatin1StringCharsAndLength(
            Runtime::get().expect("JS runtime has shut down").as_ptr(),
            ptr::null(),
            string,
            &mut length,
        );
        assert!(!chars.is_null());
        slice::from_raw_parts(chars, length)
    }
}

/// A type representing the underlying encoded bytes of a [`DOMString`].
pub enum EncodedBytes<'a> {
    /// These bytes are Latin1 encoded.
    Latin1((&'a NoGC, Ref<'a, [u8]>)),
    /// These bytes are UTF-8 encoded.
    Utf8((&'a NoGC, Ref<'a, [u8]>)),
}

impl EncodedBytes<'_> {
    /// Return a reference to the raw bytes of this [`EncodedBytes`] without any information about
    /// the underlying encoding.
    pub fn bytes(&self) -> &[u8] {
        match self {
            Self::Latin1(bytes) => &bytes.1,
            Self::Utf8(bytes) => &bytes.1,
        }
    }

    /// Return whether or not there is any data in this collection of bytes.
    pub fn is_empty(&self) -> bool {
        self.bytes().is_empty()
    }
}

#[derive(Clone, Debug)]
enum AtomTypes {
    LocalName(LocalName),
    Stylo(stylo_atoms::Atom),
    Namespace(web_atoms::Namespace),
    Prefix(web_atoms::Prefix),
}

impl From<LocalName> for AtomTypes {
    fn from(value: LocalName) -> Self {
        AtomTypes::LocalName(value)
    }
}

impl From<stylo_atoms::Atom> for AtomTypes {
    fn from(value: stylo_atoms::Atom) -> Self {
        AtomTypes::Stylo(value)
    }
}

impl From<web_atoms::Namespace> for AtomTypes {
    fn from(value: web_atoms::Namespace) -> Self {
        AtomTypes::Namespace(value)
    }
}

impl From<web_atoms::Prefix> for AtomTypes {
    fn from(value: web_atoms::Prefix) -> Self {
        AtomTypes::Prefix(value)
    }
}

impl AsRef<str> for AtomTypes {
    fn as_ref(&self) -> &str {
        match self {
            AtomTypes::LocalName(atom) => atom.as_str(),
            AtomTypes::Stylo(atom) => atom.as_str(),
            AtomTypes::Namespace(atom) => atom.as_str(),
            AtomTypes::Prefix(atom) => atom.as_str(),
        }
    }
}

#[derive(Zeroize)]
#[cfg_attr(crown, crown::unrooted_must_root_lint::must_root)]
enum DOMStringType {
    /// A simple rust string
    Rust(String),
    /// A JS String stored in mozjs.
    #[zeroize(skip)]
    JSString(Box<Heap<*mut JSString>>),
    #[cfg(test)]
    /// This is used for testing of the bindings to give
    /// a raw u8 Latin1 encoded string without having a js engine.
    Latin1Vec(Vec<u8>),
    #[zeroize(skip)] // static strings will never have secrets.
    RustStatic(&'static str),
    #[zeroize(skip)]
    Atom(AtomTypes),
}

impl Clone for DOMStringType {
    fn clone(&self) -> Self {
        match self {
            Self::Rust(arg0) => Self::Rust(arg0.clone()),
            Self::JSString(rooted_box) => Self::JSString(Heap::boxed(rooted_box.get())),
            #[cfg(test)]
            Self::Latin1Vec(arg0) => Self::Latin1Vec(arg0.clone()),
            Self::RustStatic(arg0) => Self::RustStatic(arg0),
            Self::Atom(atom) => Self::Atom(atom.clone()),
        }
    }
}

impl Default for DOMStringType {
    fn default() -> Self {
        Self::Rust(Default::default())
    }
}

impl DOMStringType {
    /// Warning:
    /// This function does not check and just returns the raw bytes of the string,
    /// whether they are utf8 or latin1.
    /// The caller needs to take care that these make sense in context.
    ///
    /// # Safety
    ///
    /// The returned slice is only guaranteed to be valid until garbage collection happens.
    /// Afterwards it can point to arbitrary memory.
    unsafe fn as_raw_bytes(&self) -> &[u8] {
        match self {
            DOMStringType::Rust(s) => s.as_bytes(),
            DOMStringType::JSString(heap) => unsafe {
                get_latin1_string_bytes(Handle::from_raw(heap.handle()))
            },
            #[cfg(test)]
            DOMStringType::Latin1Vec(items) => items,
            DOMStringType::RustStatic(s) => s.as_bytes(),
            DOMStringType::Atom(s) => s.as_ref().as_bytes(),
        }
    }

    fn ensure_rust_string(&mut self) -> &mut String {
        let new_string = match self {
            DOMStringType::Rust(string) => return string,
            DOMStringType::JSString(rooted_traceable_box) => {
                let cx = unsafe { JSContext::get_from_thread() };
                let cx = cx.as_ref().expect("JS runtime has shut down");
                unsafe { jsstr_to_string(cx, NonNull::new(rooted_traceable_box.get()).unwrap()) }
            },
            #[cfg(test)]
            DOMStringType::Latin1Vec(items) => {
                let mut v = vec![0; items.len() * 2];
                let real_size =
                    encoding_rs::mem::convert_latin1_to_utf8(items.as_slice(), v.as_mut_slice());
                v.truncate(real_size);

                // Safety: convert_latin1_to_utf8 converts the raw bytes to utf8 and the
                // buffer is the size specified in the documentation, so this should be safe.
                unsafe { String::from_utf8_unchecked(v) }
            },
            // Currently because we return a `&mut String` we need to own the string.
            DOMStringType::RustStatic(s) => s.to_owned(),
            DOMStringType::Atom(s) => s.as_ref().to_owned(),
        };
        *self = DOMStringType::Rust(new_string);
        self.ensure_rust_string()
    }
}

/// A reference to a Rust `str` of UTF-8 encoded bytes, used to get a Rust
/// string from a [`DOMString`].
#[derive(Debug)]
pub struct StringView<'a>(Ref<'a, str>);

impl StringView<'_> {
    pub fn split_html_space_characters(&self) -> impl Iterator<Item = &str> {
        self.split(HTML_SPACE_CHARACTERS)
            .filter(|string| !string.is_empty())
    }
}

impl From<StringView<'_>> for String {
    fn from(string_view: StringView<'_>) -> Self {
        string_view.0.to_string()
    }
}

impl Deref for StringView<'_> {
    type Target = str;
    fn deref(&self) -> &str {
        &(self.0)
    }
}

impl AsRef<str> for StringView<'_> {
    fn as_ref(&self) -> &str {
        &(self.0)
    }
}

impl PartialEq for StringView<'_> {
    fn eq(&self, other: &Self) -> bool {
        self.0.eq(&*(other.0))
    }
}

impl PartialEq<&str> for StringView<'_> {
    fn eq(&self, other: &&str) -> bool {
        self.0.eq(*other)
    }
}

impl Eq for StringView<'_> {}

impl PartialOrd for StringView<'_> {
    fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
        self.0.partial_cmp(&**other)
    }
}

impl Ord for StringView<'_> {
    fn cmp(&self, other: &Self) -> std::cmp::Ordering {
        self.0.cmp(other)
    }
}

/// Safety comment:
///
/// This method will _not_ trace the pointer if the rust string exists.
/// The js string could be garbage collected and, hence, violating this
/// could lead to undefined behavior
unsafe impl Trace for DOMStringType {
    unsafe fn trace(&self, tracer: *mut js::jsapi::JSTracer) {
        unsafe {
            match self {
                DOMStringType::Rust(_s) => {},
                DOMStringType::JSString(rooted_traceable_box) => rooted_traceable_box.trace(tracer),
                #[cfg(test)]
                DOMStringType::Latin1Vec(_s) => {},
                DOMStringType::RustStatic(_) => {},
                DOMStringType::Atom(_) => {},
            }
        }
    }
}

impl malloc_size_of::MallocSizeOf for DOMStringType {
    fn size_of(&self, ops: &mut MallocSizeOfOps) -> usize {
        match self {
            DOMStringType::Rust(s) => s.size_of(ops),
            DOMStringType::JSString(_rooted_traceable_box) => {
                // Managed by JS Engine
                0
            },
            #[cfg(test)]
            DOMStringType::Latin1Vec(s) => s.size_of(ops),
            DOMStringType::RustStatic(_s) => 0,
            DOMStringType::Atom(_) => 0,
        }
    }
}

impl std::fmt::Debug for DOMStringType {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            DOMStringType::Rust(s) => f.debug_struct("DOMString").field("rust_string", s).finish(),
            DOMStringType::JSString(_rooted_traceable_box) => f.debug_struct("DOMString").finish(),
            #[cfg(test)]
            DOMStringType::Latin1Vec(s) => f
                .debug_struct("DOMString")
                .field("latin1_string", s)
                .finish(),
            DOMStringType::RustStatic(s) => f
                .debug_struct("DOMString")
                .field("static_string", s)
                .finish(),
            DOMStringType::Atom(s) => f.debug_struct("DOMString").field("atom", s).finish(),
        }
    }
}

////// A DOMString.
///
/// This type corresponds to the [`DOMString`] type in WebIDL.
///
/// [`DOMString`]: https://webidl.spec.whatwg.org/#idl-DOMString
///
/// Conceptually, a DOMString has the same value space as a JavaScript String,
/// i.e., an array of 16-bit *code units* representing UTF-16, potentially with
/// unpaired surrogates present (also sometimes called WTF-16).
///
/// However, Rust `String`s are guaranteed to be valid UTF-8, and as such have
/// a *smaller value space* than WTF-16 (i.e., some JavaScript String values
/// can not be represented as a Rust `String`). This introduces the question of
/// what to do with values being passed from JavaScript to Rust that contain
/// unpaired surrogates.
///
/// The hypothesis is that it does not matter much how exactly those values are
/// transformed, because  passing unpaired surrogates into the DOM is very rare.
/// Instead Servo will replace the unpaired surrogate by a U+FFFD replacement
/// character.
///
/// Currently, the lack of crash reports about this issue provides some
/// evidence to support the hypothesis. This evidence will hopefully be used to
/// convince other browser vendors that it would be safe to replace unpaired
/// surrogates at the boundary between JavaScript and native code. (This would
/// unify the `DOMString` and `USVString` types, both in the WebIDL standard
/// and in Servo.)
///
/// Note: the above appears refuted by the needs of `dom/encoding`.
///
/// This string class will keep either the Reference to the mozjs object alive
/// or will have an internal rust string.
/// We currently default to doing most of the string operation on the rust side.
/// You should use `str()` to get the Rust string (represented by a `StringView`
/// which you can deref to a `&str`). You should assume that this conversion is
/// expensive. For now, you should assume that all the functions incur this
/// conversion cost.
#[repr(transparent)]
#[derive(Clone, Debug, Default, MallocSizeOf, JSTraceable)]
#[cfg_attr(crown, crown::unrooted_must_root_lint::must_root)]
pub struct TracedDOMString(RefCell<DOMStringType>);

/// The storage of a [`DOMString`]. Only a string that holds a JS string needs to be rooted, so the
/// others aren't registered as traceables.
#[derive(JSTraceable, MallocSizeOf)]
#[cfg_attr(crown, crown::unrooted_must_root_lint::must_root)]
enum DOMStringStorage {
    /// A string that doesn't hold a JS string. It can never change to hold one since [`DOMString`] doesn't
    /// implement `DerefMut`.
    Unrooted(TracedDOMString),
    /// A string that holds a JS string, which is rooted while the [`DOMString`] lives.
    Rooted(RootedTraceableBox<TracedDOMString>),
}

/// Unlike a [`TracedDOMString`], a `DOMString` doesn't need to be rooted: it roots its string
/// itself when that holds a JS string.
#[derive(MallocSizeOf, JSTraceable)]
#[cfg_attr(crown, crown::unrooted_must_root_lint::allow_unrooted_interior)]
pub struct DOMString(DOMStringStorage);

impl std::fmt::Debug for DOMString {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_tuple("DOMString").field(&**self).finish()
    }
}

impl Deref for DOMString {
    type Target = TracedDOMString;

    fn deref(&self) -> &Self::Target {
        match &self.0 {
            DOMStringStorage::Unrooted(string) => string,
            DOMStringStorage::Rooted(string) => string,
        }
    }
}

impl Clone for DOMString {
    fn clone(&self) -> Self {
        (**self).clone().root()
    }
}

impl Default for DOMString {
    fn default() -> Self {
        DOMString::new()
    }
}

impl DOMString {
    /// Creates a new `DOMString`.
    pub fn new() -> DOMString {
        TracedDOMString::default().root()
    }

    /// Converts a value to a string and put it into a [`DOMString`].
    /// If the string can be encoded in latin1, just take the reference
    /// to the JSString. Otherwise do the conversion to utf8 now.
    /// <https://webidl.spec.whatwg.org/#js-DOMString>
    pub fn from_js_string(
        cx: &mut JSContext,
        value: HandleValue,
    ) -> Result<DOMString, DOMStringErrorType> {
        // Step 1: If V is null
        // and the conversion is to an IDL type associated
        // with the [LegacyNullToEmptyString] extended attribute,
        // then return the DOMString value that represents the empty string.
        // TODO.

        // Step 2: Let x be ? ToString(V).
        // Step 3: Return the IDL DOMString value that represents the same sequence of
        // code units as the one the JavaScript String value x represents.
        // Note: this implementation does not preserve the same sequence of code units.
        rooted!(&in(cx) let string_ptr = unsafe { js::rust::ToString(cx, value) });
        unsafe { DOMString::from_raw_js_string(cx, *string_ptr) }
    }

    /// Takes a raw `*mut JSString` and creates a [`DOMString`] out of it. Prefer [`DOMString::from_js_string`] if you have a `HandleValue`.
    /// Seee [`DOMString::from_js_string`] for more detail.
    ///
    /// # Safety
    ///
    /// *mut JSString needs to point to a valid JSString.
    #[cfg_attr(crown, expect(crown::unrooted_must_root))]
    pub unsafe fn from_raw_js_string(
        cx: &JSContext,
        string_ptr: *mut JSString,
    ) -> Result<DOMString, DOMStringErrorType> {
        if string_ptr.is_null() {
            debug!("ToString failed");
            Err(DOMStringErrorType::JSConversionError)
        } else {
            let latin1 = unsafe { js::jsapi::JS_DeprecatedStringHasLatin1Chars(string_ptr) };
            let inner = if latin1 {
                let h = Heap::boxed(string_ptr);
                DOMStringType::JSString(h)
            } else {
                // We need to convert the string anyway as it is not just latin1
                DOMStringType::Rust(unsafe {
                    jsstr_to_string(cx, NonNull::new(string_ptr).unwrap())
                })
            };
            Ok(TracedDOMString(RefCell::new(inner)).root())
        }
    }

    /// Creates a DOMString from a `&'static str` reference. More efficient than allocating the string.
    pub fn from_static(s: &'static str) -> DOMString {
        TracedDOMString(RefCell::new(DOMStringType::RustStatic(s))).root()
    }

    #[cfg_attr(crown, expect(crown::unrooted_must_root))]
    pub fn traced(self) -> TracedDOMString {
        match self.0 {
            DOMStringStorage::Unrooted(string) => string,
            DOMStringStorage::Rooted(string) => *string.into_box(),
        }
    }

    pub fn str(&self) -> StringView<'_> {
        (**self).str()
    }

    /// The [`TracedDOMString`] of this string, for the methods below that change it.
    fn inner_mut(&mut self) -> &mut TracedDOMString {
        match &mut self.0 {
            DOMStringStorage::Unrooted(string) => string,
            DOMStringStorage::Rooted(string) => string,
        }
    }

    /// See [`TracedDOMString::clear`].
    pub fn clear(&mut self) {
        self.inner_mut().clear();
    }

    /// See [`TracedDOMString::make_ascii_lowercase`].
    pub fn make_ascii_lowercase(&mut self) {
        self.inner_mut().make_ascii_lowercase();
    }

    /// See [`TracedDOMString::push_str`].
    pub fn push_str(&mut self, string_to_push: &str) {
        self.inner_mut().push_str(string_to_push);
    }

    /// See [`TracedDOMString::strip_leading_and_trailing_ascii_whitespace`].
    pub fn strip_leading_and_trailing_ascii_whitespace(&mut self) {
        self.inner_mut()
            .strip_leading_and_trailing_ascii_whitespace();
    }

    /// See [`TracedDOMString::set_best_representation_of_the_floating_point_number`].
    pub fn set_best_representation_of_the_floating_point_number(&mut self) {
        self.inner_mut()
            .set_best_representation_of_the_floating_point_number();
    }

    /// See [`TracedDOMString::strip_newlines`].
    pub fn strip_newlines(&mut self) {
        self.inner_mut().strip_newlines();
    }

    /// See [`TracedDOMString::normalize_newlines`].
    pub fn normalize_newlines(&mut self) {
        self.inner_mut().normalize_newlines();
    }
}

#[derive(Debug)]
pub enum DOMStringErrorType {
    JSConversionError,
}

impl From<String> for TracedDOMString {
    fn from(string: String) -> Self {
        TracedDOMString(RefCell::new(DOMStringType::Rust(string)))
    }
}

impl TracedDOMString {
    #[cfg_attr(crown, expect(crown::unrooted_must_root))]
    pub fn root(self) -> DOMString {
        if matches!(*self.0.borrow(), DOMStringType::JSString(..)) {
            return DOMString(DOMStringStorage::Rooted(RootedTraceableBox::from_box(
                Box::new(self),
            )));
        }
        DOMString(DOMStringStorage::Unrooted(self))
    }

    /// Transforms the internal storage of this [`DOMString`] into a Rust string if it is not
    /// yet one. This will make a copy of the underlying string data.
    fn ensure_rust_string(&self) -> RefMut<'_, String> {
        let inner = self.0.borrow_mut();
        RefMut::map(inner, |inner| inner.ensure_rust_string())
    }

    /// Debug the current  state of the string without modifying it.
    #[expect(unused)]
    fn debug_js(&self, cx: &JSContext) {
        match *self.0.borrow() {
            DOMStringType::Rust(ref s) => info!("Rust String ({})", s),
            DOMStringType::JSString(ref rooted_traceable_box) => {
                let s = unsafe {
                    jsstr_to_string(cx, NonNull::new(rooted_traceable_box.get()).unwrap())
                };
                info!("JSString ({})", s);
            },
            #[cfg(test)]
            DOMStringType::Latin1Vec(ref items) => info!("Latin1 string"),
            DOMStringType::RustStatic(s) => info!("Static Rust String ({})", s),
            DOMStringType::Atom(ref s) => info!("Atom String ({:?})", s),
        }
    }

    /// Returns the underlying rust string.
    pub fn str(&self) -> StringView<'_> {
        {
            let inner = self.0.borrow();
            if matches!(&*inner, DOMStringType::Rust(..)) {
                return StringView(Ref::map(inner, |inner| match inner {
                    DOMStringType::Rust(string) => string.as_str(),
                    _ => unreachable!("Guaranteed by condition above"),
                }));
            }
        }

        self.ensure_rust_string();
        self.str()
    }

    /// Return the [`EncodedBytes`] of this [`DOMString`]. This returns the original encoded
    /// bytes of the string without doing any conversions.
    pub fn encoded_bytes<'a>(&'a self, no_gc: &'a NoGC) -> EncodedBytes<'a> {
        let inner = self.0.borrow();
        // The lifetime of the `EncodedBytes` struct is bound by the lifetime of the `NoGC` token.
        match &*inner {
            DOMStringType::Rust(..) | DOMStringType::RustStatic(..) => EncodedBytes::Utf8((
                no_gc,
                Ref::map(inner, |inner| unsafe { inner.as_raw_bytes() }),
            )),
            DOMStringType::JSString(..) => EncodedBytes::Latin1((
                no_gc,
                Ref::map(inner, |inner| unsafe { inner.as_raw_bytes() }),
            )),
            #[cfg(test)]
            DOMStringType::Latin1Vec(..) => EncodedBytes::Latin1((
                no_gc,
                Ref::map(inner, |inner| unsafe { inner.as_raw_bytes() }),
            )),
            DOMStringType::Atom(_) => EncodedBytes::Utf8((
                no_gc,
                Ref::map(inner, |inner| unsafe { inner.as_raw_bytes() }),
            )),
        }
    }

    pub fn clear(&mut self) {
        let mut inner = self.0.borrow_mut();
        let DOMStringType::Rust(string) = &mut *inner else {
            *inner = DOMStringType::Rust(String::new());
            return;
        };
        string.clear();
    }

    pub fn is_empty(&self) -> bool {
        // This is safe as the bytes do not leave this function and no gc can happen.
        let no_gc = unsafe { NoGC::new() };
        self.encoded_bytes(&no_gc).is_empty()
    }

    /// The length of this string in UTF-8 code units, each one being one byte in size.
    /// This method is the same as [`DOMString::len`], but the result is wrapped in a
    /// `Utf8CodeUnits` to be used in code that mixes different kinds of offsets.
    ///
    /// Note: This is different than the number of Unicode characters (or code points). A
    /// character may require multiple UTF-8 code units.
    pub fn len_utf8(&self) -> Utf8CodeUnits {
        // TODO: add a check that DOMString values never exceed 2 GiB?
        // This is safe as the bytes do not leave this function and no GC can happen.
        let no_gc = unsafe { NoGC::new() };
        Utf8CodeUnits(match self.encoded_bytes(&no_gc) {
            EncodedBytes::Utf8(bytes) => bytes.1.len() as u32,
            EncodedBytes::Latin1(bytes) => bytes
                .1
                .iter()
                // Latin-1 bytes 0x00 to 0x7F are ASCII-compatible and UTF-8-compatible
                // Latin-1 bytes 0x80 to 0xFF convert to two-byte UTF-8 sequences
                .map(|&byte| if byte < 128 { 1 } else { 2 })
                .sum::<u32>(),
        })
    }

    /// Returns a length for “is small” heuristics, whose precise definition does not matter
    pub fn len_utf8_or_latin1(&self) -> usize {
        // This is safe as the bytes do not leave this function and no GC can happen.
        let no_gc = unsafe { NoGC::new() };
        match self.encoded_bytes(&no_gc) {
            EncodedBytes::Utf8(bytes) => bytes.1.len(),
            EncodedBytes::Latin1(bytes) => bytes.1.len(),
        }
    }

    /// The length of this string in UTF-16 code units, each one being one two bytes in size.
    ///
    /// Note: This is different than the number of Unicode characters (or code points). A
    /// character may require multiple UTF-16 code units.
    pub fn len_utf16(&self) -> Utf16CodeUnits {
        // This is safe as the bytes do not leave this function and no GC can happen.
        let no_gc = unsafe { NoGC::new() };
        match self.encoded_bytes(&no_gc) {
            // All Latin-1 characters encode to a single UTF-16 code unit.
            EncodedBytes::Latin1(bytes) => Utf16CodeUnits(bytes.1.len() as u32),
            // TODO: add a check that DOMString values never exceed 2 GiB?
            // SAFETY: These are the bytes of a UTF-8 string, so they can be interpreted as UTF-8.
            EncodedBytes::Utf8(bytes) => Utf16CodeUnits::length_of(AssumeUnder4GB, unsafe {
                str::from_utf8_unchecked(&bytes.1)
            }),
        }
    }

    /// This works the same as `make_ascii_lowercase` on std::string. This means that any character in [A-Z]
    /// will be transformed to lower case but other characters stay the same (either ASCII or not ASCII).
    pub fn make_ascii_lowercase(&mut self) {
        // Only convert a JavaScript string to a Rust string if it has characters to lowercase.
        // Both Latin-1 and UTF-8 encode [A-Z] as the same bytes, which can't be part of other
        // UTF-8 characters.
        let has_ascii_uppercase = {
            // This is safe as the bytes do not leave this block and no GC can happen.
            let no_gc = unsafe { NoGC::new() };
            self.encoded_bytes(&no_gc)
                .bytes()
                .iter()
                .any(u8::is_ascii_uppercase)
        };
        if has_ascii_uppercase {
            self.0
                .borrow_mut()
                .ensure_rust_string()
                .make_ascii_lowercase();
        }
    }

    pub fn push_str(&mut self, string_to_push: &str) {
        self.0
            .borrow_mut()
            .ensure_rust_string()
            .push_str(string_to_push);
    }

    /// <https://infra.spec.whatwg.org/#strip-leading-and-trailing-ascii-whitespace>
    pub fn strip_leading_and_trailing_ascii_whitespace(&mut self) {
        if self.is_empty() {
            return;
        }

        let mut inner = self.0.borrow_mut();
        let string = inner.ensure_rust_string();
        let trailing_whitespace_len = string
            .trim_end_matches(|character: char| character.is_ascii_whitespace())
            .len();
        string.truncate(trailing_whitespace_len);
        if string.is_empty() {
            return;
        }

        let first_non_whitespace = string
            .find(|character: char| !character.is_ascii_whitespace())
            .unwrap();
        string.replace_range(0..first_non_whitespace, "");
    }

    /// <https://html.spec.whatwg.org/multipage/#valid-floating-point-number>
    pub fn is_valid_floating_point_number_string(&self) -> bool {
        is_valid_floating_point_number_string(self.0.borrow_mut().ensure_rust_string()) &&
            self.parse_floating_point_number().is_some()
    }

    pub fn parse<T: FromStr>(&self) -> Result<T, <T as FromStr>::Err> {
        self.with_str_reference(|string| string.parse::<T>())
    }

    /// <https://html.spec.whatwg.org/multipage/#rules-for-parsing-floating-point-number-values>
    pub fn parse_floating_point_number(&self) -> Option<f64> {
        self.with_str_reference(parse_floating_point_number)
    }

    /// <https://html.spec.whatwg.org/multipage/#best-representation-of-the-number-as-a-floating-point-number>
    pub fn set_best_representation_of_the_floating_point_number(&mut self) {
        if let Some(val) = self.parse_floating_point_number() {
            // [tc39] Step 2: If x is either +0 or -0, return "0".
            let parsed_value = if val.is_zero() { 0.0_f64 } else { val };

            *self.0.borrow_mut() = DOMStringType::Rust(parsed_value.to_string());
        }
    }

    pub fn to_lowercase(&self) -> String {
        self.with_str_reference(str::to_lowercase)
    }

    pub fn to_uppercase(&self) -> String {
        self.with_str_reference(|s| s.to_uppercase())
    }

    pub fn strip_newlines(&mut self) {
        // > To strip newlines from a string, remove any U+000A LF and U+000D CR code
        // > points from the string.
        self.0
            .borrow_mut()
            .ensure_rust_string()
            .retain(|character| character != '\r' && character != '\n');
    }

    /// Normalize newlines according to <https://infra.spec.whatwg.org/#normalize-newlines>.
    pub fn normalize_newlines(&mut self) {
        // > To normalize newlines in a string, replace every U+000D CR U+000A LF code point
        // > pair with a single U+000A LF code point, and then replace every remaining
        // > U+000D CR code point with a U+000A LF code point.
        let mut inner = self.0.borrow_mut();
        let string = inner.ensure_rust_string();
        *string = string.replace("\r\n", "\n").replace("\r", "\n")
    }

    #[cfg_attr(crown, expect(crown::unrooted_must_root))]
    pub fn replace(self, needle: &str, replace_char: &str) -> DOMString {
        let new_string = self.str().to_owned();
        TracedDOMString(RefCell::new(DOMStringType::Rust(
            new_string.replace(needle, replace_char),
        )))
        .root()
    }

    /// Pattern is not yet stable in rust, hence, we need different methods for str and char
    pub fn starts_with(&self, c: char) -> bool {
        if !c.is_ascii() {
            self.str().starts_with(c)
        } else {
            // As this is an ASCII character, it is guaranteed to be a single byte, no matter if the
            // underlying encoding is UTF-8 or Latin1.
            // This is safe as the bytes do not leave this function and no GC can happen.
            let no_gc = unsafe { NoGC::new() };
            self.encoded_bytes(&no_gc).bytes().starts_with(&[c as u8])
        }
    }

    pub fn starts_with_str(&self, needle: &str) -> bool {
        self.with_str_reference(|string| string.starts_with(needle))
    }

    pub fn ends_with_str(&self, needle: &str) -> bool {
        self.with_str_reference(|string| string.ends_with(needle))
    }

    pub fn contains(&self, needle: &str) -> bool {
        self.with_str_reference(|string| string.contains(needle))
    }

    /// Returns whether this [`DOMString`] is an ASCII case-insensitive match for `other`,
    /// without allocating and copying temporaries.
    ///
    /// <https://infra.spec.whatwg.org/#ascii-case-insensitive>
    pub fn eq_ignore_ascii_case(&self, other: &str) -> bool {
        if other.is_ascii() {
            // This is safe as the bytes do not leave this function and no GC can happen.
            let no_gc = unsafe { NoGC::new() };
            self.encoded_bytes(&no_gc)
                .bytes()
                .eq_ignore_ascii_case(other.as_bytes())
        } else {
            self.str().eq_ignore_ascii_case(other)
        }
    }

    pub fn to_ascii_lowercase(&self) -> String {
        // This is safe as the bytes do not leave this function and no GC can happen. The bytes actually get copiied.
        let no_gc = unsafe { NoGC::new() };
        let conversion = match self.encoded_bytes(&no_gc) {
            EncodedBytes::Latin1(bytes) => {
                if bytes.1.iter().all(|c| *c <= ASCII_END) {
                    // We are just simple ascii
                    Some(unsafe {
                        String::from_utf8_unchecked(
                            bytes
                                .1
                                .iter()
                                .map(|c| {
                                    if *c >= ASCII_CAPITAL_A && *c <= ASCII_CAPITAL_Z {
                                        c + 32
                                    } else {
                                        *c
                                    }
                                })
                                .collect(),
                        )
                    })
                } else {
                    None
                }
            },
            EncodedBytes::Utf8(bytes) => unsafe {
                // Safe because we know it was a utf8 string
                Some(str::from_utf8_unchecked(&bytes.1).to_ascii_lowercase())
            },
        };
        // We otherwise would double borrow the refcell
        if let Some(conversion) = conversion {
            conversion
        } else {
            self.str().to_ascii_lowercase()
        }
    }

    fn contains_space_characters(
        &self,
        latin1_characters: &'static [u8],
        utf8_characters: &'static [char],
    ) -> bool {
        // This is safe as the bytes do not leave this function and no GC can happen.
        let no_gc = unsafe { NoGC::new() };
        match self.encoded_bytes(&no_gc) {
            EncodedBytes::Latin1(items) => {
                latin1_characters.iter().any(|byte| items.1.contains(byte))
            },
            EncodedBytes::Utf8(bytes) => {
                // Save because we know it was a utf8 string
                let s = unsafe { str::from_utf8_unchecked(&bytes.1) };
                s.contains(utf8_characters)
            },
        }
    }

    /// <https://infra.spec.whatwg.org/#ascii-tab-or-newline>
    pub fn contains_tab_or_newline(&self) -> bool {
        const LATIN_TAB_OR_NEWLINE: [u8; 3] = [ASCII_TAB, ASCII_NEWLINE, ASCII_CR];
        const UTF8_TAB_OR_NEWLINE: [char; 3] = ['\u{0009}', '\u{000a}', '\u{000d}'];

        self.contains_space_characters(&LATIN_TAB_OR_NEWLINE, &UTF8_TAB_OR_NEWLINE)
    }

    /// <https://infra.spec.whatwg.org/#ascii-whitespace>
    pub fn contains_html_space_characters(&self) -> bool {
        const SPACE_BYTES: [u8; 5] = [
            ASCII_TAB,
            ASCII_NEWLINE,
            ASCII_FORMFEED,
            ASCII_CR,
            ASCII_SPACE,
        ];
        self.contains_space_characters(&SPACE_BYTES, HTML_SPACE_CHARACTERS)
    }

    /// This returns the string in utf8 bytes, i.e., `[u8]` encoded with utf8.
    pub fn as_bytes<'a>(&'a self, no_gc: &'a NoGC) -> BytesView<'a> {
        // BytesView will just give the raw bytes on dereference.
        // If we are ascii this is the same for latin1 and utf8.
        // Otherwise we convert to rust.
        if self.is_ascii() {
            BytesView {
                _no_gc: no_gc,
                inner: self.0.borrow(),
            }
        } else {
            self.ensure_rust_string();
            BytesView {
                _no_gc: no_gc,
                inner: self.0.borrow(),
            }
        }
    }

    /// Tests if there are only ascii lowercase characters. Does not include special characters.
    pub fn is_ascii_lowercase(&self) -> bool {
        // This is safe as the bytes do not leave this function and no GC can happen.
        let no_gc = unsafe { NoGC::new() };
        match self.encoded_bytes(&no_gc) {
            EncodedBytes::Latin1(items) => items
                .1
                .iter()
                .all(|c| (ASCII_LOWERCASE_A..=ASCII_LOWERCASE_Z).contains(c)),
            EncodedBytes::Utf8(bytes) => bytes
                .1
                .iter()
                .map(|c| c.to_u8().unwrap_or(ASCII_LOWERCASE_A - 1))
                .all(|c| (ASCII_LOWERCASE_A..=ASCII_LOWERCASE_Z).contains(&c)),
        }
    }

    /// Is the string only ascii characters
    pub fn is_ascii(&self) -> bool {
        // This is safe as the bytes do not leave this function and no GC can happen.
        let no_gc = unsafe { NoGC::new() };
        self.encoded_bytes(&no_gc).bytes().is_ascii()
    }

    /// Returns true if the slice only contains bytes that are safe to use in cookie strings.
    /// <https://www.ietf.org/archive/id/draft-ietf-httpbis-rfc6265bis-15.html#section-5.6-6>
    /// Not using ServoCookie::is_valid_name_or_value to prevent dependency on the net crate.
    pub fn is_valid_for_cookie(&self) -> bool {
        // This is safe as the bytes do not leave this function and no GC can happen.
        let no_gc = unsafe { NoGC::new() };
        match self.encoded_bytes(&no_gc) {
            EncodedBytes::Latin1(items) | EncodedBytes::Utf8(items) => !items
                .1
                .iter()
                .any(|c| *c == 0x7f || (*c <= 0x1f && *c != 0x09)),
        }
    }

    /// Call the callback with a `&str` reference of the string stored in this [`DOMString`]. Note
    /// that if the [`DOMString`] cannot be interpreted as a Rust string a conversion will be done.
    fn with_str_reference<Result>(&self, callback: impl Fn(&str) -> Result) -> Result {
        // This is safe as the bytes do not leave this function and no GC can happen. The result always has a
        // different lifetime which is enforced by creating the no_gc in this scope.
        let no_gc = unsafe { NoGC::new() };
        match self.encoded_bytes(&no_gc) {
            // If the Latin1 string is all ASCII bytes, then it is safe to interpret it as UTF-8.
            EncodedBytes::Latin1(latin1_bytes) => {
                if latin1_bytes.1.iter().all(|character| character.is_ascii()) {
                    // SAFETY: All characters are ASCII, so it is safe to interpret this string as
                    // UTF-8.
                    return callback(unsafe { str::from_utf8_unchecked(&latin1_bytes.1) });
                }
            },
            EncodedBytes::Utf8(utf8_bytes) => {
                // SAFETY: These are the bytes of a UTF-8 string already, so they can be interpreted
                // as UTF-8.
                return callback(unsafe { str::from_utf8_unchecked(&utf8_bytes.1) });
            },
        };
        callback(self.str().deref())
    }

    /// Newline replacement routine as described in step 1 of the multipart/form-data
    /// encoding algorithm and many steps of application/x-www-form-urlencoded.
    /// e.g. <https://html.spec.whatwg.org/multipage/#convert-to-a-list-of-name-value-pairs>
    ///
    /// Replace every occurrence of U+000D (CR) not followed by U+000A (LF),
    /// and every occurrence of U+000A (LF) not preceded by U+000D (CR), in entry's name,
    /// by a string consisting of a U+000D (CR) and U+000A (LF).
    pub fn normalize_crlf(&self) -> String {
        let s = self.str();
        let mut buf = String::new();
        let mut prev = ' ';
        for ch in s.chars() {
            match ch {
                '\n' if prev != '\r' => {
                    buf.push('\r');
                    buf.push('\n');
                },
                '\n' => {
                    buf.push('\n');
                },
                // This character isn't LF but is
                // preceded by CR
                _ if prev == '\r' => {
                    buf.push('\n');
                    buf.push(ch);
                },
                _ => buf.push(ch),
            };
            prev = ch;
        }
        // In case the last character was CR
        if prev == '\r' {
            buf.push('\n');
        }
        buf
    }
}

/// <https://html.spec.whatwg.org/multipage/#rules-for-parsing-floating-point-number-values>
pub fn parse_floating_point_number(input: &str) -> Option<f64> {
    // Steps 15-16 are telling us things about IEEE rounding modes
    // for floating-point significands; this code assumes the Rust
    // compiler already matches them in any cases where
    // that actually matters. They are not
    // related to f64::round(), which is for rounding to integers.
    input.trim().parse::<f64>().ok().filter(|value| {
        // A valid number is the same as what rust considers to be valid,
        // except for +1., NaN, and Infinity.
        !(value.is_infinite() || value.is_nan() || input.ends_with('.') || input.starts_with('+'))
    })
}

pub struct BytesView<'a> {
    _no_gc: &'a NoGC,
    inner: Ref<'a, DOMStringType>,
}

impl Deref for BytesView<'_> {
    type Target = [u8];

    fn deref(&self) -> &Self::Target {
        // The lifetime of BytesView is bounded by the lifetime of a `NoGC` token.
        unsafe { self.inner.as_raw_bytes() }
    }
}

impl Ord for TracedDOMString {
    fn cmp(&self, other: &Self) -> std::cmp::Ordering {
        self.str().cmp(&other.str())
    }
}

impl PartialOrd for TracedDOMString {
    fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
        self.str().partial_cmp(&other.str())
    }
}

impl PartialOrd for DOMString {
    fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
        (**self).partial_cmp(&**other)
    }
}

impl Extend<char> for TracedDOMString {
    fn extend<T: IntoIterator<Item = char>>(&mut self, iter: T) {
        self.0.borrow_mut().ensure_rust_string().extend(iter)
    }
}

impl Extend<char> for DOMString {
    fn extend<T: IntoIterator<Item = char>>(&mut self, iter: T) {
        self.inner_mut().extend(iter)
    }
}

impl ToJSValConvertible for TracedDOMString {
    fn to_jsval(&self, cx: &mut JSContext, mut rval: MutableHandleValue) {
        let val = self.0.borrow();
        match *val {
            DOMStringType::Rust(ref s) => s.to_jsval(cx, rval),
            DOMStringType::JSString(ref rooted_traceable_box) => unsafe {
                rval.set(StringValue(&*rooted_traceable_box.get()));
            },
            #[cfg(test)]
            DOMStringType::Latin1Vec(ref items) => {
                let mut v = vec![0; items.len() * 2];
                let real_size =
                    encoding_rs::mem::convert_latin1_to_utf8(items.as_slice(), v.as_mut_slice());
                v.truncate(real_size);

                String::from_utf8(v)
                    .expect("Error in constructin test string")
                    .to_jsval(cx, rval);
            },
            DOMStringType::RustStatic(s) => s.to_jsval(cx, rval),
            DOMStringType::Atom(ref atom) => atom.as_ref().to_jsval(cx, rval),
        };
    }
}

impl ToJSValConvertible for DOMString {
    fn to_jsval(&self, cx: &mut JSContext, rval: MutableHandleValue) {
        (**self).to_jsval(cx, rval);
    }
}

impl std::hash::Hash for TracedDOMString {
    fn hash<H: std::hash::Hasher>(&self, state: &mut H) {
        self.str().hash(state);
    }
}

impl std::hash::Hash for DOMString {
    fn hash<H: std::hash::Hasher>(&self, state: &mut H) {
        self.str().hash(state);
    }
}

impl std::fmt::Display for TracedDOMString {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Display::fmt(self.str().deref(), f)
    }
}

impl std::fmt::Display for DOMString {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Display::fmt(self.str().deref(), f)
    }
}

impl std::cmp::PartialEq<str> for TracedDOMString {
    fn eq(&self, other: &str) -> bool {
        if other.is_ascii() {
            // This is safe as the bytes do not leave this function and no GC can happen.
            let no_gc = unsafe { NoGC::new() };
            *other.as_bytes() == *self.encoded_bytes(&no_gc).bytes()
        } else {
            self.str().deref() == other
        }
    }
}

impl std::cmp::PartialEq<str> for DOMString {
    fn eq(&self, other: &str) -> bool {
        (**self).eq(other)
    }
}

impl std::cmp::PartialEq<&str> for TracedDOMString {
    fn eq(&self, other: &&str) -> bool {
        self.eq(*other)
    }
}

impl std::cmp::PartialEq<&str> for DOMString {
    fn eq(&self, other: &&str) -> bool {
        (**self).eq(*other)
    }
}

impl std::cmp::PartialEq<String> for TracedDOMString {
    fn eq(&self, other: &String) -> bool {
        self.eq(other.as_str())
    }
}

impl std::cmp::PartialEq<String> for DOMString {
    fn eq(&self, other: &String) -> bool {
        (**self).eq(other.as_str())
    }
}

impl std::cmp::PartialEq<TracedDOMString> for String {
    fn eq(&self, other: &TracedDOMString) -> bool {
        other.eq(self)
    }
}

impl std::cmp::PartialEq<DOMString> for String {
    fn eq(&self, other: &DOMString) -> bool {
        (**other).eq(self)
    }
}

impl std::cmp::PartialEq<TracedDOMString> for str {
    fn eq(&self, other: &TracedDOMString) -> bool {
        other.eq(self)
    }
}

impl std::cmp::PartialEq<DOMString> for str {
    fn eq(&self, other: &DOMString) -> bool {
        (**other).eq(self)
    }
}

impl std::cmp::PartialEq for TracedDOMString {
    fn eq(&self, other: &TracedDOMString) -> bool {
        let no_gc = unsafe { NoGC::new() };
        let result = match (self.encoded_bytes(&no_gc), other.encoded_bytes(&no_gc)) {
            (EncodedBytes::Latin1(bytes), EncodedBytes::Latin1(other_bytes)) => {
                Some(*bytes.1 == *other_bytes.1)
            },
            (EncodedBytes::Latin1(bytes), EncodedBytes::Utf8(other_bytes))
                if other_bytes.1.is_ascii() =>
            {
                Some(*bytes.1 == *other_bytes.1)
            },
            (EncodedBytes::Utf8(bytes), EncodedBytes::Latin1(other_bytes))
                if bytes.1.is_ascii() =>
            {
                Some(*bytes.1 == *other_bytes.1)
            },
            (EncodedBytes::Utf8(bytes), EncodedBytes::Utf8(other_bytes)) => {
                Some(*bytes.1 == *other_bytes.1)
            },
            _ => None,
        };

        if let Some(eq_result) = result {
            return eq_result;
        }

        *self.str() == *other.str()
    }
}

impl std::cmp::PartialEq for DOMString {
    fn eq(&self, other: &Self) -> bool {
        **self == **other
    }
}

impl std::cmp::Eq for TracedDOMString {}

impl std::cmp::Eq for DOMString {}

impl From<std::string::String> for DOMString {
    fn from(string: String) -> Self {
        TracedDOMString(RefCell::new(DOMStringType::Rust(string))).root()
    }
}

/// If you have a static str use the provided `DOMString::from_static`.
impl From<&str> for DOMString {
    fn from(string: &str) -> Self {
        String::from(string).into()
    }
}

impl From<DOMString> for LocalName {
    fn from(dom_string: DOMString) -> LocalName {
        if let DOMStringType::Atom(AtomTypes::LocalName(local_name)) = &*(*dom_string).0.borrow() {
            local_name.clone()
        } else {
            dom_string.with_str_reference(|string| LocalName::from(string))
        }
    }
}

impl From<&DOMString> for LocalName {
    fn from(dom_string: &DOMString) -> LocalName {
        if let DOMStringType::Atom(AtomTypes::LocalName(local_name)) = &*(**dom_string).0.borrow() {
            local_name.clone()
        } else {
            dom_string.with_str_reference(|string| LocalName::from(string))
        }
    }
}

impl From<DOMString> for Namespace {
    fn from(dom_string: DOMString) -> Namespace {
        dom_string.with_str_reference(|string| Namespace::from(string))
    }
}

impl From<DOMString> for Atom {
    fn from(dom_string: DOMString) -> Atom {
        dom_string.with_str_reference(|string| Atom::from(string))
    }
}

impl From<LocalName> for TracedDOMString {
    fn from(value: LocalName) -> Self {
        TracedDOMString(RefCell::new(DOMStringType::Atom(value.into())))
    }
}

impl From<stylo_atoms::Atom> for TracedDOMString {
    fn from(value: stylo_atoms::Atom) -> Self {
        TracedDOMString(RefCell::new(DOMStringType::Atom(value.into())))
    }
}

impl From<web_atoms::Namespace> for TracedDOMString {
    fn from(value: web_atoms::Namespace) -> Self {
        TracedDOMString(RefCell::new(DOMStringType::Atom(value.into())))
    }
}

impl From<web_atoms::Prefix> for TracedDOMString {
    fn from(value: web_atoms::Prefix) -> Self {
        TracedDOMString(RefCell::new(DOMStringType::Atom(value.into())))
    }
}

#[cfg_attr(crown, expect(crown::unrooted_must_root))]
impl From<TracedDOMString> for String {
    fn from(val: TracedDOMString) -> Self {
        val.ensure_rust_string();
        let inner = val.0.take();
        match inner {
            DOMStringType::Rust(s) => s,
            DOMStringType::JSString(_) => unreachable!(),
            #[cfg(test)]
            DOMStringType::Latin1Vec(items) => String::from_utf8(items).expect("Not valid latin1"),
            DOMStringType::RustStatic(s) => s.to_owned(),
            DOMStringType::Atom(s) => s.as_ref().to_owned(),
        }
    }
}

impl From<DOMString> for String {
    fn from(value: DOMString) -> Self {
        String::from(value.traced())
    }
}

#[cfg_attr(crown, expect(crown::unrooted_must_root))]
impl From<TracedDOMString> for Vec<u8> {
    fn from(value: TracedDOMString) -> Self {
        value.ensure_rust_string();
        let inner = value.0.take();
        match inner {
            DOMStringType::Rust(s) => s.into_bytes(),
            DOMStringType::JSString(_) => unreachable!(),
            #[cfg(test)]
            DOMStringType::Latin1Vec(items) => items,
            DOMStringType::RustStatic(_) => unreachable!(),
            DOMStringType::Atom(_) => unreachable!(),
        }
    }
}

impl From<DOMString> for Vec<u8> {
    fn from(value: DOMString) -> Self {
        Vec::<u8>::from(value.traced())
    }
}

impl From<Cow<'_, str>> for DOMString {
    fn from(value: Cow<'_, str>) -> Self {
        TracedDOMString(RefCell::new(DOMStringType::Rust(value.into_owned()))).root()
    }
}

impl Zeroize for TracedDOMString {
    fn zeroize(&mut self) {
        self.0.get_mut().zeroize();
    }
}

impl Zeroize for DOMString {
    fn zeroize(&mut self) {
        self.inner_mut().zeroize()
    }
}

#[macro_export]
macro_rules! match_domstring_ascii_inner {
    ($variant: expr, $input: expr, $ascii_literal: literal => $then: expr, $($rest:tt)*) => {
        if {
            debug_assert!(($ascii_literal).is_ascii());
            $ascii_literal.as_bytes()
        } == $input.bytes() {
          $then
        } else {
            $crate::match_domstring_ascii_inner!($variant, $input, $($rest)*)
        }

    };
    ($variant: expr, $input: expr, $p: pat => $then: expr,) => {
        match $input {
            $p => $then
        }
    }
}

/// <https://html.spec.whatwg.org/multipage/#valid-floating-point-number>
/// TODO(#39315): Use the validation rule from Stylo
pub fn is_valid_floating_point_number_string(s: &str) -> bool {
    static RE: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"^-?(?:\d+\.\d+|\d+|\.\d+)(?:(e|E)(\+|\-)?\d+)?$").unwrap());

    RE.is_match(s)
}

/// Use this to match &str against lazydomstring efficiently.
/// You are only allowed to match ascii strings otherwise this macro will
/// lead to wrong results. Additionally, match_domstring_ascii cannot be nested.
/// ```ignore
/// let s = DOMString::from("test");
/// let value = match_domstring!(s,
/// "test1" => 1,
/// "test2" => 2,
/// "test" => 3,
/// _ => 4,
/// );
/// assert_eq!(value, 3);
/// ```
///
/// The `RefCell` inside `DOMString` is borrowed for the duration of the `match`,
/// so the string cannot be accessed again inside a `match` arm.
#[macro_export]
macro_rules! match_domstring_ascii {
    ($input:expr, $($tail:tt)*) => {
        {
            use $crate::domstring::EncodedBytes;
            use js::context::NoGC;

            // This is safe as we compare to raw strings, meaning no GC can happen while this comparison is alive.
            let no_gc = unsafe { NoGC::new() };
            let encoded_bytes = $input.encoded_bytes(&no_gc);
            match encoded_bytes {
                EncodedBytes::Latin1(_) => {
                    $crate::match_domstring_ascii_inner!(EncodedBytes::Latin1, encoded_bytes, $($tail)*)
                }
                EncodedBytes::Utf8(_) => {
                    $crate::match_domstring_ascii_inner!(EncodedBytes::Utf8, encoded_bytes, $($tail)*)
                }

            }
        }
    };
}

/// A string argument of a DOM method that borrows the string that the method was called with,
/// instead of owning it like a [`DOMString`]. The bindings keep that JavaScript string rooted on
/// the stack for the duration of the call, so this needs neither an allocation nor a root of its
/// own, and the string is only converted to a Rust string when needed. The callers of the method
/// in Rust can borrow a Rust string instead.
///
/// Methods get their `DOMString` arguments as `BorrowedDOMString`s when they are listed in the
/// `borrowed_strings` of their interface in `Bindings.conf`.
pub struct BorrowedDOMString<'a>(BorrowedDOMStringType<'a>);

enum BorrowedDOMStringType<'a> {
    /// A JavaScript string, and its conversion to a Rust string once it's needed.
    JSString(Handle<'a, *mut JSString>, OnceCell<String>),
    /// A Rust string.
    Rust(&'a str),
}

impl<'a> BorrowedDOMString<'a> {
    /// Borrow `string`, which must not be null.
    pub fn from_js_string(string: Handle<'a, *mut JSString>) -> Self {
        assert!(!string.get().is_null());
        Self(BorrowedDOMStringType::JSString(string, OnceCell::new()))
    }

    /// <https://webidl.spec.whatwg.org/#js-DOMString>
    pub fn to_code_units(&self, cx: &JSContext) -> Arc<[u16]> {
        // Step 3: Return the IDL DOMString value that represents the same sequence of
        // code units as the one the JavaScript String value x represents.
        match &self.0 {
            BorrowedDOMStringType::Rust(string) => string.encode_utf16().collect(),
            BorrowedDOMStringType::JSString(string, _) => unsafe {
                if JS_DeprecatedStringHasLatin1Chars(string.get()) {
                    return get_latin1_string_bytes(*string)
                        .iter()
                        .copied()
                        .map(u16::from)
                        .collect();
                }
                let mut length = 0;
                let chars = JS_GetTwoByteStringCharsAndLength(cx, string.get(), &mut length);
                assert!(!chars.is_null());
                Arc::from(slice::from_raw_parts(chars, length))
            },
        }
    }

    /// This string as a Rust string. A JavaScript string is converted to one the first time.
    pub fn str(&self) -> &str {
        match &self.0 {
            BorrowedDOMStringType::JSString(string, rust_string) => rust_string.get_or_init(|| {
                // SAFETY: This is not a mutable JSContext and cannot trigger GC operations.
                let cx = unsafe { JSContext::get_from_thread() };
                let cx = cx.as_ref().expect("JS runtime has shut down");
                // SAFETY: The string is rooted, and isn't null.
                unsafe { jsstr_to_string(cx, NonNull::new_unchecked(string.get())) }
            }),
            BorrowedDOMStringType::Rust(string) => string,
        }
    }

    /// This string as a Rust string, without converting a JavaScript string of ASCII characters:
    /// those are borrowed instead, as long as no garbage collection can happen.
    pub fn as_str<'b>(&'b self, _no_gc: &'b NoGC) -> &'b str {
        if let BorrowedDOMStringType::JSString(string, rust_string) = &self.0 &&
            rust_string.get().is_none() &&
            unsafe { JS_DeprecatedStringHasLatin1Chars(string.get()) }
        {
            // SAFETY: The string isn't null, and `_no_gc` keeps its characters in place for as
            // long as they are borrowed.
            let latin1 = unsafe { get_latin1_string_bytes(*string) };
            if latin1.is_ascii() {
                // SAFETY: ASCII is valid UTF-8.
                return unsafe { str::from_utf8_unchecked(latin1) };
            }
        }
        self.str()
    }
}

impl<'a> From<&'a str> for BorrowedDOMString<'a> {
    fn from(string: &'a str) -> Self {
        Self(BorrowedDOMStringType::Rust(string))
    }
}

impl fmt::Display for BorrowedDOMString<'_> {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(self.str())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const LATIN1_PILLCROW: u8 = 0xB6;
    const UTF8_PILLCROW: [u8; 2] = [194, 182];
    const LATIN1_POWER2: u8 = 0xB2;

    fn from_latin1(l1vec: Vec<u8>) -> DOMString {
        TracedDOMString(RefCell::new(DOMStringType::Latin1Vec(l1vec))).root()
    }

    #[test]
    fn string_functions() {
        let s = DOMString::from("AbBcC❤&%$#");
        let s_copy = s.clone();
        assert_eq!(s.to_ascii_lowercase(), "abbcc❤&%$#");
        assert_eq!(s, s_copy);
        assert_eq!(s.len_utf8().0, 12);
        assert_eq!(s_copy.len_utf8().0, 12);
        assert!(s.starts_with('A'));
        let s2 = DOMString::from("");
        assert!(s2.is_empty());
    }

    #[test]
    fn make_ascii_lowercase_converts_only_strings_with_uppercase() {
        // Without characters to lowercase, a Latin-1 string isn't converted.
        let mut lowercase = from_latin1(b"data-id\xB2".to_vec());
        lowercase.make_ascii_lowercase();
        let traced: &TracedDOMString = &lowercase;
        assert!(matches!(*traced.0.borrow(), DOMStringType::Latin1Vec(_)));
        assert_eq!(&*lowercase.str(), "data-id²");

        // Characters in [A-Z] are lowercased, but not the other ones.
        let mut uppercase = from_latin1(b"Data-ID\xC0".to_vec());
        uppercase.make_ascii_lowercase();
        assert_eq!(&*uppercase.str(), "data-idÀ");
    }

    #[test]
    fn string_functions_latin1() {
        {
            let s = from_latin1(vec![
                b'A', b'b', b'B', b'c', b'C', b'&', b'%', b'$', b'#', 0xB2,
            ]);
            assert_eq!(s.to_ascii_lowercase(), "abbcc&%$#²");
        }
        {
            let s = from_latin1(vec![b'A', b'b', b'B', b'c', b'C']);
            assert_eq!(s.to_ascii_lowercase(), "abbcc");
        }
        {
            let s = from_latin1(vec![
                b'A', b'b', b'B', b'c', b'C', b'&', b'%', b'$', b'#', 0xB2,
            ]);
            assert_eq!(s.len_utf8().0, 11);
            assert!(s.starts_with('A'));
        }
        {
            let s = from_latin1(vec![]);
            assert!(s.is_empty());
        }
    }

    #[test]
    fn test_length() {
        let s1 = from_latin1(vec![
            0xA0, 0xA1, 0xA2, 0xA3, 0xA4, 0xA5, 0xA6, 0xA7, 0xA8, 0xA9, 0xAA, 0xAB, 0xAC, 0xAD,
            0xAE, 0xAF,
        ]);
        let s2 = from_latin1(vec![
            0xB0, 0xB1, 0xB2, 0xB3, 0xB4, 0xB5, 0xB6, 0xB7, 0xB8, 0xB9, 0xBA, 0xBB, 0xBC, 0xBD,
            0xBE, 0xBF,
        ]);
        let s3 = from_latin1(vec![
            0xC0, 0xC1, 0xC2, 0xC3, 0xC4, 0xC5, 0xC6, 0xC7, 0xC8, 0xC9, 0xCA, 0xCB, 0xCC, 0xCD,
            0xCE, 0xCF,
        ]);
        let s4 = from_latin1(vec![
            0xD0, 0xD1, 0xD2, 0xD3, 0xD4, 0xD5, 0xD6, 0xD7, 0xD8, 0xD9, 0xDA, 0xDB, 0xDC, 0xDD,
            0xDE, 0xDF,
        ]);
        let s5 = from_latin1(vec![
            0xE0, 0xE1, 0xE2, 0xE3, 0xE4, 0xE5, 0xE6, 0xE7, 0xE8, 0xE9, 0xEA, 0xEB, 0xEC, 0xED,
            0xEE, 0xEF,
        ]);
        let s6 = from_latin1(vec![
            0xF0, 0xF1, 0xF2, 0xF3, 0xF4, 0xF5, 0xF6, 0xF7, 0xF8, 0xF9, 0xFA, 0xFB, 0xFC, 0xFD,
            0xFE, 0xFF,
        ]);

        let s1_utf8 = String::from("\u{00A0}¡¢£¤¥¦§¨©ª«¬\u{00AD}®¯");
        let s2_utf8 = String::from("°±²³´µ¶·¸¹º»¼½¾¿");
        let s3_utf8 = String::from("ÀÁÂÃÄÅÆÇÈÉÊËÌÍÎÏ");
        let s4_utf8 = String::from("ÐÑÒÓÔÕÖ×ØÙÚÛÜÝÞß");
        let s5_utf8 = String::from("àáâãäåæçèéêëìíîï");
        let s6_utf8 = String::from("ðñòóôõö÷øùúûüýþÿ");

        assert_eq!(usize::from(s1.len_utf8()), s1_utf8.len());
        assert_eq!(usize::from(s2.len_utf8()), s2_utf8.len());
        assert_eq!(usize::from(s3.len_utf8()), s3_utf8.len());
        assert_eq!(usize::from(s4.len_utf8()), s4_utf8.len());
        assert_eq!(usize::from(s5.len_utf8()), s5_utf8.len());
        assert_eq!(usize::from(s6.len_utf8()), s6_utf8.len());

        s1.ensure_rust_string();
        s2.ensure_rust_string();
        s3.ensure_rust_string();
        s4.ensure_rust_string();
        s5.ensure_rust_string();
        s6.ensure_rust_string();
        assert_eq!(usize::from(s1.len_utf8()), s1_utf8.len());
        assert_eq!(usize::from(s2.len_utf8()), s2_utf8.len());
        assert_eq!(usize::from(s3.len_utf8()), s3_utf8.len());
        assert_eq!(usize::from(s4.len_utf8()), s4_utf8.len());
        assert_eq!(usize::from(s5.len_utf8()), s5_utf8.len());
        assert_eq!(usize::from(s6.len_utf8()), s6_utf8.len());
    }

    #[test]
    fn test_convert() {
        let s = from_latin1(vec![b'a', b'b', b'c', b'%', b'$']);
        s.ensure_rust_string();
        assert_eq!(&*s.str(), "abc%$");
    }

    #[test]
    fn partial_eq() {
        let s = from_latin1(vec![b'a', b'b', b'c', b'%', b'$']);
        let string = String::from("abc%$");
        let s2 = DOMString::from(string.clone());
        let s3 = DOMString::from_static("abc%$");
        assert_eq!(s, s2);
        assert_eq!(s, string);
        assert_eq!(s, s3);
    }

    #[test]
    fn encoded_latin1_bytes() {
        let original_latin1_bytes = vec![b'a', b'b', b'c', b'%', b'$', 0xB2];
        let dom_string = from_latin1(original_latin1_bytes.clone());
        let no_gc = unsafe { NoGC::new() };
        let string_latin1_bytes = match dom_string.encoded_bytes(&no_gc) {
            EncodedBytes::Latin1(bytes) => bytes,
            _ => unreachable!("Expected Latin1 encoded bytes"),
        };
        assert_eq!(*original_latin1_bytes, *string_latin1_bytes.1);
    }

    #[test]
    fn testing_stringview() {
        let s = from_latin1(vec![b'a', b'b', b'c', b'%', b'$', 0xB2]);

        assert_eq!(
            s.str().chars().collect::<Vec<char>>(),
            vec!['a', 'b', 'c', '%', '$', '²']
        );
        assert_eq!(s.str().as_bytes(), String::from("abc%$²").as_bytes());
    }

    // We need to be extra careful here as two strings that have different
    // representation need to have the same hash.
    // Additionally, the interior mutability is only used for the conversion
    // which is forced by Hash. Hence, it is safe to have this interior mutability.
    #[test]
    fn test_hash() {
        use std::hash::{DefaultHasher, Hash, Hasher};
        fn hash_value(d: &DOMString) -> u64 {
            let mut hasher = DefaultHasher::new();
            d.hash(&mut hasher);
            hasher.finish()
        }

        let s = from_latin1(vec![b'a', b'b', b'c', b'%', b'$', 0xB2]);
        let s_converted = from_latin1(vec![b'a', b'b', b'c', b'%', b'$', 0xB2]);
        s_converted.ensure_rust_string();
        let s2 = DOMString::from("abc%$²");
        let s3 = DOMString::from_static("abc%$²");

        let hash_s = hash_value(&s);
        let hash_s_converted = hash_value(&s_converted);
        let hash_s2 = hash_value(&s2);
        let hash_s3 = hash_value(&s3);

        assert_eq!(hash_s, hash_s2);
        assert_eq!(hash_s, hash_s_converted);
        assert_eq!(hash_s, hash_s3);
    }

    // Testing match_lazydomstring if it executes the statements in the match correctly
    #[test]
    fn test_match_executing() {
        // executing
        {
            let s = from_latin1(vec![b'a', b'b', b'c']);
            match_domstring_ascii!( s,
                "abc" => assert!(true),
                "bcd" => assert!(false),
                _ =>  (),
            );
        }

        {
            let s = from_latin1(vec![b'a', b'b', b'c', b'/']);
            match_domstring_ascii!( s,
                "abc/" => assert!(true),
                "bcd" => assert!(false),
                _ =>  (),
            );
        }

        {
            let s = from_latin1(vec![b'a', b'b', b'c', b'%', b'$']);
            match_domstring_ascii!( s,
                "bcd" => assert!(false),
                "abc%$" => assert!(true),
                _ => (),
            );
        }

        {
            let s = DOMString::from("abcde");
            match_domstring_ascii!( s,
                "abc" => assert!(false),
                "bcd" => assert!(false),
                _ => assert!(true),
            );
        }
        {
            let s = DOMString::from("abc%$");
            match_domstring_ascii!( s,
                "bcd" => assert!(false),
                "abc%$" => assert!(true),
                _ =>  (),
            );
        }
        {
            let s = from_latin1(vec![b'a', b'b', b'c']);
            match_domstring_ascii!( s,
                "abcdd" => assert!(false),
                "bcd" => assert!(false),
                _ => (),
            );
        }
        {
            let s = DOMString::from_static("abc");
            match_domstring_ascii!( s,
                "abc" => assert!(true),
                "bcd" => assert!(false),
                _ => (),
            );
        }
    }

    // Testing match_lazydomstring if it evaluates to the correct expression
    #[test]
    fn test_match_returning_result() {
        {
            let s = from_latin1(vec![b'a', b'b', b'c']);
            let res = match_domstring_ascii!( s,
                "abc" => true,
                "bcd" => false,
                _ => false,
            );
            assert_eq!(res, true);
        }
        {
            let s = from_latin1(vec![b'a', b'b', b'c', b'/']);
            let res = match_domstring_ascii!( s,
                "abc/" => true,
                "bcd" => false,
                _ => false,
            );
            assert_eq!(res, true);
        }
        {
            let s = from_latin1(vec![b'a', b'b', b'c', b'%', b'$']);
            let res = match_domstring_ascii!( s,
                "bcd" => false,
                "abc%$" => true,
                _ => false,
            );
            assert_eq!(res, true);
        }

        {
            let s = DOMString::from("abcde");
            let res = match_domstring_ascii!( s,
                "abc" => false,
                "bcd" => false,
                _ => true,
            );
            assert_eq!(res, true);
        }
        {
            let s = DOMString::from("abc%$");
            let res = match_domstring_ascii!( s,
                "bcd" => false,
                "abc%$" => true,
                _ => false,
            );
            assert_eq!(res, true);
        }
        {
            let s = from_latin1(vec![b'a', b'b', b'c']);
            let res = match_domstring_ascii!( s,
                "abcdd" => false,
                "bcd" => false,
                _ => true,
            );
            assert_eq!(res, true);
        }
    }

    #[test]
    #[cfg(debug_assertions)]
    #[should_panic]
    fn test_match_panic() {
        let s = DOMString::from("abcd");
        let _res = match_domstring_ascii!(s,
            "❤" => true,
            _ => false,);
    }

    #[test]
    #[cfg(debug_assertions)]
    #[should_panic]
    fn test_match_panic2() {
        let s = DOMString::from("abcd");
        let _res = match_domstring_ascii!(s,
            "abc" => false,
            "❤" => true,
            _ => false,
        );
    }

    #[test]
    fn test_strip_whitespace() {
        {
            let mut s = from_latin1(vec![
                b' ', b' ', b' ', b'\n', b' ', b'a', b'b', b'c', b'%', b'$', 0xB2, b' ',
            ]);

            s.strip_leading_and_trailing_ascii_whitespace();
            s.ensure_rust_string();
            assert_eq!(&*s.str(), "abc%$²");
        }
        {
            let mut s = DOMString::from("   \n  abc%$ ");

            s.strip_leading_and_trailing_ascii_whitespace();
            s.ensure_rust_string();
            assert_eq!(&*s.str(), "abc%$");
        }
        {
            let mut s = DOMString::from_static("   \n  abc%$ ");

            s.strip_leading_and_trailing_ascii_whitespace();
            s.ensure_rust_string();
            assert_eq!(&*s.str(), "abc%$");
        }
    }

    // https://infra.spec.whatwg.org/#ascii-whitespace
    #[test]
    fn contains_html_space_characters() {
        let s = from_latin1(vec![b'a', b'a', b'a', ASCII_TAB, b'a', b'a']); // TAB
        assert!(s.contains_html_space_characters());
        s.ensure_rust_string();
        assert!(s.contains_html_space_characters());

        let s = from_latin1(vec![b'a', b'a', b'a', ASCII_NEWLINE, b'a', b'a']); // NEWLINE
        assert!(s.contains_html_space_characters());
        s.ensure_rust_string();
        assert!(s.contains_html_space_characters());

        let s = from_latin1(vec![b'a', b'a', b'a', ASCII_FORMFEED, b'a', b'a']); // FF
        assert!(s.contains_html_space_characters());
        s.ensure_rust_string();
        assert!(s.contains_html_space_characters());

        let s = from_latin1(vec![b'a', b'a', b'a', ASCII_CR, b'a', b'a']); // Carriage Return
        assert!(s.contains_html_space_characters());
        s.ensure_rust_string();
        assert!(s.contains_html_space_characters());

        let s = from_latin1(vec![b'a', b'a', b'a', ASCII_SPACE, b'a', b'a']); // SPACE
        assert!(s.contains_html_space_characters());
        s.ensure_rust_string();
        assert!(s.contains_html_space_characters());

        let s = from_latin1(vec![b'a', b'a', b'a', b'a', b'a']);
        assert!(!s.contains_html_space_characters());
        s.ensure_rust_string();
        assert!(!s.contains_html_space_characters());

        let s = DOMString::from_static("aba aaa");
        assert!(s.contains_html_space_characters());
        s.ensure_rust_string();
        assert!(s.contains_html_space_characters());
    }

    #[test]
    fn atom() {
        let s = from_latin1(vec![b'a', b'a', b'a', 0x20, b'a', b'a']);
        let atom1 = Atom::from(s);
        let s2 = DOMString::from("aaa aa");
        let atom2 = Atom::from(s2);
        assert_eq!(atom1, atom2);
        let s3 = from_latin1(vec![b'a', b'a', b'a', 0xB2, b'a', b'a']);
        let atom3 = Atom::from(s3);
        assert_ne!(atom1, atom3);
        let s3 = DOMString::from_static("aaa\u{03B1}aa");
        let atom3 = Atom::from(s3);
        assert_ne!(atom1, atom3);
        let s4 = DOMString::from_static("aaa aa");
        let atom4 = Atom::from(s4);
        assert_eq!(atom2, atom4);
    }

    #[test]
    fn namespace() {
        let s = from_latin1(vec![b'a', b'a', b'a', ASCII_SPACE, b'a', b'a']);
        let atom1 = Namespace::from(s);
        let s2 = DOMString::from("aaa aa");
        let atom2 = Namespace::from(s2);
        assert_eq!(atom1, atom2);
        let s3 = from_latin1(vec![b'a', b'a', b'a', LATIN1_POWER2, b'a', b'a']);
        let atom3 = Namespace::from(s3);
        assert_ne!(atom1, atom3);
        let s4 = DOMString::from_static("aaa aa");
        let atom4 = Namespace::from(s4);
        assert_eq!(atom2, atom4);
    }

    #[test]
    fn localname() {
        let s = from_latin1(vec![b'a', b'a', b'a', ASCII_SPACE, b'a', b'a']);
        let atom1 = LocalName::from(s);
        let s2 = DOMString::from("aaa aa");
        let atom2 = LocalName::from(s2);
        assert_eq!(atom1, atom2);
        let s3 = from_latin1(vec![b'a', b'a', b'a', LATIN1_POWER2, b'a', b'a']);
        let atom3 = LocalName::from(s3);
        assert_ne!(atom1, atom3);
        let s4 = DOMString::from_static("aaa aa");
        let atom4 = LocalName::from(s4);
        assert_eq!(atom2, atom4);
    }

    #[test]
    fn is_ascii_lowercase() {
        let s = from_latin1(vec![b'a', b'a', b'a', ASCII_SPACE, b'a', b'a']);
        assert!(!s.is_ascii_lowercase());
        let s = from_latin1(vec![b'a', b'a', b'a', LATIN1_PILLCROW, b'a', b'a']);
        assert!(!s.is_ascii_lowercase());
        let s = from_latin1(vec![b'a', b'a', b'a', b'a', b'z']);
        assert!(s.is_ascii_lowercase());
        let s = from_latin1(vec![b'`', b'a', b'a', b'a', b'z']);
        assert!(!s.is_ascii_lowercase());
        let s = DOMString::from("`aaaz");
        assert!(!s.is_ascii_lowercase());
        let s = DOMString::from("aaaz");
        assert!(s.is_ascii_lowercase());
        let s = DOMString::from_static("aaaz");
        assert!(s.is_ascii_lowercase());
    }

    #[test]
    fn test_as_bytes() {
        const ASCII_SMALL_A: u8 = b'a';
        const ASCII_SMALL_Z: u8 = b'z';

        let v1 = vec![b'a', b'a', b'a', LATIN1_PILLCROW, b'a', b'a'];
        let s = from_latin1(v1.clone());
        {
            let no_gc = unsafe { NoGC::new() };
            assert_eq!(
                *s.as_bytes(&no_gc),
                [
                    ASCII_SMALL_A,
                    ASCII_SMALL_A,
                    ASCII_SMALL_A,
                    UTF8_PILLCROW[0],
                    UTF8_PILLCROW[1],
                    ASCII_SMALL_A,
                    ASCII_SMALL_A
                ]
            );
        }
        let v2 = vec![b'a', b'a', b'a', b'a', b'z'];
        let s = from_latin1(v2.clone());
        {
            let no_gc = unsafe { NoGC::new() };
            assert_eq!(
                *s.as_bytes(&no_gc),
                [
                    ASCII_SMALL_A,
                    ASCII_SMALL_A,
                    ASCII_SMALL_A,
                    ASCII_SMALL_A,
                    ASCII_SMALL_Z
                ]
            );
        }

        let str = "abc%$²".to_owned();
        let s = DOMString::from(str.clone());
        {
            let no_gc = unsafe { NoGC::new() };
            assert_eq!(&*s.as_bytes(&no_gc), str.as_bytes());
        }
        let str = "AbBcC❤&%$#".to_owned();
        let s = DOMString::from(str.clone());
        {
            let no_gc = unsafe { NoGC::new() };
            assert_eq!(&*s.as_bytes(&no_gc), str.as_bytes());
        }
        let s = DOMString::from_static("AbBcC❤&%$#");

        {
            let no_gc = unsafe { NoGC::new() };
            assert_eq!(&*s.as_bytes(&no_gc), str.as_bytes());
        }
    }

    #[test]
    fn test_atom_restore() {
        let local_name = LocalName::from("test_name");
        let local_name_domstring = TracedDOMString::from(local_name.clone());
        assert_eq!(local_name_domstring.str(), local_name.as_str());

        let stylo = stylo_atoms::Atom::from("test-atom-stylo");
        let stylo_domstring = TracedDOMString::from(stylo.clone());
        assert_eq!(stylo_domstring.str(), stylo.as_str());

        let namespace = web_atoms::Namespace::from("test-atom-namespace");
        let namespace_domstring = TracedDOMString::from(namespace.clone());
        assert_eq!(namespace_domstring.str(), namespace.as_str());

        let prefix = web_atoms::Prefix::from("prefix");
        let prefix_domstring = TracedDOMString::from(prefix.clone());
        assert_eq!(prefix_domstring.str(), prefix.as_str());
    }
}
