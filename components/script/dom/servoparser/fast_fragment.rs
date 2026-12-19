/* This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/. */

//! Two-phase ASCII fast-path HTML fragment parser.
//!
//! Bypasses temporary `Document` creation, `StrTendril` conversion, and the full
//! `html5ever` tokenizer/tree-builder for well-formed HTML fragments composed of
//! standard `in body`-safe tags, attributes, text, common HTML entities, and comments.
//!
//! Phase 1 scans raw bytes under `NoGC` into a compact stack-allocated IR (`FastOp` +
//! `FastAttr`) without allocating any DOM nodes or JS wrappers. On any unsupported
//! tag, malformed syntax, implicit auto-closing, duplicate attribute, or unknown
//! character reference, Phase 1 immediately returns `None` and the caller falls back
//! to `ServoParser::parse_html_fragment`.
//!
//! Phase 2 materializes DOM nodes directly in the fragment's node document using direct
//! element constructors and detached child linking (`Node::append_child_detached`).
//!
//! Relevant specification: <https://html.spec.whatwg.org/multipage/#parsing-main-inbody>

use std::borrow::Cow;

use html5ever::{LocalName, local_name, ns};
use js::context::JSContext;
use script_bindings::domstring::EncodedBytes;
use smallvec::SmallVec;
use style::attr::AttrValue;
use stylo_atoms::Atom;

use crate::dom::bindings::inheritance::Castable;
use crate::dom::bindings::root::DomRoot;
use crate::dom::bindings::str::DOMString;
use crate::dom::comment::Comment;
use crate::dom::document::Document;
use crate::dom::element::Element;
use crate::dom::html::form_controls::htmlinputelement::HTMLInputElement;
use crate::dom::html::htmlanchorelement::HTMLAnchorElement;
use crate::dom::html::htmlbrelement::HTMLBRElement;
use crate::dom::html::htmlbuttonelement::HTMLButtonElement;
use crate::dom::html::htmldataelement::HTMLDataElement;
use crate::dom::html::htmldivelement::HTMLDivElement;
use crate::dom::html::htmldlistelement::HTMLDListElement;
use crate::dom::html::htmlelement::HTMLElement;
use crate::dom::html::htmlformelement::HTMLFormElement;
use crate::dom::html::htmlheadingelement::{HTMLHeadingElement, HeadingLevel};
use crate::dom::html::htmlhrelement::HTMLHRElement;
use crate::dom::html::htmllabelelement::HTMLLabelElement;
use crate::dom::html::htmllegendelement::HTMLLegendElement;
use crate::dom::html::htmllielement::HTMLLIElement;
use crate::dom::html::htmlmenuelement::HTMLMenuElement;
use crate::dom::html::htmlmodelement::HTMLModElement;
use crate::dom::html::htmlolistelement::HTMLOListElement;
use crate::dom::html::htmloutputelement::HTMLOutputElement;
use crate::dom::html::htmlparagraphelement::HTMLParagraphElement;
use crate::dom::html::htmlquoteelement::HTMLQuoteElement;
use crate::dom::html::htmlspanelement::HTMLSpanElement;
use crate::dom::html::htmltimeelement::HTMLTimeElement;
use crate::dom::html::htmlulistelement::HTMLUListElement;
use crate::dom::iterators::ShadowIncluding;
use crate::dom::node::{Node, NodeTraits};
use crate::dom::text::Text;

const MAX_NESTING_DEPTH: usize = 256;
const MAX_ATTRS_PER_ELEMENT: usize = 16;

/// Whitelist of standard HTML elements safe to construct directly in `in body`.
#[derive(Clone, Copy, Eq, PartialEq)]
enum FastTag {
    // Void elements
    Br,
    Hr,
    Input,
    Wbr,
    // Block elements that implicitly close an open `<p>`
    Address,
    Article,
    Aside,
    Blockquote,
    Center,
    Dd,
    Div,
    Dl,
    Dt,
    Figcaption,
    Figure,
    Footer,
    Form,
    H1,
    H2,
    H3,
    H4,
    H5,
    H6,
    Header,
    Hgroup,
    Li,
    Main,
    Menu,
    Nav,
    Ol,
    P,
    Section,
    Summary,
    Ul,
    // Inline / non-`<p>`-closing elements
    A,
    Abbr,
    B,
    Bdi,
    Bdo,
    Button,
    Cite,
    Code,
    Data,
    Del,
    Dfn,
    Em,
    I,
    Ins,
    Kbd,
    Label,
    Legend,
    Mark,
    Output,
    Q,
    S,
    Samp,
    Small,
    Span,
    Strong,
    Sub,
    Sup,
    Time,
    U,
    Var,
}

impl FastTag {
    #[inline]
    fn from_ascii(bytes: &[u8]) -> Option<Self> {
        let len = bytes.len();
        if len == 0 || len > 10 {
            return None;
        }
        let mut buf = [0u8; 10];
        for (dst, &src) in buf[..len].iter_mut().zip(bytes) {
            *dst = src.to_ascii_lowercase();
        }
        match &buf[..len] {
            b"a" => Some(Self::A),
            b"b" => Some(Self::B),
            b"i" => Some(Self::I),
            b"p" => Some(Self::P),
            b"q" => Some(Self::Q),
            b"s" => Some(Self::S),
            b"u" => Some(Self::U),
            b"br" => Some(Self::Br),
            b"dd" => Some(Self::Dd),
            b"dl" => Some(Self::Dl),
            b"dt" => Some(Self::Dt),
            b"em" => Some(Self::Em),
            b"h1" => Some(Self::H1),
            b"h2" => Some(Self::H2),
            b"h3" => Some(Self::H3),
            b"h4" => Some(Self::H4),
            b"h5" => Some(Self::H5),
            b"h6" => Some(Self::H6),
            b"hr" => Some(Self::Hr),
            b"li" => Some(Self::Li),
            b"ol" => Some(Self::Ol),
            b"ul" => Some(Self::Ul),
            b"bdi" => Some(Self::Bdi),
            b"bdo" => Some(Self::Bdo),
            b"del" => Some(Self::Del),
            b"dfn" => Some(Self::Dfn),
            b"div" => Some(Self::Div),
            b"ins" => Some(Self::Ins),
            b"kbd" => Some(Self::Kbd),
            b"nav" => Some(Self::Nav),
            b"sub" => Some(Self::Sub),
            b"sup" => Some(Self::Sup),
            b"var" => Some(Self::Var),
            b"wbr" => Some(Self::Wbr),
            b"abbr" => Some(Self::Abbr),
            b"cite" => Some(Self::Cite),
            b"code" => Some(Self::Code),
            b"data" => Some(Self::Data),
            b"form" => Some(Self::Form),
            b"main" => Some(Self::Main),
            b"mark" => Some(Self::Mark),
            b"menu" => Some(Self::Menu),
            b"samp" => Some(Self::Samp),
            b"span" => Some(Self::Span),
            b"time" => Some(Self::Time),
            b"aside" => Some(Self::Aside),
            b"input" => Some(Self::Input),
            b"label" => Some(Self::Label),
            b"small" => Some(Self::Small),
            b"button" => Some(Self::Button),
            b"center" => Some(Self::Center),
            b"figure" => Some(Self::Figure),
            b"footer" => Some(Self::Footer),
            b"header" => Some(Self::Header),
            b"hgroup" => Some(Self::Hgroup),
            b"legend" => Some(Self::Legend),
            b"output" => Some(Self::Output),
            b"strong" => Some(Self::Strong),
            b"address" => Some(Self::Address),
            b"article" => Some(Self::Article),
            b"section" => Some(Self::Section),
            b"summary" => Some(Self::Summary),
            b"blockquote" => Some(Self::Blockquote),
            b"figcaption" => Some(Self::Figcaption),
            _ => None,
        }
    }

    #[inline]
    fn is_void(&self) -> bool {
        matches!(self, Self::Br | Self::Hr | Self::Input | Self::Wbr)
    }

    #[inline]
    fn closes_p(&self) -> bool {
        matches!(
            self,
            Self::Address |
                Self::Article |
                Self::Aside |
                Self::Blockquote |
                Self::Center |
                Self::Dd |
                Self::Div |
                Self::Dl |
                Self::Dt |
                Self::Figcaption |
                Self::Figure |
                Self::Footer |
                Self::Form |
                Self::H1 |
                Self::H2 |
                Self::H3 |
                Self::H4 |
                Self::H5 |
                Self::H6 |
                Self::Header |
                Self::Hgroup |
                Self::Hr |
                Self::Li |
                Self::Main |
                Self::Menu |
                Self::Nav |
                Self::Ol |
                Self::P |
                Self::Section |
                Self::Summary |
                Self::Ul
        )
    }

    #[inline]
    fn is_heading(&self) -> bool {
        matches!(
            self,
            Self::H1 | Self::H2 | Self::H3 | Self::H4 | Self::H5 | Self::H6
        )
    }

    #[inline]
    fn is_resettable(&self) -> bool {
        matches!(self, Self::Input | Self::Output)
    }

    fn create_element(&self, cx: &mut JSContext, document: &Document) -> DomRoot<Element> {
        macro_rules! make {
            ($ctor:ident, $name:tt $(, $arg:expr)?) => {
                DomRoot::upcast($ctor::new(cx, local_name!($name), None, document, None $(, $arg)?))
            };
        }

        let element: DomRoot<Element> = match self {
            Self::Div => make!(HTMLDivElement, "div"),
            Self::Span => make!(HTMLSpanElement, "span"),
            Self::Li => make!(HTMLLIElement, "li"),
            Self::Ul => make!(HTMLUListElement, "ul"),
            Self::Input => make!(HTMLInputElement, "input"),
            Self::Label => make!(HTMLLabelElement, "label"),
            Self::Button => make!(HTMLButtonElement, "button"),
            Self::A => make!(HTMLAnchorElement, "a"),
            Self::P => make!(HTMLParagraphElement, "p"),
            Self::Section => make!(HTMLElement, "section"),
            Self::Header => make!(HTMLElement, "header"),
            Self::Footer => make!(HTMLElement, "footer"),
            Self::Main => make!(HTMLElement, "main"),
            Self::Nav => make!(HTMLElement, "nav"),
            Self::Article => make!(HTMLElement, "article"),
            Self::Aside => make!(HTMLElement, "aside"),
            Self::Form => make!(HTMLFormElement, "form"),
            Self::H1 => make!(HTMLHeadingElement, "h1", HeadingLevel::Heading1),
            Self::H2 => make!(HTMLHeadingElement, "h2", HeadingLevel::Heading2),
            Self::H3 => make!(HTMLHeadingElement, "h3", HeadingLevel::Heading3),
            Self::H4 => make!(HTMLHeadingElement, "h4", HeadingLevel::Heading4),
            Self::H5 => make!(HTMLHeadingElement, "h5", HeadingLevel::Heading5),
            Self::H6 => make!(HTMLHeadingElement, "h6", HeadingLevel::Heading6),
            Self::Br => make!(HTMLBRElement, "br"),
            Self::Hr => make!(HTMLHRElement, "hr"),
            Self::Wbr => make!(HTMLElement, "wbr"),
            Self::Ol => make!(HTMLOListElement, "ol"),
            Self::Strong => make!(HTMLElement, "strong"),
            Self::Em => make!(HTMLElement, "em"),
            Self::B => make!(HTMLElement, "b"),
            Self::I => make!(HTMLElement, "i"),
            Self::U => make!(HTMLElement, "u"),
            Self::S => make!(HTMLElement, "s"),
            Self::Small => make!(HTMLElement, "small"),
            Self::Code => make!(HTMLElement, "code"),
            Self::Sub => make!(HTMLElement, "sub"),
            Self::Sup => make!(HTMLElement, "sup"),
            Self::Time => make!(HTMLTimeElement, "time"),
            Self::Address => make!(HTMLElement, "address"),
            Self::Blockquote => make!(HTMLQuoteElement, "blockquote"),
            Self::Center => make!(HTMLElement, "center"),
            Self::Dd => make!(HTMLElement, "dd"),
            Self::Dl => make!(HTMLDListElement, "dl"),
            Self::Dt => make!(HTMLElement, "dt"),
            Self::Figcaption => make!(HTMLElement, "figcaption"),
            Self::Figure => make!(HTMLElement, "figure"),
            Self::Hgroup => make!(HTMLElement, "hgroup"),
            Self::Menu => make!(HTMLMenuElement, "menu"),
            Self::Summary => make!(HTMLElement, "summary"),
            Self::Abbr => make!(HTMLElement, "abbr"),
            Self::Bdi => make!(HTMLElement, "bdi"),
            Self::Bdo => make!(HTMLElement, "bdo"),
            Self::Cite => make!(HTMLElement, "cite"),
            Self::Data => make!(HTMLDataElement, "data"),
            Self::Del => make!(HTMLModElement, "del"),
            Self::Dfn => make!(HTMLElement, "dfn"),
            Self::Ins => make!(HTMLModElement, "ins"),
            Self::Kbd => make!(HTMLElement, "kbd"),
            Self::Legend => make!(HTMLLegendElement, "legend"),
            Self::Mark => make!(HTMLElement, "mark"),
            Self::Output => make!(HTMLOutputElement, "output"),
            Self::Q => make!(HTMLQuoteElement, "q"),
            Self::Samp => make!(HTMLElement, "samp"),
            Self::Var => make!(HTMLElement, "var"),
        };
        element.set_initial_custom_element_state_to_uncustomized();
        element
    }
}

#[derive(Clone, Eq, PartialEq)]
struct FastAttr {
    name_start: u32,
    name_end: u32,
    name_has_upper: bool,
    val_start: u32,
    val_end: u32,
    val_has_entities: bool,
}

#[derive(Clone, Eq, PartialEq)]
enum FastOp {
    StartElement {
        tag: FastTag,
        attr_start: u32,
        attr_len: u16,
    },
    EndElement,
    Text {
        start: u32,
        end: u32,
        has_entities: bool,
    },
    Comment {
        start: u32,
        end: u32,
    },
}

struct FastFragmentIR {
    ops: SmallVec<[FastOp; 32]>,
    attrs: SmallVec<[FastAttr; 16]>,
}

#[inline]
fn is_fast_whitespace(b: u8) -> bool {
    matches!(b, b' ' | b'\t' | b'\n' | b'\x0C')
}

#[inline]
fn skip_whitespace(bytes: &[u8], pos: &mut usize) {
    while *pos < bytes.len() && is_fast_whitespace(bytes[*pos]) {
        *pos += 1;
    }
}

#[inline]
fn decode_entity_char(entity: &[u8]) -> Option<char> {
    match entity {
        b"amp" => Some('&'),
        b"lt" => Some('<'),
        b"gt" => Some('>'),
        b"quot" => Some('"'),
        b"apos" => Some('\''),
        b"nbsp" => Some('\u{00A0}'),
        b"times" => Some('\u{00D7}'),
        b"copy" => Some('\u{00A9}'),
        b"ndash" => Some('\u{2013}'),
        b"mdash" => Some('\u{2014}'),
        _ => {
            if entity.first() == Some(&b'#') && entity.len() >= 2 {
                let codepoint = if matches!(entity[1], b'x' | b'X') {
                    let hex = &entity[2..];
                    if hex.is_empty() || hex.len() > 6 || !hex.iter().all(u8::is_ascii_hexdigit) {
                        return None;
                    }
                    u32::from_str_radix(std::str::from_utf8(hex).ok()?, 16).ok()?
                } else {
                    let dec = &entity[1..];
                    if dec.is_empty() || dec.len() > 7 || !dec.iter().all(u8::is_ascii_digit) {
                        return None;
                    }
                    std::str::from_utf8(dec).ok()?.parse::<u32>().ok()?
                };
                // Printable ASCII only — avoids \0, C0 controls, Windows-1252 0x80..=0x9F
                // remappings, and surrogates.
                if (0x20..=0x7E).contains(&codepoint) {
                    char::from_u32(codepoint)
                } else {
                    None
                }
            } else {
                None
            }
        },
    }
}

/// Validates a semicolon-terminated character reference starting at `bytes[start] == b'&'`
/// and returns the byte index immediately following `;`.
#[inline]
fn scan_entity(bytes: &[u8], start: usize) -> Option<usize> {
    debug_assert_eq!(bytes[start], b'&');
    let rest = &bytes[start + 1..];
    let max_len = rest.len().min(9);
    let semi = rest[..max_len].iter().position(|&b| b == b';')?;
    let entity = &rest[..semi];
    if decode_entity_char(entity).is_some() {
        Some(start + 1 + semi + 1)
    } else {
        None
    }
}

/// Decodes a string slice whose `&` entities have already been validated by [`scan_entity`].
fn decode_entities(src: &str) -> String {
    let bytes = src.as_bytes();
    let mut out = String::with_capacity(src.len());
    let mut pos = 0;
    while pos < bytes.len() {
        if let Some(rel_amp) = bytes[pos..].iter().position(|&b| b == b'&') {
            out.push_str(&src[pos..pos + rel_amp]);
            let amp = pos + rel_amp;
            let semi = bytes[amp + 1..]
                .iter()
                .position(|&b| b == b';')
                .expect("validated entity must have semicolon");
            let ch = decode_entity_char(&bytes[amp + 1..amp + 1 + semi])
                .expect("validated entity must decode");
            out.push(ch);
            pos = amp + 1 + semi + 1;
        } else {
            out.push_str(&src[pos..]);
            break;
        }
    }
    out
}

/// Phase 1: Pure byte scan into compact IR. Performs no DOM or JS allocations.
fn scan_fast_fragment<F>(
    bytes: &[u8],
    is_latin1: bool,
    context_has_form_ancestor: F,
) -> Option<FastFragmentIR>
where
    F: Fn() -> bool,
{
    if bytes.len() > u32::MAX as usize {
        return None;
    }

    let len = bytes.len();
    let mut pos = 0;
    let mut ops: SmallVec<[FastOp; 32]> = SmallVec::new();
    let mut attrs: SmallVec<[FastAttr; 16]> = SmallVec::new();
    let mut open_stack: SmallVec<[FastTag; 16]> = SmallVec::new();

    let mut p_depth: u32 = 0;
    let mut a_depth: u32 = 0;
    let mut button_depth: u32 = 0;
    let mut form_depth: u32 = 0;
    let mut checked_form_ancestor: Option<bool> = None;

    while pos < len {
        if bytes[pos] != b'<' {
            let start = pos;
            let mut has_entities = false;
            while pos < len {
                let b = bytes[pos];
                if b == b'<' {
                    break;
                }
                if b == b'\0' || b == b'\r' || (is_latin1 && b >= 0x80) {
                    return None;
                }
                if b == b'&' {
                    pos = scan_entity(bytes, pos)?;
                    has_entities = true;
                    continue;
                }
                pos += 1;
            }
            ops.push(FastOp::Text {
                start: start as u32,
                end: pos as u32,
                has_entities,
            });
            continue;
        }

        // bytes[pos] == b'<'
        pos += 1;
        if pos >= len {
            return None;
        }

        match bytes[pos] {
            b'/' => {
                // Closing tag: `</tag>`
                pos += 1;
                let name_start = pos;
                while pos < len && bytes[pos].is_ascii_alphanumeric() {
                    pos += 1;
                }
                let tag = FastTag::from_ascii(&bytes[name_start..pos])?;
                let expected = open_stack.pop()?;
                if expected != tag {
                    return None;
                }
                match tag {
                    FastTag::P => p_depth -= 1,
                    FastTag::A => a_depth -= 1,
                    FastTag::Button => button_depth -= 1,
                    FastTag::Form => form_depth -= 1,
                    _ => {},
                }
                skip_whitespace(bytes, &mut pos);
                if pos >= len || bytes[pos] != b'>' {
                    return None;
                }
                pos += 1;
                ops.push(FastOp::EndElement);
            },
            b'!' => {
                // Comment: `<!-- ... -->`
                if pos + 3 > len || bytes[pos + 1] != b'-' || bytes[pos + 2] != b'-' {
                    return None;
                }
                pos += 3;
                // Reject abrupt-closing bogus comments `<!-->` and `<!--->`
                if bytes.get(pos) == Some(&b'>') || bytes.get(pos..pos + 2) == Some(b"->") {
                    return None;
                }
                let comment_start = pos;
                let mut comment_end = None;
                while pos < len {
                    let b = bytes[pos];
                    if b == b'\0' || b == b'\r' || (is_latin1 && b >= 0x80) {
                        return None;
                    }
                    if b == b'-' && pos + 2 < len && bytes[pos + 1] == b'-' {
                        if bytes[pos + 2] == b'>' {
                            comment_end = Some(pos);
                            pos += 3;
                            break;
                        }
                        if bytes[pos + 2] == b'!' {
                            // Comment-end-bang (`--!>`)
                            return None;
                        }
                    }
                    pos += 1;
                }
                let comment_end = comment_end?;
                ops.push(FastOp::Comment {
                    start: comment_start as u32,
                    end: comment_end as u32,
                });
            },
            b'a'..=b'z' | b'A'..=b'Z' => {
                // Start tag: `<tag ...>`
                let name_start = pos;
                while pos < len && bytes[pos].is_ascii_alphanumeric() {
                    pos += 1;
                }
                if pos >= len {
                    return None;
                }
                if !matches!(bytes[pos], b'>' | b'/') && !is_fast_whitespace(bytes[pos]) {
                    return None;
                }
                let tag = FastTag::from_ascii(&bytes[name_start..pos])?;

                // Enforce HTML5 `in body` implicit auto-closing & scope rules.
                if tag.closes_p() && p_depth > 0 {
                    return None;
                }
                if tag.is_heading() && open_stack.last().is_some_and(|t| t.is_heading()) {
                    return None;
                }
                match tag {
                    FastTag::A if a_depth > 0 => return None,
                    FastTag::Button if button_depth > 0 => return None,
                    FastTag::Form => {
                        if form_depth > 0 {
                            return None;
                        }
                        let has_anc =
                            *checked_form_ancestor.get_or_insert_with(&context_has_form_ancestor);
                        if has_anc {
                            return None;
                        }
                    },
                    FastTag::Li => {
                        for &open in open_stack.iter().rev() {
                            if open == FastTag::Ul || open == FastTag::Ol {
                                break;
                            }
                            if open == FastTag::Li {
                                return None;
                            }
                        }
                    },
                    FastTag::Dd | FastTag::Dt
                        if open_stack
                            .iter()
                            .any(|&t| matches!(t, FastTag::Dd | FastTag::Dt)) =>
                    {
                        return None;
                    },
                    _ => {},
                }

                // Parse attributes
                let attr_start = attrs.len();
                loop {
                    skip_whitespace(bytes, &mut pos);
                    if pos >= len {
                        return None;
                    }
                    if bytes[pos] == b'>' {
                        pos += 1;
                        break;
                    }
                    if bytes[pos] == b'/' {
                        // Trailing `/` is only self-closing for void HTML elements.
                        if !tag.is_void() || pos + 1 >= len || bytes[pos + 1] != b'>' {
                            return None;
                        }
                        pos += 2;
                        break;
                    }

                    let attr_name_start = pos;
                    let mut name_has_upper = false;
                    while pos < len {
                        let b = bytes[pos];
                        if b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-' || b == b'_' {
                            pos += 1;
                        } else if b.is_ascii_uppercase() {
                            name_has_upper = true;
                            pos += 1;
                        } else {
                            break;
                        }
                    }
                    let attr_name_end = pos;
                    if attr_name_start == attr_name_end {
                        return None;
                    }

                    let attr_name_bytes = &bytes[attr_name_start..attr_name_end];
                    // Reject `is` attribute (customized built-in elements)
                    if attr_name_bytes.len() == 2 && attr_name_bytes.eq_ignore_ascii_case(b"is") {
                        return None;
                    }
                    // Reject duplicate attributes or excessive attribute counts
                    if attrs.len() - attr_start >= MAX_ATTRS_PER_ELEMENT {
                        return None;
                    }
                    for prev in &attrs[attr_start..] {
                        if bytes[prev.name_start as usize..prev.name_end as usize]
                            .eq_ignore_ascii_case(attr_name_bytes)
                        {
                            return None;
                        }
                    }

                    skip_whitespace(bytes, &mut pos);
                    let (val_start, val_end, val_has_entities) = if pos < len && bytes[pos] == b'='
                    {
                        pos += 1;
                        skip_whitespace(bytes, &mut pos);
                        if pos >= len {
                            return None;
                        }
                        match bytes[pos] {
                            quote @ (b'"' | b'\'') => {
                                pos += 1;
                                let vs = pos;
                                let mut has_ent = false;
                                while pos < len {
                                    let b = bytes[pos];
                                    if b == quote {
                                        break;
                                    }
                                    if b == b'\0' || b == b'\r' || (is_latin1 && b >= 0x80) {
                                        return None;
                                    }
                                    if b == b'&' {
                                        pos = scan_entity(bytes, pos)?;
                                        has_ent = true;
                                        continue;
                                    }
                                    pos += 1;
                                }
                                if pos >= len {
                                    return None;
                                }
                                let ve = pos;
                                pos += 1;
                                if pos < len &&
                                    !matches!(bytes[pos], b'>' | b'/') &&
                                    !is_fast_whitespace(bytes[pos])
                                {
                                    return None;
                                }
                                (vs, ve, has_ent)
                            },
                            _ => {
                                let vs = pos;
                                let mut has_ent = false;
                                while pos < len {
                                    let b = bytes[pos];
                                    if b == b'>' || is_fast_whitespace(b) {
                                        break;
                                    }
                                    if matches!(
                                        b,
                                        b'"' | b'\'' | b'=' | b'<' | b'`' | b'/' | b'\0' | b'\r'
                                    ) || (is_latin1 && b >= 0x80)
                                    {
                                        return None;
                                    }
                                    if b == b'&' {
                                        pos = scan_entity(bytes, pos)?;
                                        has_ent = true;
                                        continue;
                                    }
                                    pos += 1;
                                }
                                if pos == vs {
                                    return None;
                                }
                                (vs, pos, has_ent)
                            },
                        }
                    } else {
                        (0, 0, false)
                    };

                    attrs.push(FastAttr {
                        name_start: attr_name_start as u32,
                        name_end: attr_name_end as u32,
                        name_has_upper,
                        val_start: val_start as u32,
                        val_end: val_end as u32,
                        val_has_entities,
                    });
                }

                let attr_len = (attrs.len() - attr_start) as u16;
                ops.push(FastOp::StartElement {
                    tag,
                    attr_start: attr_start as u32,
                    attr_len,
                });

                if !tag.is_void() {
                    if open_stack.len() >= MAX_NESTING_DEPTH {
                        return None;
                    }
                    open_stack.push(tag);
                    match tag {
                        FastTag::P => p_depth += 1,
                        FastTag::A => a_depth += 1,
                        FastTag::Button => button_depth += 1,
                        FastTag::Form => form_depth += 1,
                        _ => {},
                    }
                }
            },
            _ => return None,
        }
    }

    if !open_stack.is_empty() {
        return None;
    }

    Some(FastFragmentIR { ops, attrs })
}

#[inline]
fn resolve_attr_local_name(raw: &str, has_upper: bool) -> LocalName {
    let lower_owned;
    let s = if has_upper {
        lower_owned = raw.to_ascii_lowercase();
        lower_owned.as_str()
    } else {
        raw
    };

    match s {
        "class" => local_name!("class"),
        "id" => local_name!("id"),
        "style" => local_name!("style"),
        "type" => local_name!("type"),
        "value" => local_name!("value"),
        "href" => local_name!("href"),
        "for" => local_name!("for"),
        "name" => local_name!("name"),
        "placeholder" => local_name!("placeholder"),
        "checked" => local_name!("checked"),
        "disabled" => local_name!("disabled"),
        "title" => local_name!("title"),
        "role" => local_name!("role"),
        "tabindex" => local_name!("tabindex"),
        "target" => local_name!("target"),
        "rel" => local_name!("rel"),
        "alt" => local_name!("alt"),
        "hidden" => local_name!("hidden"),
        "dir" => local_name!("dir"),
        "lang" => local_name!("lang"),
        "action" => local_name!("action"),
        "method" => local_name!("method"),
        "autocomplete" => local_name!("autocomplete"),
        "autofocus" => local_name!("autofocus"),
        "readonly" => local_name!("readonly"),
        "required" => local_name!("required"),
        "maxlength" => local_name!("maxlength"),
        "minlength" => local_name!("minlength"),
        "min" => local_name!("min"),
        "max" => local_name!("max"),
        "step" => local_name!("step"),
        "pattern" => local_name!("pattern"),
        "size" => local_name!("size"),
        "width" => local_name!("width"),
        "height" => local_name!("height"),
        "draggable" => local_name!("draggable"),
        "contenteditable" => local_name!("contenteditable"),
        "slot" => local_name!("slot"),
        _ => LocalName::from(s),
    }
}

/// Returns true if the context element uses standard `in body` (or `in template`,
/// which transitions cleanly to `in body` for all `FastTag`s) fragment parsing rules.
fn is_fast_path_context_element(context: &Element) -> bool {
    if !context.owner_document().is_html_document() || *context.namespace() != ns!(html) {
        return false;
    }

    !matches!(
        *context.local_name(),
        local_name!("title") |
            local_name!("textarea") |
            local_name!("style") |
            local_name!("xmp") |
            local_name!("iframe") |
            local_name!("noembed") |
            local_name!("noframes") |
            local_name!("script") |
            local_name!("noscript") |
            local_name!("plaintext") |
            local_name!("html") |
            local_name!("head") |
            local_name!("frameset") |
            local_name!("select") |
            local_name!("optgroup") |
            local_name!("option") |
            local_name!("table") |
            local_name!("tbody") |
            local_name!("tfoot") |
            local_name!("thead") |
            local_name!("tr") |
            local_name!("caption") |
            local_name!("colgroup") |
            local_name!("col")
    )
}

/// Returns the text at `src[start..end]` as a [`DOMString`], decoding
/// its character references if it has any.
#[inline]
fn char_data(src: &str, start: u32, end: u32, has_entities: bool) -> DOMString {
    let data = &src[start as usize..end as usize];
    if has_entities {
        DOMString::from(decode_entities(data))
    } else {
        DOMString::from(data)
    }
}

/// Returns the attribute value at `src[start..end]` without allocating a `String`
/// unless character references need decoding.
#[inline]
fn attr_str(src: &str, start: u32, end: u32, has_entities: bool) -> Cow<'_, str> {
    if start == end {
        return Cow::Borrowed("");
    }
    let data = &src[start as usize..end as usize];
    if has_entities {
        Cow::Owned(decode_entities(data))
    } else {
        Cow::Borrowed(data)
    }
}

/// Parses an attribute value directly into an [`AttrValue`] for [`FastTag`] elements,
/// avoiding intermediate `DOMString` and `String` allocations for atomic and empty attributes
/// as well as `vtable_for` dispatch for common HTML attributes.
fn parse_fast_attr_value(
    element: &Element,
    tag: FastTag,
    local_name: &LocalName,
    val: Cow<'_, str>,
) -> AttrValue {
    match tag {
        FastTag::Input => match *local_name {
            local_name!("type") => return AttrValue::Atom(Atom::from(val.as_ref())),
            local_name!("accept") |
            local_name!("size") |
            local_name!("maxlength") |
            local_name!("minlength") |
            local_name!("width") |
            local_name!("height") |
            local_name!("hspace") |
            local_name!("vspace") => {
                return element.parse_attribute(
                    &ns!(),
                    local_name,
                    DOMString::from(val.into_owned()),
                );
            },
            _ => {},
        },
        FastTag::Label if *local_name == local_name!("for") => {
            return AttrValue::Atom(Atom::from(val.as_ref()));
        },
        FastTag::A | FastTag::Form if *local_name == local_name!("rel") => {
            return AttrValue::from_serialized_tokenlist(val.into_owned());
        },
        FastTag::Li if *local_name == local_name!("value") => {
            return AttrValue::from_i32(val.into_owned(), 0);
        },
        FastTag::Hr
            if matches!(
                *local_name,
                local_name!("align") | local_name!("color") | local_name!("width")
            ) =>
        {
            return element.parse_attribute(&ns!(), local_name, DOMString::from(val.into_owned()));
        },
        _ => {},
    }

    match *local_name {
        local_name!("id") | local_name!("name") => AttrValue::Atom(Atom::from(val.as_ref())),
        local_name!("class") |
        local_name!("part") |
        local_name!("role") |
        local_name!("itemprop") |
        local_name!("itemtype") => AttrValue::from_serialized_tokenlist(val.into_owned()),
        local_name!("exportparts") => AttrValue::from_shadow_parts(val.into_owned()),
        local_name!("tabindex") => AttrValue::from_i32(val.into_owned(), -1),
        _ => AttrValue::String(val.into_owned()),
    }
}

/// Attempts to parse an HTML fragment directly into detached DOM nodes belonging to
/// `document`. Returns `None` if the markup or context requires the full `html5ever` parser.
#[expect(unsafe_code)]
pub(crate) fn parse_html_fragment_fast(
    cx: &mut JSContext,
    context: &Element,
    markup: &DOMString,
    document: &Document,
) -> Option<Vec<DomRoot<Node>>> {
    if !is_fast_path_context_element(context) {
        return None;
    }

    // Phase 1: Scan under `NoGC` with zero DOM allocations.
    // If the input is a Latin1 JSString whose bytes are validated ASCII, copy it to
    // a Rust String before releasing `NoGC` so Phase 2 can safely trigger GC.
    let (ir, latin1_copy) = {
        let no_gc = cx.no_gc();
        let encoded = markup.encoded_bytes(no_gc);
        let (bytes, is_latin1) = match &encoded {
            EncodedBytes::Latin1((_, b)) => (&**b, true),
            EncodedBytes::Utf8((_, b)) => (&**b, false),
        };

        if bytes.is_empty() {
            return Some(vec![]);
        }

        let context_node = context.upcast::<Node>();
        let ir = scan_fast_fragment(bytes, is_latin1, || {
            context_node
                .inclusive_ancestors_unrooted(no_gc, ShadowIncluding::No)
                .any(|node| node.is::<HTMLFormElement>())
        })?;

        let copy = if is_latin1 {
            debug_assert!(bytes.is_ascii());
            // SAFETY: In Latin1 mode, `scan_fast_fragment` only succeeds if every byte is ASCII
            // (< 0x80): it checks each byte of text, attribute values and comments, and accepts
            // only ASCII in markup, names and character references. ASCII is valid UTF-8.
            Some(unsafe { String::from_utf8_unchecked(bytes.to_vec()) })
        } else {
            None
        };
        (ir, copy)
    };

    // Obtain a GC-safe `&str` view over the input bytes.
    let rust_view;
    let src: &str = match &latin1_copy {
        Some(s) => s.as_str(),
        None => {
            rust_view = markup.str();
            &rust_view
        },
    };

    // Phase 2: Materialize detached subtrees bottom-up so each top-level root node is
    // complete before returning to the caller.
    let mut open_elements: SmallVec<[DomRoot<Node>; 16]> = SmallVec::new();
    let mut root_nodes: Vec<DomRoot<Node>> = Vec::new();
    for op in &ir.ops {
        let node: DomRoot<Node> = match *op {
            FastOp::StartElement {
                tag,
                attr_start,
                attr_len,
            } => {
                let element = tag.create_element(cx, document);
                if attr_len > 0 {
                    let start = attr_start as usize;
                    let end = start + attr_len as usize;
                    element.attrs().reserve_exact(attr_len as usize);
                    for attr in &ir.attrs[start..end] {
                        let name = &src[attr.name_start as usize..attr.name_end as usize];
                        let local_name = resolve_attr_local_name(name, attr.name_has_upper);
                        let val =
                            attr_str(src, attr.val_start, attr.val_end, attr.val_has_entities);
                        let attr_value = parse_fast_attr_value(&element, tag, &local_name, val);
                        element.set_parsed_attribute_from_parser(cx, local_name, attr_value);
                    }
                }

                if tag.is_resettable() {
                    element.reset(cx);
                }

                if !tag.is_void() {
                    open_elements.push(DomRoot::upcast(element));
                    continue;
                }
                DomRoot::upcast(element)
            },
            FastOp::EndElement => open_elements
                .pop()
                .expect("the scan only accepts balanced tags"),
            FastOp::Text {
                start,
                end,
                has_entities,
            } => DomRoot::upcast(Text::new(
                cx,
                char_data(src, start, end, has_entities),
                document,
            )),
            FastOp::Comment { start, end } => DomRoot::upcast(Comment::new(
                cx,
                DOMString::from(&src[start as usize..end as usize]),
                document,
                None,
            )),
        };

        match open_elements.last() {
            Some(parent) => parent.append_child_detached(&node, cx.no_gc()),
            None => root_nodes.push(node),
        }
    }

    Some(root_nodes)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scan(input: &str) -> Option<FastFragmentIR> {
        scan_fast_fragment(input.as_bytes(), false, || false)
    }

    #[test]
    fn test_todomvc_item() {
        let html = r#"<li data-id="42" class="completed"><div class="view"><input class="toggle" type="checkbox" checked><label>Buy milk &amp; eggs</label><button class="destroy"></button></div><input class="edit" value="Buy milk &quot;now&quot;"></li>"#;
        let ir = scan(html).expect("should parse TodoMVC item");
        assert_eq!(ir.ops.len(), 11);
        assert_eq!(ir.attrs.len(), 9);
        assert_eq!(decode_entities("Buy milk &amp; eggs"), "Buy milk & eggs");
        assert_eq!(
            decode_entities("Buy milk &quot;now&quot;"),
            "Buy milk \"now\""
        );
    }

    #[test]
    fn test_comments_and_lit_markers() {
        let html = r#"<!----><div class=foo><!-- hello --><span>hi</span></div><!---->"#;
        let ir = scan(html).expect("should parse comments and unquoted attrs");
        assert!(matches!(ir.ops[0], FastOp::Comment { start: 4, end: 4 }));
        // Abrupt-closing bogus comments must abort to html5ever
        assert!(scan("<!-->").is_none());
        assert!(scan("<!--->").is_none());
        assert!(scan("<!-- foo --!>").is_none());
        assert!(scan("<!-- unclosed").is_none());
    }

    #[test]
    fn test_nesting_rules_and_fallbacks() {
        // Valid nested lists
        assert!(scan("<ul><li><ul><li>nested</li></ul></li></ul>").is_some());
        // Implicitly-closed <li> must fall back
        assert!(scan("<ul><li>one<li>two</li></ul>").is_none());
        // <p> closed by <div> or <hr> must fall back
        assert!(scan("<p><span>ok</span><br><input></p>").is_some());
        assert!(scan("<p><div>bad</div></p>").is_none());
        assert!(scan("<p><hr></p>").is_none());
        // Nested <a>, <button>, <form>, <h1..h6> must fall back
        assert!(scan("<a><a>bad</a></a>").is_none());
        assert!(scan("<button><button>bad</button></button>").is_none());
        assert!(scan("<form><form></form></form>").is_none());
        assert!(scan("<h1><h2>bad</h2></h1>").is_none());
        // <form> inside context with form ancestor must fall back
        assert!(scan_fast_fragment(b"<form></form>", false, || true).is_none());
        // Mismatched or unclosed tags must fall back
        assert!(scan("<div><span></div></span>").is_none());
        assert!(scan("<div><span></div>").is_none());
        assert!(scan("<div>").is_none());
        // Non-void self-closing must fall back
        assert!(scan("<div/>").is_none());
        // Void self-closing is allowed
        assert!(scan("<br/><hr /><input type='text'/>").is_some());
        // Closing tag on void element must fall back
        assert!(scan("</br>").is_none());
        // Custom elements & `is` attribute must fall back
        assert!(scan("<my-elem></my-elem>").is_none());
        assert!(scan(r#"<div is="my-div"></div>"#).is_none());
        // Duplicate attributes must fall back
        assert!(scan(r#"<div class="a" CLASS="b"></div>"#).is_none());
        // Unsupported tags must fall back
        assert!(scan("<table><tr><td>x</td></tr></table>").is_none());
        assert!(scan("<script>alert(1)</script>").is_none());
        assert!(scan("<svg></svg>").is_none());
        assert!(scan("<img src='a.png'>").is_none());
    }

    #[test]
    fn test_entities_and_encoding() {
        assert_eq!(
            decode_entities("&lt;a&gt; &amp; &#39;hi&#x27; &nbsp;&times;"),
            "<a> & 'hi' \u{00A0}\u{00D7}"
        );
        // Unknown or tricky entities must fall back
        assert!(scan("&unknown;").is_none());
        assert!(scan("&amp").is_none());
        assert!(scan("&#0;").is_none());
        assert!(scan("&#128;").is_none());
        // Null and CR must fall back
        assert!(scan("a\0b").is_none());
        assert!(scan("a\r\nb").is_none());
        // UTF-8 non-ASCII allowed in UTF-8 mode, rejected in Latin1 mode
        assert!(scan_fast_fragment("<div>café</div>".as_bytes(), false, || false).is_some());
        assert!(scan_fast_fragment(b"<div>caf\xe9</div>", true, || false).is_none());

        // attr_str borrows without allocating unless entities are present
        assert!(matches!(
            attr_str("checkbox", 0, 8, false),
            Cow::Borrowed("checkbox")
        ));
        assert!(matches!(
            attr_str("checkbox", 0, 0, false),
            Cow::Borrowed("")
        ));
        assert_eq!(
            attr_str("a&amp;b", 0, 7, true),
            Cow::<str>::Owned("a&b".into())
        );
    }
}
