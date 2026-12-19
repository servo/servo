// Copyright 2016-2017 The Servo Project Developers. See the COPYRIGHT
// file at the top-level directory of this distribution and at
// http://rust-lang.org/COPYRIGHT.
//
// Licensed under the Apache License, Version 2.0 <LICENSE-APACHE or
// http://www.apache.org/licenses/LICENSE-2.0> or the MIT license
// <LICENSE-MIT or http://opensource.org/licenses/MIT>, at your
// option. This file may not be copied, modified, or distributed
// except according to those terms.

//! A crate for measuring the heap usage of data structures in a way that
//! integrates with Firefox's memory reporting, particularly the use of
//! mozjemalloc and DMD. In particular, it has the following features.
//! - It isn't bound to a particular heap allocator.
//! - It provides traits for both "shallow" and "deep" measurement, which gives
//!   flexibility in the cases where the traits can't be used.
//! - It allows for measuring blocks even when only an interior pointer can be
//!   obtained for heap allocations, e.g. `HashSet` and `HashMap`. (This relies
//!   on the heap allocator having suitable support, which mozjemalloc has.)
//! - It allows handling of types like `Rc` and `Arc` by providing traits that
//!   are different to the ones for non-graph structures.
//!
//! Suggested uses are as follows.
//! - When possible, use the `MallocSizeOf` trait. (Deriving support is
//!   provided by the `malloc_size_of_derive` crate.)
//! - If you need an additional synchronization argument, provide a function
//!   that is like the standard trait method, but with the extra argument.
//! - If you need multiple measurements for a type, provide a function named
//!   `add_size_of` that takes a mutable reference to a struct that contains
//!   the multiple measurement fields.
//! - When deep measurement (via `MallocSizeOf`) cannot be implemented for a
//!   type, shallow measurement (via `MallocShallowSizeOf`) in combination with
//!   iteration can be a useful substitute.
//! - `Rc` and `Arc` are always tricky, which is why `MallocSizeOf` is not (and
//!   should not be) implemented for them.
//! - If an `Rc` or `Arc` is known to be a "primary" reference and can always
//!   be measured, it should be measured via the `MallocUnconditionalSizeOf`
//!   trait.
//! - If an `Rc` or `Arc` should be measured only if it hasn't been seen
//!   before, it should be measured via the `MallocConditionalSizeOf` trait.
//! - Using universal function call syntax is a good idea when measuring boxed
//!   fields in structs, because it makes it clear that the Box is being
//!   measured as well as the thing it points to. E.g.
//!   `<Box<_> as MallocSizeOf>::size_of(field, ops)`.
//!
//!   Note: WebRender has a reduced fork of this crate, so that we can avoid
//!   publishing this crate on crates.io.

use std::cell::OnceCell;
use std::collections::BinaryHeap;
use std::ffi::CString;
use std::hash::{BuildHasher, Hash};
use std::ops::{Range, RangeInclusive};
use std::rc::Rc;
use std::sync::{Arc, Once, OnceLock};

use cookie::Cookie;
use resvg::usvg::fontdb::Source;
use resvg::usvg::{self, tiny_skia_path};
use style::properties::ComputedValues;
use style::values::generics::length::GenericLengthPercentageOrAuto;
pub use stylo_malloc_size_of::MallocSizeOfOps;

/// Trait for measuring the "deep" heap usage of a data structure. This is the
/// most commonly-used of the traits.
pub trait MallocSizeOf {
    /// Measure the heap usage of all descendant heap-allocated structures, but
    /// not the space taken up by the value itself.
    fn size_of(&self, ops: &mut MallocSizeOfOps) -> usize;
}

/// Trait for measuring the "shallow" heap usage of a container.
pub trait MallocShallowSizeOf {
    /// Measure the heap usage of immediate heap-allocated descendant
    /// structures, but not the space taken up by the value itself. Anything
    /// beyond the immediate descendants must be measured separately, using
    /// iteration.
    fn shallow_size_of(&self, ops: &mut MallocSizeOfOps) -> usize;
}

/// Like `MallocSizeOf`, but with a different name so it cannot be used
/// accidentally with derive(MallocSizeOf). For use with types like `Rc` and
/// `Arc` when appropriate (e.g. when measuring a "primary" reference).
pub trait MallocUnconditionalSizeOf {
    /// Measure the heap usage of all heap-allocated descendant structures, but
    /// not the space taken up by the value itself.
    fn unconditional_size_of(&self, ops: &mut MallocSizeOfOps) -> usize;
}

/// `MallocUnconditionalSizeOf` combined with `MallocShallowSizeOf`.
pub trait MallocUnconditionalShallowSizeOf {
    /// `unconditional_size_of` combined with `shallow_size_of`.
    fn unconditional_shallow_size_of(&self, ops: &mut MallocSizeOfOps) -> usize;
}

/// Like `MallocSizeOf`, but only measures if the value hasn't already been
/// measured. For use with types like `Rc` and `Arc` when appropriate (e.g.
/// when there is no "primary" reference).
pub trait MallocConditionalSizeOf {
    /// Measure the heap usage of all heap-allocated descendant structures, but
    /// not the space taken up by the value itself, and only if that heap usage
    /// hasn't already been measured.
    fn conditional_size_of(&self, ops: &mut MallocSizeOfOps) -> usize;
}

/// `MallocConditionalSizeOf` combined with `MallocShallowSizeOf`.
pub trait MallocConditionalShallowSizeOf {
    /// `conditional_size_of` combined with `shallow_size_of`.
    fn conditional_shallow_size_of(&self, ops: &mut MallocSizeOfOps) -> usize;
}

impl<T: MallocSizeOf> MallocSizeOf for [T] {
    fn size_of(&self, ops: &mut MallocSizeOfOps) -> usize {
        let mut n = 0;
        for elem in self.iter() {
            n += elem.size_of(ops);
        }
        n
    }
}

impl<T: MallocConditionalSizeOf> MallocConditionalSizeOf for [T] {
    fn conditional_size_of(&self, ops: &mut MallocSizeOfOps) -> usize {
        self.iter()
            .map(|element| element.conditional_size_of(ops))
            .sum()
    }
}

impl<T: MallocSizeOf, const N: usize> MallocSizeOf for Box<[T; N]> {
    fn size_of(&self, ops: &mut MallocSizeOfOps) -> usize {
        self.iter().map(|value| value.size_of(ops)).sum()
    }
}

/// For use on types where size_of() returns 0.
#[macro_export]
macro_rules! malloc_size_of_is_0(
    ($($ty:ty),+) => (
        $(
            impl $crate::MallocSizeOf for $ty {
                #[inline(always)]
                fn size_of(&self, _: &mut $crate::MallocSizeOfOps) -> usize {
                    0
                }
            }
        )+
    );
    ($($ty:ident<$($gen:ident),+>),+) => (
        $(
            impl<$($gen: $crate::MallocSizeOf),+> $crate::MallocSizeOf for $ty<$($gen),+> {
                #[inline(always)]
                fn size_of(&self, _: &mut $crate::MallocSizeOfOps) -> usize {
                    0
                }
            }
        )+
    );
);

impl MallocSizeOf for keyboard_types::Key {
    fn size_of(&self, ops: &mut MallocSizeOfOps) -> usize {
        match &self {
            keyboard_types::Key::Character(string) => {
                <String as MallocSizeOf>::size_of(string, ops)
            },
            _ => 0,
        }
    }
}

impl MallocSizeOf for keyboard_types::CompositionEvent {
    fn size_of(&self, ops: &mut MallocSizeOfOps) -> usize {
        self.data.size_of(ops)
    }
}

impl MallocSizeOf for markup5ever::QualName {
    fn size_of(&self, ops: &mut MallocSizeOfOps) -> usize {
        self.prefix.size_of(ops) + self.ns.size_of(ops) + self.local.size_of(ops)
    }
}

impl MallocSizeOf for String {
    fn size_of(&self, ops: &mut MallocSizeOfOps) -> usize {
        unsafe { ops.malloc_size_of(self.as_ptr()) }
    }
}

impl MallocSizeOf for CString {
    fn size_of(&self, ops: &mut MallocSizeOfOps) -> usize {
        unsafe { ops.malloc_size_of(self.as_ptr()) }
    }
}

impl<T: ?Sized> MallocSizeOf for &'_ T {
    fn size_of(&self, _ops: &mut MallocSizeOfOps) -> usize {
        // Zero makes sense for a non-owning reference.
        0
    }
}

impl<T: ?Sized> MallocShallowSizeOf for Box<T> {
    fn shallow_size_of(&self, ops: &mut MallocSizeOfOps) -> usize {
        unsafe { ops.malloc_size_of(&**self) }
    }
}

impl<T: MallocSizeOf + ?Sized> MallocSizeOf for Box<T> {
    fn size_of(&self, ops: &mut MallocSizeOfOps) -> usize {
        self.shallow_size_of(ops) + (**self).size_of(ops)
    }
}

impl MallocSizeOf for () {
    fn size_of(&self, _ops: &mut MallocSizeOfOps) -> usize {
        0
    }
}

impl<T1, T2> MallocSizeOf for (T1, T2)
where
    T1: MallocSizeOf,
    T2: MallocSizeOf,
{
    fn size_of(&self, ops: &mut MallocSizeOfOps) -> usize {
        self.0.size_of(ops) + self.1.size_of(ops)
    }
}

impl<T1, T2, T3> MallocSizeOf for (T1, T2, T3)
where
    T1: MallocSizeOf,
    T2: MallocSizeOf,
    T3: MallocSizeOf,
{
    fn size_of(&self, ops: &mut MallocSizeOfOps) -> usize {
        self.0.size_of(ops) + self.1.size_of(ops) + self.2.size_of(ops)
    }
}

impl<T1, T2, T3, T4> MallocSizeOf for (T1, T2, T3, T4)
where
    T1: MallocSizeOf,
    T2: MallocSizeOf,
    T3: MallocSizeOf,
    T4: MallocSizeOf,
{
    fn size_of(&self, ops: &mut MallocSizeOfOps) -> usize {
        self.0.size_of(ops) + self.1.size_of(ops) + self.2.size_of(ops) + self.3.size_of(ops)
    }
}

impl<T: MallocConditionalSizeOf> MallocConditionalSizeOf for Option<T> {
    fn conditional_size_of(&self, ops: &mut MallocSizeOfOps) -> usize {
        if let Some(val) = self.as_ref() {
            val.conditional_size_of(ops)
        } else {
            0
        }
    }
}

impl<T: MallocConditionalSizeOf> MallocConditionalSizeOf for Vec<T> {
    fn conditional_size_of(&self, ops: &mut MallocSizeOfOps) -> usize {
        let mut n = self.shallow_size_of(ops);
        for elem in self.iter() {
            n += elem.conditional_size_of(ops);
        }
        n
    }
}

impl<T: MallocConditionalSizeOf> MallocConditionalSizeOf for std::collections::VecDeque<T> {
    fn conditional_size_of(&self, ops: &mut MallocSizeOfOps) -> usize {
        let mut n = self.shallow_size_of(ops);
        for elem in self.iter() {
            n += elem.conditional_size_of(ops);
        }
        n
    }
}

impl<T: MallocConditionalSizeOf> MallocConditionalSizeOf for std::cell::RefCell<T> {
    fn conditional_size_of(&self, ops: &mut MallocSizeOfOps) -> usize {
        self.borrow().conditional_size_of(ops)
    }
}

impl<T1, T2> MallocConditionalSizeOf for (T1, T2)
where
    T1: MallocConditionalSizeOf,
    T2: MallocConditionalSizeOf,
{
    fn conditional_size_of(&self, ops: &mut MallocSizeOfOps) -> usize {
        self.0.conditional_size_of(ops) + self.1.conditional_size_of(ops)
    }
}

impl<T: MallocConditionalSizeOf + ?Sized> MallocConditionalSizeOf for Box<T> {
    fn conditional_size_of(&self, ops: &mut MallocSizeOfOps) -> usize {
        self.shallow_size_of(ops) + (**self).conditional_size_of(ops)
    }
}

impl<T: MallocConditionalSizeOf, E: MallocSizeOf> MallocConditionalSizeOf for Result<T, E> {
    fn conditional_size_of(&self, ops: &mut MallocSizeOfOps) -> usize {
        match *self {
            Ok(ref x) => x.conditional_size_of(ops),
            Err(ref e) => e.size_of(ops),
        }
    }
}

impl MallocConditionalSizeOf for () {
    fn conditional_size_of(&self, _ops: &mut MallocSizeOfOps) -> usize {
        0
    }
}

impl<T: MallocSizeOf> MallocSizeOf for Option<T> {
    fn size_of(&self, ops: &mut MallocSizeOfOps) -> usize {
        if let Some(val) = self.as_ref() {
            val.size_of(ops)
        } else {
            0
        }
    }
}

impl<T: MallocSizeOf, E: MallocSizeOf> MallocSizeOf for Result<T, E> {
    fn size_of(&self, ops: &mut MallocSizeOfOps) -> usize {
        match *self {
            Ok(ref x) => x.size_of(ops),
            Err(ref e) => e.size_of(ops),
        }
    }
}

impl<T: MallocSizeOf + Copy> MallocSizeOf for std::cell::Cell<T> {
    fn size_of(&self, ops: &mut MallocSizeOfOps) -> usize {
        self.get().size_of(ops)
    }
}

impl<T: MallocSizeOf> MallocSizeOf for std::cell::RefCell<T> {
    fn size_of(&self, ops: &mut MallocSizeOfOps) -> usize {
        self.borrow().size_of(ops)
    }
}

impl<B: ?Sized + ToOwned> MallocSizeOf for std::borrow::Cow<'_, B>
where
    B::Owned: MallocSizeOf,
{
    fn size_of(&self, ops: &mut MallocSizeOfOps) -> usize {
        match *self {
            std::borrow::Cow::Borrowed(_) => 0,
            std::borrow::Cow::Owned(ref b) => b.size_of(ops),
        }
    }
}

impl<T> MallocShallowSizeOf for Vec<T> {
    fn shallow_size_of(&self, ops: &mut MallocSizeOfOps) -> usize {
        unsafe { ops.malloc_size_of(self.as_ptr()) }
    }
}

impl<T: MallocSizeOf> MallocSizeOf for Vec<T> {
    fn size_of(&self, ops: &mut MallocSizeOfOps) -> usize {
        let mut n = self.shallow_size_of(ops);
        for elem in self.iter() {
            n += elem.size_of(ops);
        }
        n
    }
}

impl<T> MallocShallowSizeOf for std::collections::VecDeque<T> {
    fn shallow_size_of(&self, ops: &mut MallocSizeOfOps) -> usize {
        if ops.has_malloc_enclosing_size_of() {
            if let Some(front) = self.front() {
                // The front element is an interior pointer.
                unsafe { ops.malloc_enclosing_size_of(front) }
            } else {
                // This assumes that no memory is allocated when the VecDeque is empty.
                0
            }
        } else {
            // An estimate.
            self.capacity() * size_of::<T>()
        }
    }
}

impl<T: MallocSizeOf> MallocSizeOf for std::collections::VecDeque<T> {
    fn size_of(&self, ops: &mut MallocSizeOfOps) -> usize {
        let mut n = self.shallow_size_of(ops);
        for elem in self.iter() {
            n += elem.size_of(ops);
        }
        n
    }
}

impl MallocSizeOf for std::path::PathBuf {
    fn size_of(&self, _ops: &mut MallocSizeOfOps) -> usize {
        // This should be an approximation of the actual size
        self.as_os_str().as_encoded_bytes().len()
    }
}

impl<A: smallvec::Array> MallocShallowSizeOf for smallvec::SmallVec<A> {
    fn shallow_size_of(&self, ops: &mut MallocSizeOfOps) -> usize {
        if self.spilled() {
            unsafe { ops.malloc_size_of(self.as_ptr()) }
        } else {
            0
        }
    }
}

impl<A> MallocSizeOf for smallvec::SmallVec<A>
where
    A: smallvec::Array,
    A::Item: MallocSizeOf,
{
    fn size_of(&self, ops: &mut MallocSizeOfOps) -> usize {
        let mut n = self.shallow_size_of(ops);
        for elem in self.iter() {
            n += elem.size_of(ops);
        }
        n
    }
}

impl<A: MallocConditionalSizeOf> MallocConditionalSizeOf for smallvec::SmallVec<A>
where
    A: smallvec::Array,
    A::Item: MallocConditionalSizeOf,
{
    fn conditional_size_of(&self, ops: &mut MallocSizeOfOps) -> usize {
        if !self.spilled() {
            return 0;
        }

        self.shallow_size_of(ops) +
            self.iter()
                .map(|element| element.conditional_size_of(ops))
                .sum::<usize>()
    }
}

impl<T: MallocSizeOf> MallocSizeOf for BinaryHeap<T> {
    fn size_of(&self, ops: &mut MallocSizeOfOps) -> usize {
        self.iter().map(|element| element.size_of(ops)).sum()
    }
}

impl<T: MallocSizeOf> MallocSizeOf for std::collections::BTreeSet<T> {
    fn size_of(&self, ops: &mut MallocSizeOfOps) -> usize {
        self.iter().map(|element| element.size_of(ops)).sum()
    }
}

impl<T: MallocSizeOf> MallocSizeOf for Range<T> {
    fn size_of(&self, ops: &mut MallocSizeOfOps) -> usize {
        self.start.size_of(ops) + self.end.size_of(ops)
    }
}

impl<T: MallocSizeOf> MallocSizeOf for RangeInclusive<T> {
    fn size_of(&self, ops: &mut MallocSizeOfOps) -> usize {
        self.start().size_of(ops) + self.end().size_of(ops)
    }
}

macro_rules! malloc_size_of_hash_set {
    ($ty:ty) => {
        impl<T, S> MallocShallowSizeOf for $ty
        where
            T: Eq + Hash,
            S: BuildHasher,
        {
            fn shallow_size_of(&self, ops: &mut MallocSizeOfOps) -> usize {
                if ops.has_malloc_enclosing_size_of() {
                    // The first value from the iterator gives us an interior pointer.
                    // `ops.malloc_enclosing_size_of()` then gives us the storage size.
                    // This assumes that the `HashSet`'s contents (values and hashes)
                    // are all stored in a single contiguous heap allocation.
                    self.iter()
                        .next()
                        .map_or(0, |t| unsafe { ops.malloc_enclosing_size_of(t) })
                } else {
                    // An estimate.
                    self.capacity() * (size_of::<T>() + size_of::<usize>())
                }
            }
        }

        impl<T, S> MallocSizeOf for $ty
        where
            T: Eq + Hash + MallocSizeOf,
            S: BuildHasher,
        {
            fn size_of(&self, ops: &mut MallocSizeOfOps) -> usize {
                let mut n = self.shallow_size_of(ops);
                for t in self.iter() {
                    n += t.size_of(ops);
                }
                n
            }
        }
    };
}

malloc_size_of_hash_set!(std::collections::HashSet<T, S>);

macro_rules! malloc_size_of_hash_map {
    ($ty:ty) => {
        impl<K, V, S> MallocShallowSizeOf for $ty
        where
            K: Eq + Hash,
            S: BuildHasher,
        {
            fn shallow_size_of(&self, ops: &mut MallocSizeOfOps) -> usize {
                // See the implementation for std::collections::HashSet for details.
                if ops.has_malloc_enclosing_size_of() {
                    self.values()
                        .next()
                        .map_or(0, |v| unsafe { ops.malloc_enclosing_size_of(v) })
                } else {
                    self.capacity() * (size_of::<V>() + size_of::<K>() + size_of::<usize>())
                }
            }
        }

        impl<K, V, S> MallocSizeOf for $ty
        where
            K: Eq + Hash + MallocSizeOf,
            V: MallocSizeOf,
            S: BuildHasher,
        {
            fn size_of(&self, ops: &mut MallocSizeOfOps) -> usize {
                let mut n = self.shallow_size_of(ops);
                for (k, v) in self.iter() {
                    n += k.size_of(ops);
                    n += v.size_of(ops);
                }
                n
            }
        }

        impl<K, V, S> MallocConditionalSizeOf for $ty
        where
            K: Eq + Hash + MallocSizeOf,
            V: MallocConditionalSizeOf,
            S: BuildHasher,
        {
            fn conditional_size_of(&self, ops: &mut MallocSizeOfOps) -> usize {
                let mut n = self.shallow_size_of(ops);
                for (k, v) in self.iter() {
                    n += k.size_of(ops);
                    n += v.conditional_size_of(ops);
                }
                n
            }
        }
    };
}

malloc_size_of_hash_map!(std::collections::HashMap<K, V, S>);

impl<K, V> MallocShallowSizeOf for std::collections::BTreeMap<K, V>
where
    K: Eq + Hash,
{
    fn shallow_size_of(&self, ops: &mut MallocSizeOfOps) -> usize {
        if ops.has_malloc_enclosing_size_of() {
            self.values()
                .next()
                .map_or(0, |v| unsafe { ops.malloc_enclosing_size_of(v) })
        } else {
            self.len() * (size_of::<V>() + size_of::<K>() + size_of::<usize>())
        }
    }
}

impl<K, V> MallocSizeOf for std::collections::BTreeMap<K, V>
where
    K: Eq + Hash + MallocSizeOf,
    V: MallocSizeOf,
{
    fn size_of(&self, ops: &mut MallocSizeOfOps) -> usize {
        let mut n = self.shallow_size_of(ops);
        for (k, v) in self.iter() {
            n += k.size_of(ops);
            n += v.size_of(ops);
        }
        n
    }
}

impl<K, V> MallocSizeOf for hashlink::LruCache<K, V>
where
    K: Eq + Hash + MallocSizeOf,
    V: MallocSizeOf,
{
    fn size_of(&self, ops: &mut MallocSizeOfOps) -> usize {
        // LruCache is a wrapper around LinkedHashMap, which unfortunately does not expose capacity.
        let pointer_size = size_of::<*const ()>();
        self.iter()
            .map(|(key, value)| {
                // We estimate the size here by assuming that each LinkedHashMap entry costs the
                // slot itself plus one pointers for each of the two links, and then the size of the
                // key and value.
                (3 * pointer_size) + size_of::<(K, V)>() + key.size_of(ops) + value.size_of(ops)
            })
            .sum()
    }
}

impl<K, V> MallocConditionalSizeOf for hashlink::LruCache<K, V>
where
    K: Eq + Hash + MallocConditionalSizeOf,
    V: MallocConditionalSizeOf,
{
    fn conditional_size_of(&self, ops: &mut MallocSizeOfOps) -> usize {
        // LruCache is a wrapper around LinkedHashMap, which unfortunately does not expose capacity.
        let pointer_size = size_of::<*const ()>();
        self.iter()
            .map(|(key, value)| {
                // We estimate the size here by assuming that each LinkedHashMap entry costs the
                // slot itself plus one pointers for each of the two links, and then the size of the
                // key and value.
                (3 * pointer_size) +
                    size_of::<(K, V)>() +
                    key.conditional_size_of(ops) +
                    value.conditional_size_of(ops)
            })
            .sum()
    }
}

// PhantomData is always 0.
impl<T> MallocSizeOf for std::marker::PhantomData<T> {
    fn size_of(&self, _ops: &mut MallocSizeOfOps) -> usize {
        0
    }
}

impl<T: MallocSizeOf> MallocSizeOf for OnceCell<T> {
    fn size_of(&self, ops: &mut MallocSizeOfOps) -> usize {
        self.get()
            .map(|interior| interior.size_of(ops))
            .unwrap_or_default()
    }
}

impl<T: MallocConditionalSizeOf> MallocConditionalSizeOf for OnceCell<T> {
    fn conditional_size_of(&self, ops: &mut MallocSizeOfOps) -> usize {
        self.get()
            .map(|interior| interior.conditional_size_of(ops))
            .unwrap_or_default()
    }
}

impl<T: MallocSizeOf> MallocSizeOf for OnceLock<T> {
    fn size_of(&self, ops: &mut MallocSizeOfOps) -> usize {
        self.get()
            .map(|interior| interior.size_of(ops))
            .unwrap_or_default()
    }
}

impl<T: MallocConditionalSizeOf> MallocConditionalSizeOf for OnceLock<T> {
    fn conditional_size_of(&self, ops: &mut MallocSizeOfOps) -> usize {
        self.get()
            .map(|interior| interior.conditional_size_of(ops))
            .unwrap_or_default()
    }
}

impl MallocSizeOf for Once {
    fn size_of(&self, _ops: &mut MallocSizeOfOps) -> usize {
        // Currently hard to measure
        0
    }
}

// See https://github.com/rust-lang/rust/issues/68318:
// We don't want MallocSizeOf to be defined for Rc and Arc. If negative trait bounds are
// ever allowed, this code should be uncommented.  Instead, there is a compile-fail test for
// this.
// impl<T> !MallocSizeOf for Arc<T> { }
// impl<T> !MallocShallowSizeOf for Arc<T> { }

impl<T> MallocUnconditionalShallowSizeOf for servo_arc::Arc<T> {
    fn unconditional_shallow_size_of(&self, ops: &mut MallocSizeOfOps) -> usize {
        unsafe { ops.malloc_size_of(self.heap_ptr()) }
    }
}

impl<T: MallocSizeOf> MallocUnconditionalSizeOf for servo_arc::Arc<T> {
    fn unconditional_size_of(&self, ops: &mut MallocSizeOfOps) -> usize {
        self.unconditional_shallow_size_of(ops) + (**self).size_of(ops)
    }
}

impl<T> MallocConditionalShallowSizeOf for servo_arc::Arc<T> {
    fn conditional_shallow_size_of(&self, ops: &mut MallocSizeOfOps) -> usize {
        if ops.have_seen_ptr(self.heap_ptr()) {
            0
        } else {
            self.unconditional_shallow_size_of(ops)
        }
    }
}

impl<T: MallocSizeOf> MallocConditionalSizeOf for servo_arc::Arc<T> {
    fn conditional_size_of(&self, ops: &mut MallocSizeOfOps) -> usize {
        if ops.have_seen_ptr(self.heap_ptr()) {
            0
        } else {
            self.unconditional_size_of(ops)
        }
    }
}

/// Recover the allocation base: `Arc::as_ptr`/`Rc::as_ptr` point at the data
/// after the two reference counts in the `#[repr(C)]` heap allocation.
pub fn refcounted_allocation_base<T>(data: *const T) -> *const T {
    let data_offset = std::mem::align_of::<T>().max(std::mem::size_of::<usize>() * 2);
    data.wrapping_byte_sub(data_offset)
}

impl<T> MallocUnconditionalShallowSizeOf for Arc<T> {
    fn unconditional_shallow_size_of(&self, ops: &mut MallocSizeOfOps) -> usize {
        unsafe { ops.malloc_size_of(refcounted_allocation_base(Arc::as_ptr(self))) }
    }
}

impl<T: MallocSizeOf> MallocUnconditionalSizeOf for Arc<T> {
    fn unconditional_size_of(&self, ops: &mut MallocSizeOfOps) -> usize {
        self.unconditional_shallow_size_of(ops) + (**self).size_of(ops)
    }
}

impl<T> MallocConditionalShallowSizeOf for Arc<T> {
    fn conditional_shallow_size_of(&self, ops: &mut MallocSizeOfOps) -> usize {
        if ops.have_seen_ptr(Arc::as_ptr(self)) {
            0
        } else {
            self.unconditional_shallow_size_of(ops)
        }
    }
}

impl<T: MallocSizeOf> MallocConditionalSizeOf for Arc<T> {
    fn conditional_size_of(&self, ops: &mut MallocSizeOfOps) -> usize {
        if ops.have_seen_ptr(Arc::as_ptr(self)) {
            0
        } else {
            self.unconditional_size_of(ops)
        }
    }
}

impl<T> MallocUnconditionalShallowSizeOf for Rc<T> {
    fn unconditional_shallow_size_of(&self, ops: &mut MallocSizeOfOps) -> usize {
        unsafe { ops.malloc_size_of(refcounted_allocation_base(Rc::as_ptr(self))) }
    }
}

impl<T: MallocSizeOf> MallocUnconditionalSizeOf for Rc<T> {
    fn unconditional_size_of(&self, ops: &mut MallocSizeOfOps) -> usize {
        self.unconditional_shallow_size_of(ops) + (**self).size_of(ops)
    }
}

impl<T: MallocSizeOf> MallocConditionalSizeOf for Rc<T> {
    fn conditional_size_of(&self, ops: &mut MallocSizeOfOps) -> usize {
        if ops.have_seen_ptr(Rc::as_ptr(self)) {
            0
        } else {
            self.unconditional_size_of(ops)
        }
    }
}

impl<T: MallocSizeOf> MallocSizeOf for std::sync::Weak<T> {
    fn size_of(&self, _: &mut MallocSizeOfOps) -> usize {
        // A weak reference to the data necessarily has another strong reference
        // somewhere else where it can be measured or...it's been released and is zero.
        0
    }
}

impl MallocSizeOf for bytes::Bytes {
    fn size_of(&self, _ops: &mut MallocSizeOfOps) -> usize {
        // This is an underapproximation but because it is efficiently stored, we might not have the correct data.
        if self.is_unique() { self.len() } else { 0 }
    }
}

impl MallocSizeOf for bytes::BytesMut {
    fn size_of(&self, _ops: &mut MallocSizeOfOps) -> usize {
        // This is an underapproximation but because it is efficiently stored, we might not have the correct data.
        self.len()
    }
}

/// If a mutex is stored directly as a member of a data type that is being measured,
/// it is the unique owner of its contents and deserves to be measured.
///
/// If a mutex is stored inside of an Arc value as a member of a data type that is being measured,
/// the Arc will not be automatically measured so there is no risk of overcounting the mutex's
/// contents.
impl<T: MallocSizeOf> MallocSizeOf for std::sync::Mutex<T> {
    fn size_of(&self, ops: &mut MallocSizeOfOps) -> usize {
        (*self.lock().unwrap()).size_of(ops)
    }
}

impl<T: MallocSizeOf> MallocSizeOf for std::sync::RwLock<T> {
    fn size_of(&self, ops: &mut MallocSizeOfOps) -> usize {
        (*self.read().unwrap()).size_of(ops)
    }
}

impl<T: MallocSizeOf> MallocSizeOf for parking_lot::Mutex<T> {
    fn size_of(&self, ops: &mut MallocSizeOfOps) -> usize {
        (*self.lock()).size_of(ops)
    }
}

impl<T: MallocSizeOf> MallocSizeOf for tokio::sync::Mutex<T> {
    fn size_of(&self, ops: &mut MallocSizeOfOps) -> usize {
        self.blocking_lock().size_of(ops)
    }
}

impl<T: MallocSizeOf> MallocSizeOf for tokio::sync::RwLock<T> {
    fn size_of(&self, ops: &mut MallocSizeOfOps) -> usize {
        self.blocking_read().size_of(ops)
    }
}

impl<T: MallocSizeOf> MallocSizeOf for parking_lot::RwLock<T> {
    fn size_of(&self, ops: &mut MallocSizeOfOps) -> usize {
        (*self.read()).size_of(ops)
    }
}

impl<T: MallocConditionalSizeOf> MallocConditionalSizeOf for parking_lot::RwLock<T> {
    fn conditional_size_of(&self, ops: &mut MallocSizeOfOps) -> usize {
        (*self.read()).conditional_size_of(ops)
    }
}

impl<T: MallocSizeOf, Unit> MallocSizeOf for euclid::Length<T, Unit> {
    fn size_of(&self, ops: &mut MallocSizeOfOps) -> usize {
        self.0.size_of(ops)
    }
}

impl<T: MallocSizeOf, Src, Dst> MallocSizeOf for euclid::Scale<T, Src, Dst> {
    fn size_of(&self, ops: &mut MallocSizeOfOps) -> usize {
        self.0.size_of(ops)
    }
}

impl<T: MallocSizeOf, U> MallocSizeOf for euclid::Point2D<T, U> {
    fn size_of(&self, ops: &mut MallocSizeOfOps) -> usize {
        self.x.size_of(ops) + self.y.size_of(ops)
    }
}

impl<T: MallocSizeOf, U> MallocSizeOf for euclid::Box2D<T, U> {
    fn size_of(&self, ops: &mut MallocSizeOfOps) -> usize {
        self.min.size_of(ops) + self.max.size_of(ops)
    }
}

impl<T: MallocSizeOf, U> MallocSizeOf for euclid::Vector3D<T, U> {
    fn size_of(&self, ops: &mut MallocSizeOfOps) -> usize {
        self.x.size_of(ops) + self.y.size_of(ops) + self.z.size_of(ops)
    }
}

impl<T: MallocSizeOf, U> MallocSizeOf for euclid::Rect<T, U> {
    fn size_of(&self, ops: &mut MallocSizeOfOps) -> usize {
        self.origin.size_of(ops) + self.size.size_of(ops)
    }
}

impl<T: MallocSizeOf, U> MallocSizeOf for euclid::SideOffsets2D<T, U> {
    fn size_of(&self, ops: &mut MallocSizeOfOps) -> usize {
        self.top.size_of(ops) +
            self.right.size_of(ops) +
            self.bottom.size_of(ops) +
            self.left.size_of(ops)
    }
}

impl<T: MallocSizeOf, U> MallocSizeOf for euclid::Size2D<T, U> {
    fn size_of(&self, ops: &mut MallocSizeOfOps) -> usize {
        self.width.size_of(ops) + self.height.size_of(ops)
    }
}

impl<T: MallocSizeOf, Src, Dst> MallocSizeOf for euclid::Transform2D<T, Src, Dst> {
    fn size_of(&self, ops: &mut MallocSizeOfOps) -> usize {
        self.m11.size_of(ops) +
            self.m12.size_of(ops) +
            self.m21.size_of(ops) +
            self.m22.size_of(ops) +
            self.m31.size_of(ops) +
            self.m32.size_of(ops)
    }
}

impl<T: MallocSizeOf, Src, Dst> MallocSizeOf for euclid::Transform3D<T, Src, Dst> {
    fn size_of(&self, ops: &mut MallocSizeOfOps) -> usize {
        self.m11.size_of(ops) +
            self.m12.size_of(ops) +
            self.m13.size_of(ops) +
            self.m14.size_of(ops) +
            self.m21.size_of(ops) +
            self.m22.size_of(ops) +
            self.m23.size_of(ops) +
            self.m24.size_of(ops) +
            self.m31.size_of(ops) +
            self.m32.size_of(ops) +
            self.m33.size_of(ops) +
            self.m34.size_of(ops) +
            self.m41.size_of(ops) +
            self.m42.size_of(ops) +
            self.m43.size_of(ops) +
            self.m44.size_of(ops)
    }
}

impl<T: MallocSizeOf, Src, Dst> MallocSizeOf for euclid::RigidTransform3D<T, Src, Dst> {
    fn size_of(&self, ops: &mut MallocSizeOfOps) -> usize {
        self.rotation.i.size_of(ops) +
            self.rotation.j.size_of(ops) +
            self.rotation.k.size_of(ops) +
            self.rotation.r.size_of(ops) +
            self.translation.x.size_of(ops) +
            self.translation.y.size_of(ops) +
            self.translation.z.size_of(ops)
    }
}

impl MallocSizeOf for url::Host {
    fn size_of(&self, ops: &mut MallocSizeOfOps) -> usize {
        match *self {
            url::Host::Domain(ref s) => s.size_of(ops),
            _ => 0,
        }
    }
}

impl MallocSizeOf for url::Url {
    fn size_of(&self, ops: &mut MallocSizeOfOps) -> usize {
        // TODO: This is an estimate, but a real size should be calculated in `rust-url` once
        // it has support for `malloc_size_of`.
        self.to_string().size_of(ops)
    }
}

impl<T: MallocSizeOf, U> MallocSizeOf for euclid::Vector2D<T, U> {
    fn size_of(&self, ops: &mut MallocSizeOfOps) -> usize {
        self.x.size_of(ops) + self.y.size_of(ops)
    }
}

impl<Static: string_cache::StaticAtomSet> MallocSizeOf for string_cache::Atom<Static> {
    fn size_of(&self, _ops: &mut MallocSizeOfOps) -> usize {
        0
    }
}

impl MallocSizeOf for usvg::Tree {
    fn size_of(&self, ops: &mut MallocSizeOfOps) -> usize {
        let root = self.root();
        let linear_gradients = self.linear_gradients();
        let radial_gradients = self.radial_gradients();
        let patterns = self.patterns();
        let clip_paths = self.clip_paths();
        let masks = self.masks();
        let filters = self.filters();
        let fontdb = self.fontdb();

        let mut sum = root.size_of(ops) +
            linear_gradients.size_of(ops) +
            radial_gradients.size_of(ops) +
            patterns.size_of(ops) +
            clip_paths.size_of(ops) +
            masks.size_of(ops) +
            filters.size_of(ops);

        sum += fontdb.conditional_size_of(ops);

        if ops.has_malloc_enclosing_size_of() {
            unsafe {
                sum += ops.malloc_enclosing_size_of(root);
                if !linear_gradients.is_empty() {
                    sum += ops.malloc_enclosing_size_of(linear_gradients.as_ptr());
                }
                if !radial_gradients.is_empty() {
                    sum += ops.malloc_enclosing_size_of(radial_gradients.as_ptr());
                }
                if !patterns.is_empty() {
                    sum += ops.malloc_enclosing_size_of(patterns.as_ptr());
                }
                if !clip_paths.is_empty() {
                    sum += ops.malloc_enclosing_size_of(clip_paths.as_ptr());
                }
                if !masks.is_empty() {
                    sum += ops.malloc_enclosing_size_of(masks.as_ptr());
                }
                if !filters.is_empty() {
                    sum += ops.malloc_enclosing_size_of(filters.as_ptr());
                }
            }
        }
        sum
    }
}

impl MallocSizeOf for usvg::Group {
    fn size_of(&self, ops: &mut MallocSizeOfOps) -> usize {
        let id = self.id();
        let children = self.children();
        let filters = self.filters();
        let clip_path = self.clip_path();

        let mut sum =
            id.size_of(ops) + children.size_of(ops) + filters.size_of(ops) + clip_path.size_of(ops);

        if ops.has_malloc_enclosing_size_of() {
            unsafe {
                if !id.is_empty() {
                    sum += ops.malloc_enclosing_size_of(id.as_ptr());
                }
                if let Some(c) = clip_path {
                    sum += ops.malloc_enclosing_size_of(c)
                }
                if !children.is_empty() {
                    sum += ops.malloc_enclosing_size_of(children.as_ptr());
                }
                if !filters.is_empty() {
                    sum += ops.malloc_enclosing_size_of(filters.as_ptr());
                }
            }
        }
        sum
    }
}

impl MallocSizeOf for usvg::Node {
    fn size_of(&self, ops: &mut MallocSizeOfOps) -> usize {
        let id = self.id();

        let mut sum = id.size_of(ops);
        if ops.has_malloc_enclosing_size_of() {
            unsafe {
                if !id.is_empty() {
                    sum += ops.malloc_enclosing_size_of(id.as_ptr())
                }
            }
        }
        match self {
            usvg::Node::Group(group) => {
                sum += group.size_of(ops);
                if ops.has_malloc_enclosing_size_of() {
                    unsafe { sum += ops.malloc_enclosing_size_of(group) }
                }
            },
            usvg::Node::Path(path) => {
                sum += path.size_of(ops);
                if ops.has_malloc_enclosing_size_of() {
                    unsafe { sum += ops.malloc_enclosing_size_of(path) }
                }
            },
            usvg::Node::Image(image) => {
                sum += image.size_of(ops);
            },
            usvg::Node::Text(text) => {
                sum += text.size_of(ops);
            },
        };
        sum
    }
}

impl MallocSizeOf for usvg::Path {
    fn size_of(&self, ops: &mut MallocSizeOfOps) -> usize {
        let id = self.id();
        let data = self.data();
        let fill = self.fill();
        let stroke = self.stroke();

        let mut sum = id.size_of(ops) + data.size_of(ops) + fill.size_of(ops) + stroke.size_of(ops);
        if ops.has_malloc_enclosing_size_of() {
            unsafe {
                if !id.is_empty() {
                    sum += ops.malloc_enclosing_size_of(id.as_ptr());
                }
                sum += ops.malloc_enclosing_size_of(data);
                if let Some(f) = fill {
                    sum += ops.malloc_enclosing_size_of(f)
                }
                if let Some(s) = stroke {
                    sum += ops.malloc_enclosing_size_of(s)
                }
            }
        }
        sum
    }
}
impl MallocSizeOf for tiny_skia_path::Path {
    fn size_of(&self, ops: &mut MallocSizeOfOps) -> usize {
        let verbs = self.verbs();
        let points = self.points();

        let mut sum = verbs.size_of(ops) + points.size_of(ops);
        if ops.has_malloc_enclosing_size_of() {
            unsafe {
                if !points.is_empty() {
                    sum += ops.malloc_enclosing_size_of(points.as_ptr());
                }
                if !verbs.is_empty() {
                    sum += ops.malloc_enclosing_size_of(verbs.as_ptr());
                }
            }
        }

        sum
    }
}

impl MallocSizeOf for usvg::ClipPath {
    fn size_of(&self, ops: &mut MallocSizeOfOps) -> usize {
        let id = self.id();
        let clip_path = self.clip_path();
        let root = self.root();

        let mut sum = id.size_of(ops) + clip_path.size_of(ops) + root.size_of(ops);
        if ops.has_malloc_enclosing_size_of() {
            unsafe {
                sum += ops.malloc_enclosing_size_of(root);
                if !id.is_empty() {
                    sum += ops.malloc_enclosing_size_of(id.as_ptr());
                }
                if let Some(c) = clip_path {
                    sum += c.size_of(ops)
                }
            }
        }
        sum
    }
}

impl<'a> MallocSizeOf for usvg::Options<'a> {
    fn size_of(&self, ops: &mut MallocSizeOfOps) -> usize {
        self.font_family.size_of(ops) +
            self.languages.size_of(ops) +
            self.style_sheet.size_of(ops) +
            self.fontdb.conditional_size_of(ops) +
            self.resources_dir.size_of(ops)
    }
}

impl MallocSizeOf for usvg::Font {
    fn size_of(&self, ops: &mut MallocSizeOfOps) -> usize {
        self.families().size_of(ops) + self.variations().size_of(ops)
    }
}

// Placeholder for unique case where internals of Sender cannot be measured.
// malloc size of is 0 macro complains about type supplied!
impl<T> MallocSizeOf for crossbeam_channel::Sender<T> {
    fn size_of(&self, _ops: &mut MallocSizeOfOps) -> usize {
        0
    }
}

impl<T> MallocSizeOf for crossbeam_channel::Receiver<T> {
    fn size_of(&self, _ops: &mut MallocSizeOfOps) -> usize {
        0
    }
}

impl<T> MallocSizeOf for tokio::sync::mpsc::UnboundedSender<T> {
    fn size_of(&self, _ops: &mut MallocSizeOfOps) -> usize {
        0
    }
}

impl<T> MallocSizeOf for tokio::sync::oneshot::Sender<T> {
    fn size_of(&self, _ops: &mut MallocSizeOfOps) -> usize {
        0
    }
}

impl<T> MallocSizeOf for ipc_channel::ipc::IpcSender<T> {
    fn size_of(&self, _ops: &mut MallocSizeOfOps) -> usize {
        0
    }
}

impl<T> MallocSizeOf for ipc_channel::ipc::IpcReceiver<T> {
    fn size_of(&self, _ops: &mut MallocSizeOfOps) -> usize {
        0
    }
}

impl MallocSizeOf for ipc_channel::ipc::IpcSharedMemory {
    fn size_of(&self, _ops: &mut MallocSizeOfOps) -> usize {
        self.len()
    }
}

impl MallocSizeOf for vello_cpu::Pixmap {
    fn size_of(&self, ops: &mut MallocSizeOfOps) -> usize {
        let data = self.data();
        if data.is_empty() {
            0
        } else {
            unsafe { ops.malloc_size_of(data.as_ptr()) }
        }
    }
}

impl<T> MallocSizeOf for std::sync::mpsc::Sender<T> {
    fn size_of(&self, _ops: &mut MallocSizeOfOps) -> usize {
        0
    }
}

impl MallocSizeOf for servo_arc::Arc<ComputedValues> {
    fn size_of(&self, ops: &mut MallocSizeOfOps) -> usize {
        self.conditional_size_of(ops)
    }
}

impl MallocSizeOf for http::HeaderMap {
    fn size_of(&self, ops: &mut MallocSizeOfOps) -> usize {
        // The headermap in http is more complicated than a simple hashmap
        // However, this should give us a reasonable approximation.
        self.iter()
            .map(|entry| entry.0.size_of(ops) + entry.1.size_of(ops))
            .sum()
    }
}

impl<'a> MallocSizeOf for Cookie<'a> {
    fn size_of(&self, ops: &mut MallocSizeOfOps) -> usize {
        // While the cookie storage can be more efficient by using the same striing it is unlikely that the values have this property.
        // We take the string that is probably allocated in cookie an allocate it here to get the correct heap size.
        self.value().to_owned().size_of(ops)
    }
}

impl MallocSizeOf for data_url::mime::Mime {
    fn size_of(&self, ops: &mut MallocSizeOfOps) -> usize {
        self.type_.size_of(ops) + self.parameters.size_of(ops) + self.subtype.size_of(ops)
    }
}

impl<T> MallocSizeOf for hyper_serde::Serde<T>
where
    T: MallocSizeOf,
    for<'a> hyper_serde::Ser<'a, T>: serde_core::Serialize,
    for<'de> hyper_serde::De<T>: serde_core::Deserialize<'de>,
{
    fn size_of(&self, ops: &mut MallocSizeOfOps) -> usize {
        self.0.size_of(ops)
    }
}

impl MallocSizeOf for keyboard_types::KeyboardEvent {
    fn size_of(&self, ops: &mut MallocSizeOfOps) -> usize {
        // All other fields are not necessary
        match &self.key {
            keyboard_types::Key::Character(string) => string.size_of(ops),
            keyboard_types::Key::Named(_) => 0,
        }
    }
}

impl MallocSizeOf for content_security_policy::Violation {
    fn size_of(&self, ops: &mut MallocSizeOfOps) -> usize {
        self.directive.size_of(ops) + self.policy.size_of(ops) + self.resource.size_of(ops)
    }
}

impl MallocSizeOf for content_security_policy::Directive {
    fn size_of(&self, ops: &mut MallocSizeOfOps) -> usize {
        self.name.size_of(ops) + self.value.size_of(ops)
    }
}

impl MallocSizeOf for content_security_policy::ViolationResource {
    fn size_of(&self, ops: &mut MallocSizeOfOps) -> usize {
        match self {
            content_security_policy::ViolationResource::Url(url) => url.size_of(ops),
            content_security_policy::ViolationResource::Inline { sample } => sample.size_of(ops),
            content_security_policy::ViolationResource::TrustedTypePolicy { sample } => {
                sample.size_of(ops)
            },
            content_security_policy::ViolationResource::TrustedTypeSink { sample } => {
                sample.size_of(ops)
            },
            content_security_policy::ViolationResource::Eval { sample } => sample.size_of(ops),
            content_security_policy::ViolationResource::WasmEval => 0,
        }
    }
}

impl MallocSizeOf for content_security_policy::Policy {
    fn size_of(&self, ops: &mut MallocSizeOfOps) -> usize {
        self.directive_set.size_of(ops) + self.disposition.size_of(ops) + self.source.size_of(ops)
    }
}

impl MallocSizeOf for content_security_policy::CspList {
    fn size_of(&self, ops: &mut MallocSizeOfOps) -> usize {
        self.0.size_of(ops)
    }
}

malloc_size_of_hash_map!(indexmap::IndexMap<K, V, S>);
malloc_size_of_hash_set!(indexmap::IndexSet<T, S>);

malloc_size_of_is_0!(bool, char, str);
malloc_size_of_is_0!(f32, f64);
malloc_size_of_is_0!(i8, i16, i32, i64, i128, isize);
malloc_size_of_is_0!(u8, u16, u32, u64, u128, usize);

malloc_size_of_is_0!(uuid::Uuid);
malloc_size_of_is_0!(app_units::Au);
malloc_size_of_is_0!(content_security_policy::Destination);
malloc_size_of_is_0!(content_security_policy::PolicyDisposition);
malloc_size_of_is_0!(content_security_policy::PolicySource);
malloc_size_of_is_0!(content_security_policy::sandboxing_directive::SandboxingFlagSet);
malloc_size_of_is_0!(encoding_rs::Decoder);
malloc_size_of_is_0!(font_types::Tag);
malloc_size_of_is_0!(http::StatusCode);
malloc_size_of_is_0!(http::Method);
malloc_size_of_is_0!(icu_locale_core::subtags::Language);
malloc_size_of_is_0!(keyboard_types::Code);
malloc_size_of_is_0!(keyboard_types::Modifiers);
malloc_size_of_is_0!(headers::ContentType); // ContentType stores a mime type which is most likely an interned string
malloc_size_of_is_0!(mime::Mime);
malloc_size_of_is_0!(resvg::usvg::fontdb::ID);
malloc_size_of_is_0!(resvg::usvg::fontdb::Style);
malloc_size_of_is_0!(resvg::usvg::fontdb::Weight);
malloc_size_of_is_0!(resvg::usvg::fontdb::Stretch);
malloc_size_of_is_0!(resvg::usvg::fontdb::Language);
// The Skrifa font type isn't zero-sized, but it's opaque to us, so
// we cannot effectively measure it.
malloc_size_of_is_0!(skrifa::Font);
malloc_size_of_is_0!(std::num::NonZeroU16);
malloc_size_of_is_0!(std::num::NonZeroU32);
malloc_size_of_is_0!(std::num::NonZeroU64);
malloc_size_of_is_0!(std::num::NonZeroUsize);
malloc_size_of_is_0!(std::sync::atomic::AtomicBool);
malloc_size_of_is_0!(std::sync::atomic::AtomicI32);
malloc_size_of_is_0!(std::sync::atomic::AtomicIsize);
malloc_size_of_is_0!(std::sync::atomic::AtomicU32);
malloc_size_of_is_0!(std::sync::atomic::AtomicU8);
malloc_size_of_is_0!(std::sync::atomic::AtomicUsize);
malloc_size_of_is_0!(std::time::Duration);
malloc_size_of_is_0!(std::time::Instant);
malloc_size_of_is_0!(std::time::SystemTime);
malloc_size_of_is_0!(style::data::ElementDataWrapper);
malloc_size_of_is_0!(style::font_face::SourceList);
malloc_size_of_is_0!(style::properties::ComputedValues);
malloc_size_of_is_0!(style::properties::declaration_block::PropertyDeclarationBlock);
malloc_size_of_is_0!(style::queries::values::PrefersColorScheme);
malloc_size_of_is_0!(style::queries::values::PrefersContrast);
malloc_size_of_is_0!(style::queries::values::PrefersReducedMotion);
malloc_size_of_is_0!(style::queries::values::PrefersReducedTransparency);
malloc_size_of_is_0!(style::stylesheets::Stylesheet);
malloc_size_of_is_0!(style::stylesheets::FontFaceRule);
malloc_size_of_is_0!(style::values::specified::source_size_list::SourceSizeList);
malloc_size_of_is_0!(time::Duration);
malloc_size_of_is_0!(unicode_bidi::Level);
malloc_size_of_is_0!(unicode_script::Script);
malloc_size_of_is_0!(std::net::TcpStream);
malloc_size_of_is_0!(memmap2::Mmap);
malloc_size_of_is_0!(webrender_api::FontInstanceOptions);

malloc_size_of_is_0!(taffy::Layout);
malloc_size_of_is_0!(taffy::Baselines);
malloc_size_of_is_0!(taffy::DetailedGridItemsInfo);
malloc_size_of_is_0!(taffy::DetailedGridLanesItemInfo);
impl<T> MallocSizeOf for taffy::Line<T>
where
    T: MallocSizeOf,
{
    fn size_of(&self, ops: &mut MallocSizeOfOps) -> usize {
        self.start.size_of(ops) + self.end.size_of(ops)
    }
}
impl<T> MallocSizeOf for taffy::DetailedGridInfo<T>
where
    T: MallocSizeOf + taffy::CheapCloneStr,
{
    fn size_of(&self, ops: &mut MallocSizeOfOps) -> usize {
        self.items.size_of(ops) +
            self.rows.positions.size_of(ops) +
            self.columns.positions.size_of(ops)
    }
}

impl<T> MallocSizeOf for taffy::DetailedGridLanesInfo<T>
where
    T: MallocSizeOf + taffy::CheapCloneStr,
{
    fn size_of(&self, ops: &mut MallocSizeOfOps) -> usize {
        self.items.size_of(ops) + self.tracks.positions.size_of(ops)
    }
}

impl MallocSizeOf for urlpattern::UrlPattern {
    fn size_of(&self, _ops: &mut MallocSizeOfOps) -> usize {
        // This is an approximation
        self.protocol().len() +
            self.username().len() +
            self.password().len() +
            self.hostname().len() +
            self.port().len() +
            self.pathname().len() +
            self.search().len() +
            self.hash().len()
    }
}

impl<S: tendril::TendrilSink<tendril::fmt::UTF8, A>, A: tendril::Atomicity> MallocSizeOf
    for tendril::stream::LossyDecoder<S, A>
{
    fn size_of(&self, _: &mut MallocSizeOfOps) -> usize {
        0
    }
}

impl<F: tendril::Format> MallocSizeOf for tendril::SendTendril<F> {
    fn size_of(&self, _: &mut MallocSizeOfOps) -> usize {
        0
    }
}

macro_rules! malloc_size_of_is_webrender_malloc_size_of(
    ($($ty:ty),+) => (
        $(
            impl MallocSizeOf for $ty {
                fn size_of(&self, _: &mut MallocSizeOfOps) -> usize {
                    let mut ops = wr_malloc_size_of::MallocSizeOfOps::new(servo_allocator::usable_size, None);
                    <$ty as wr_malloc_size_of::MallocSizeOf>::size_of(self, &mut ops)
                }
            }
        )+
    );
);

malloc_size_of_is_webrender_malloc_size_of!(webrender::FastTransform<webrender_api::units::LayoutPixel, webrender_api::units::LayoutPixel>);
malloc_size_of_is_webrender_malloc_size_of!(webrender_api::BorderRadius);
malloc_size_of_is_webrender_malloc_size_of!(webrender_api::BorderStyle);
malloc_size_of_is_webrender_malloc_size_of!(webrender_api::BoxShadowClipMode);
malloc_size_of_is_webrender_malloc_size_of!(webrender_api::ColorF);
malloc_size_of_is_webrender_malloc_size_of!(webrender_api::Epoch);
malloc_size_of_is_webrender_malloc_size_of!(webrender_api::ExtendMode);
malloc_size_of_is_webrender_malloc_size_of!(webrender_api::ExternalScrollId);
malloc_size_of_is_webrender_malloc_size_of!(webrender_api::FontInstanceFlags);
malloc_size_of_is_webrender_malloc_size_of!(webrender_api::FontInstanceKey);
malloc_size_of_is_webrender_malloc_size_of!(webrender_api::FontInstancePlatformOptions);
malloc_size_of_is_webrender_malloc_size_of!(webrender_api::FontKey);
malloc_size_of_is_webrender_malloc_size_of!(webrender_api::FontVariation);
malloc_size_of_is_webrender_malloc_size_of!(webrender_api::GlyphInstance);
malloc_size_of_is_webrender_malloc_size_of!(webrender_api::GradientStop);
malloc_size_of_is_webrender_malloc_size_of!(webrender_api::ImageKey);
malloc_size_of_is_webrender_malloc_size_of!(webrender_api::ImageRendering);
malloc_size_of_is_webrender_malloc_size_of!(webrender_api::LineStyle);
malloc_size_of_is_webrender_malloc_size_of!(webrender_api::MixBlendMode);
malloc_size_of_is_webrender_malloc_size_of!(webrender_api::NormalBorder);
malloc_size_of_is_webrender_malloc_size_of!(webrender_api::PipelineId);
malloc_size_of_is_webrender_malloc_size_of!(
    webrender_api::PropertyBindingKey<webrender_api::ColorF>
);
malloc_size_of_is_webrender_malloc_size_of!(webrender_api::ReferenceFrameKind);
malloc_size_of_is_webrender_malloc_size_of!(webrender_api::RepeatMode);
malloc_size_of_is_webrender_malloc_size_of!(webrender_api::SpatialId);
malloc_size_of_is_webrender_malloc_size_of!(webrender_api::StickyOffsetBounds);
malloc_size_of_is_webrender_malloc_size_of!(webrender_api::TransformStyle);

macro_rules! malloc_size_of_is_stylo_malloc_size_of(
    ($($ty:ty),+) => (
        $(
            impl MallocSizeOf for $ty {
                fn size_of(&self, ops: &mut MallocSizeOfOps) -> usize {
                    <$ty as stylo_malloc_size_of::MallocSizeOf>::size_of(self, ops)
                }
            }
        )+
    );
);

impl<S> MallocSizeOf for style::author_styles::GenericAuthorStyles<S>
where
    S: style::stylesheets::StylesheetInDocument
        + std::cmp::PartialEq
        + stylo_malloc_size_of::MallocSizeOf,
{
    fn size_of(&self, ops: &mut MallocSizeOfOps) -> usize {
        <style::author_styles::GenericAuthorStyles<S> as stylo_malloc_size_of::MallocSizeOf>::size_of(self, ops)
    }
}

impl<S> MallocSizeOf for style::stylesheet_set::DocumentStylesheetSet<S>
where
    S: style::stylesheets::StylesheetInDocument
        + std::cmp::PartialEq
        + stylo_malloc_size_of::MallocSizeOf,
{
    fn size_of(&self, ops: &mut MallocSizeOfOps) -> usize {
        <style::stylesheet_set::DocumentStylesheetSet<S> as stylo_malloc_size_of::MallocSizeOf>::size_of(self, ops)
    }
}

impl<T> MallocSizeOf for style::shared_lock::Locked<T> {
    fn size_of(&self, _ops: &mut MallocSizeOfOps) -> usize {
        // TODO: fix this implementation when Locked derives MallocSizeOf.
        0
        // <style::shared_lock::Locked<T> as stylo_malloc_size_of::MallocSizeOf>::size_of(self, ops)
    }
}

impl<T: MallocSizeOf> MallocSizeOf for atomic_refcell::AtomicRefCell<T> {
    fn size_of(&self, ops: &mut MallocSizeOfOps) -> usize {
        self.borrow().size_of(ops)
    }
}

impl<T: stylo_malloc_size_of::MallocSizeOf, const FRACTION_BITS: u16> MallocSizeOf
    for style::values::computed::font::FixedPoint<T, FRACTION_BITS>
{
    fn size_of(&self, ops: &mut MallocSizeOfOps) -> usize {
        <Self as stylo_malloc_size_of::MallocSizeOf>::size_of(self, ops)
    }
}

impl<Integer, Number, LinearStops> MallocSizeOf
    for style::values::generics::easing::TimingFunction<Integer, Number, LinearStops>
where
    Integer: stylo_malloc_size_of::MallocSizeOf,
    Number: stylo_malloc_size_of::MallocSizeOf,
    LinearStops: stylo_malloc_size_of::MallocSizeOf,
{
    fn size_of(&self, ops: &mut MallocSizeOfOps) -> usize {
        <Self as stylo_malloc_size_of::MallocSizeOf>::size_of(self, ops)
    }
}

malloc_size_of_is_stylo_malloc_size_of!(style::properties::PropertyId);
malloc_size_of_is_stylo_malloc_size_of!(style::animation::DocumentAnimationSet);
malloc_size_of_is_stylo_malloc_size_of!(style::attr::AttrIdentifier);
malloc_size_of_is_stylo_malloc_size_of!(style::attr::AttrValue);
malloc_size_of_is_stylo_malloc_size_of!(style::color::AbsoluteColor);
malloc_size_of_is_stylo_malloc_size_of!(style::computed_values::font_variant_caps::T);
malloc_size_of_is_stylo_malloc_size_of!(style::computed_values::font_variant_position::T);
malloc_size_of_is_stylo_malloc_size_of!(style::computed_values::text_decoration_style::T);
malloc_size_of_is_stylo_malloc_size_of!(style::computed_values::text_decoration_thickness::T);
malloc_size_of_is_stylo_malloc_size_of!(style::computed_values::text_rendering::T);
malloc_size_of_is_stylo_malloc_size_of!(style::dom::OpaqueNode);
malloc_size_of_is_stylo_malloc_size_of!(style::font_face::ComputedFontStyleRange);
malloc_size_of_is_stylo_malloc_size_of!(style::font_face::ComputedFontWeightRange);
malloc_size_of_is_stylo_malloc_size_of!(style::font_face::ComputedFontWidthRange);
malloc_size_of_is_stylo_malloc_size_of!(style::font_face::Source);
malloc_size_of_is_stylo_malloc_size_of!(style::invalidation::element::restyle_hints::RestyleHint);
malloc_size_of_is_stylo_malloc_size_of!(style::logical_geometry::WritingMode);
malloc_size_of_is_stylo_malloc_size_of!(style::media_queries::MediaList);
malloc_size_of_is_stylo_malloc_size_of!(style::properties::generated::font_face::Descriptors);
malloc_size_of_is_stylo_malloc_size_of!(
    style::properties::longhands::align_items::computed_value::T
);
malloc_size_of_is_stylo_malloc_size_of!(
    style::properties::longhands::flex_direction::computed_value::T
);
malloc_size_of_is_stylo_malloc_size_of!(style::properties::longhands::flex_wrap::computed_value::T);
malloc_size_of_is_stylo_malloc_size_of!(style::properties::style_structs::Font);
malloc_size_of_is_stylo_malloc_size_of!(style::selector_parser::PseudoElement);
malloc_size_of_is_stylo_malloc_size_of!(style::selector_parser::RestyleDamage);
malloc_size_of_is_stylo_malloc_size_of!(style::selector_parser::Snapshot);
malloc_size_of_is_stylo_malloc_size_of!(style::shared_lock::SharedRwLock);
malloc_size_of_is_stylo_malloc_size_of!(style::stylesheets::DocumentStyleSheet);
malloc_size_of_is_stylo_malloc_size_of!(style::stylesheets::Origin);
malloc_size_of_is_stylo_malloc_size_of!(style::stylist::Stylist);
malloc_size_of_is_stylo_malloc_size_of!(style::values::computed::BorderStyle);
malloc_size_of_is_stylo_malloc_size_of!(style::values::computed::ContentDistribution);
malloc_size_of_is_stylo_malloc_size_of!(style::values::computed::FontFeatureSettings);
malloc_size_of_is_stylo_malloc_size_of!(style::values::computed::FontStyle);
malloc_size_of_is_stylo_malloc_size_of!(style::values::computed::FontWeight);
malloc_size_of_is_stylo_malloc_size_of!(style::values::computed::FontWidth);
malloc_size_of_is_stylo_malloc_size_of!(style::values::computed::FontVariantAlternates);
malloc_size_of_is_stylo_malloc_size_of!(style::values::computed::FontVariantLigatures);
malloc_size_of_is_stylo_malloc_size_of!(style::values::computed::FontVariantNumeric);
malloc_size_of_is_stylo_malloc_size_of!(style::values::computed::FontVariantEastAsian);
malloc_size_of_is_stylo_malloc_size_of!(style::values::computed::font::SingleFontFamily);
malloc_size_of_is_stylo_malloc_size_of!(style::values::specified::align::AlignFlags);
malloc_size_of_is_stylo_malloc_size_of!(style::values::specified::box_::Overflow);
malloc_size_of_is_stylo_malloc_size_of!(style::values::specified::font::FontSynthesis);
malloc_size_of_is_stylo_malloc_size_of!(style::values::specified::font::FontSynthesisStyle);
malloc_size_of_is_stylo_malloc_size_of!(style::values::specified::font::XLang);
malloc_size_of_is_stylo_malloc_size_of!(style::values::specified::TextDecorationLine);
malloc_size_of_is_stylo_malloc_size_of!(stylo_dom::ElementState);
malloc_size_of_is_stylo_malloc_size_of!(style::computed_values::font_optical_sizing::T);
malloc_size_of_is_stylo_malloc_size_of!(style::computed_values::font_kerning::T);
malloc_size_of_is_stylo_malloc_size_of!(style::stylesheets::font_feature_values_rule::SingleValue);
malloc_size_of_is_stylo_malloc_size_of!(style::stylesheets::font_feature_values_rule::PairValues);
malloc_size_of_is_stylo_malloc_size_of!(style::stylesheets::font_feature_values_rule::VectorValues);
malloc_size_of_is_stylo_malloc_size_of!(
    style::stylesheets::font_feature_values_rule::FontFeatureValuesRule
);

impl<T> MallocSizeOf for GenericLengthPercentageOrAuto<T>
where
    T: stylo_malloc_size_of::MallocSizeOf,
{
    fn size_of(&self, ops: &mut MallocSizeOfOps) -> usize {
        <GenericLengthPercentageOrAuto<T> as stylo_malloc_size_of::MallocSizeOf>::size_of(self, ops)
    }
}

impl MallocSizeOf for resvg::usvg::fontdb::Source {
    fn size_of(&self, ops: &mut MallocSizeOfOps) -> usize {
        match self {
            Source::Binary(_) => 0,
            Source::File(path) => path.size_of(ops),
            Source::SharedFile(path, _) => path.size_of(ops),
        }
    }
}

impl MallocSizeOf for resvg::usvg::fontdb::FaceInfo {
    fn size_of(&self, ops: &mut MallocSizeOfOps) -> usize {
        self.id.size_of(ops) +
            self.source.size_of(ops) +
            self.families.size_of(ops) +
            self.post_script_name.size_of(ops) +
            self.style.size_of(ops) +
            self.weight.size_of(ops) +
            self.stretch.size_of(ops)
    }
}

impl MallocSizeOf for resvg::usvg::fontdb::Database {
    fn size_of(&self, ops: &mut MallocSizeOfOps) -> usize {
        self.faces().map(|face| face.size_of(ops)).sum()
    }
}

impl<T> MallocSizeOf for once_cell::race::OnceBox<T>
where
    T: MallocSizeOf,
{
    fn size_of(&self, ops: &mut MallocSizeOfOps) -> usize {
        if let Some(value) = self.get() {
            (unsafe { ops.malloc_size_of::<T>(value) }) + value.size_of(ops)
        } else {
            0
        }
    }
}
