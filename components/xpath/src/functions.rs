/* This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/. */

use markup5ever::{LocalName, Prefix};

use crate::ast::CoreFunction;
use crate::context::EvaluationCtx;
use crate::eval::try_extract_nodeset;
use crate::value::{NodeSet, parse_number_from_string};
use crate::{Attribute, Document, Dom, Element, Error, Node, Value};

struct NodeNameParts {
    prefix: Option<Prefix>,
    local_name: LocalName,
}

fn name_parts<N: Node>(node: &N) -> Option<NodeNameParts> {
    match (node.as_element(), node.as_attribute()) {
        (Some(element), _) => Some(NodeNameParts {
            prefix: element.prefix(),
            local_name: element.local_name(),
        }),
        (_, Some(attribute)) => Some(NodeNameParts {
            prefix: attribute.prefix(),
            local_name: attribute.local_name(),
        }),
        _ => None,
    }
}

/// Returns e.g. "rect" for `<svg:rect>`
fn local_name<N: Node>(node: &N) -> Option<String> {
    name_parts(node).map(|node_name_parts| node_name_parts.local_name.to_string())
}

/// Returns e.g. "svg:rect" for `<svg:rect>`
fn name<N: Node>(node: &N) -> Option<String> {
    let NodeNameParts { prefix, local_name } = name_parts(node)?;

    if let Some(prefix) = prefix {
        Some(format!("{}:{}", prefix, local_name))
    } else {
        Some(local_name.to_string())
    }
}

/// Returns e.g. the SVG namespace URI for `<svg:rect>`
fn namespace_uri<N: Node>(node: &N) -> Option<String> {
    match (node.as_element(), node.as_attribute()) {
        (Some(element), _) => Some(element.namespace().to_string()),
        (_, Some(attribute)) => Some(attribute.namespace().to_string()),
        _ => None,
    }
}

/// If s2 is found inside s1, return everything *before* s2. Return all of s1 otherwise.
fn substring_before(s1: &str, s2: &str) -> String {
    match s1.find(s2) {
        Some(pos) => s1[..pos].to_string(),
        None => String::new(),
    }
}

/// If s2 is found inside s1, return everything *after* s2. Return all of s1 otherwise.
fn substring_after(s1: &str, s2: &str) -> String {
    match s1.find(s2) {
        Some(pos) => s1[pos + s2.len()..].to_string(),
        None => String::new(),
    }
}

/// <https://www.w3.org/TR/xpath-10/#function-substring>
fn substring(source: &str, start: f64, length: Option<f64>) -> String {
    // Manually rounding halves up towards positive infinity similar to XPath
    // Because Rust's .round() rounds away from zero
    // https://www.w3.org/TR/1999/REC-xpath-19991116/#function-round
    let start = (start + 0.5).floor();
    let end = length.map(|length| (start + length + 0.5).floor());

    // The specification doesn't tell us whether the term "length" refers
    // to bytes, codepoints, graphemes etc. We choose code points.
    // Firefox uses bytes and allows slicing at indices that are not char boundaries... Let's not do that.
    source
        .chars()
        .enumerate()
        .filter(|(i, _)| {
            let position = (*i + 1) as f64;
            position >= start && end.is_none_or(|end| position < end)
        })
        .map(|(_, c)| c)
        .collect()
}

/// <https://www.w3.org/TR/1999/REC-xpath-19991116/#function-normalize-space>
pub(crate) fn normalize_space(input: &str) -> String {
    // Trim leading and trailing whitespace
    let input = input.trim_ascii();

    let mut result = String::with_capacity(input.len());
    input
        .split([' ', '\x09', '\x0D', '\x0A'])
        .filter(|segment| !segment.is_empty())
        .for_each(|segment| {
            if !result.is_empty() {
                result.push(' ');
            }

            result.push_str(segment);
        });

    result
}

/// <https://www.w3.org/TR/1999/REC-xpath-19991116/#function-lang>
fn lang_matches(context_lang: Option<&str>, target_lang: &str) -> bool {
    let Some(context_lang) = context_lang else {
        return false;
    };

    let context_lower = context_lang.to_ascii_lowercase();
    let target_lower = target_lang.to_ascii_lowercase();

    if context_lower == target_lower {
        return true;
    }

    // Check if context is target with additional suffix
    if context_lower.starts_with(&target_lower) {
        // Make sure the next character is a hyphen to avoid matching
        // e.g. "england" when target is "en"
        if let Some(next_char) = context_lower.chars().nth(target_lower.len()) {
            return next_char == '-';
        }
    }

    false
}

/// <https://www.w3.org/TR/1999/REC-xpath-19991116/#function-translate>
fn translate(input: &str, from: &str, to: &str) -> String {
    let mut result = String::with_capacity(input.len());

    for character in input.chars() {
        let Some(replacement_index) = from.chars().position(|to_replace| to_replace == character)
        else {
            result.push(character);
            continue;
        };

        if let Some(replace_with) = to.chars().nth(replacement_index) {
            result.push(replace_with);
        }
    }

    result
}

impl CoreFunction {
    pub(crate) fn evaluate<D: Dom>(
        &self,
        cx: &mut D::Context,
        context: &EvaluationCtx<D>,
    ) -> Result<Value<D::Node>, Error> {
        match self {
            CoreFunction::Last => {
                let predicate_ctx = context.predicate_ctx.ok_or_else(|| Error::Internal {
                    msg: "[CoreFunction] last() is only usable as a predicate".to_string(),
                })?;
                Ok(Value::Number(predicate_ctx.size as f64))
            },
            CoreFunction::Position => {
                let predicate_ctx = context.predicate_ctx.ok_or_else(|| Error::Internal {
                    msg: "[CoreFunction] position() is only usable as a predicate".to_string(),
                })?;
                Ok(Value::Number(predicate_ctx.index as f64))
            },
            CoreFunction::Count(expr) => {
                let nodes = expr.evaluate(cx, context).and_then(try_extract_nodeset)?;
                Ok(Value::Number(nodes.len() as f64))
            },
            CoreFunction::String(expr_opt) => match expr_opt {
                Some(expr) => Ok(Value::String(
                    expr.evaluate(cx, context)?.convert_to_string(cx),
                )),
                None => Ok(Value::String(context.context_node.text_content())),
            },
            CoreFunction::Concat(exprs) => {
                let strings: Result<Vec<_>, _> = exprs
                    .iter()
                    .map(|e| Ok(e.evaluate(cx, context)?.convert_to_string(cx)))
                    .collect();
                Ok(Value::String(strings?.join("")))
            },
            CoreFunction::Id(expr) => {
                let argument = expr.evaluate(cx, context)?;
                let document = context.context_node.owner_document();
                let mut result = NodeSet::default();

                // https://www.w3.org/TR/1999/REC-xpath-19991116/#function-id
                // > When the argument to id is of type node-set, then the result is the union of the result
                // > of applying id to the string-value of each of the nodes in the argument node-set.
                let mut extend_result_with_matching_nodes = |cx: &mut D::Context, input: &str| {
                    for id in normalize_space(input).split(' ') {
                        // https://www.w3.org/TR/1999/REC-xpath-19991116/#unique-id
                        // > If an XML processor reports two elements in a document as having the
                        // > same unique ID (which is possible only if the document is invalid) then
                        // > the second element in document order must be treated as not having a
                        // > unique ID.
                        if let Some(element) = document.get_element_by_id(cx, id) {
                            result.push(element.as_node());
                        }
                    }
                };

                if let Value::NodeSet(node_set) = argument {
                    for node in node_set.iter() {
                        extend_result_with_matching_nodes(cx, &node.text_content())
                    }
                } else {
                    let conversion_to_string = argument.convert_to_string(cx);
                    extend_result_with_matching_nodes(cx, &conversion_to_string)
                }

                result.sort(cx);
                Ok(Value::NodeSet(result))
            },
            CoreFunction::LocalName(expr_opt) => {
                let node = match expr_opt {
                    Some(expr) => expr
                        .evaluate(cx, context)
                        .and_then(try_extract_nodeset)?
                        .first(cx),
                    None => Some(context.context_node.clone()),
                };
                let name = node.and_then(|n| local_name(&n)).unwrap_or_default();
                Ok(Value::String(name))
            },
            CoreFunction::NamespaceUri(expr_opt) => {
                let node = match expr_opt {
                    Some(expr) => expr
                        .evaluate(cx, context)
                        .and_then(try_extract_nodeset)?
                        .first(cx),
                    None => Some(context.context_node.clone()),
                };
                let ns = node.and_then(|n| namespace_uri(&n)).unwrap_or_default();
                Ok(Value::String(ns))
            },
            CoreFunction::Name(expr_opt) => {
                let node = match expr_opt {
                    Some(expr) => expr
                        .evaluate(cx, context)
                        .and_then(try_extract_nodeset)?
                        .first(cx),
                    None => Some(context.context_node.clone()),
                };
                let name = node.and_then(|n| name(&n)).unwrap_or_default();
                Ok(Value::String(name))
            },
            CoreFunction::StartsWith(str1, str2) => {
                let s1 = str1.evaluate(cx, context)?.convert_to_string(cx);
                let s2 = str2.evaluate(cx, context)?.convert_to_string(cx);
                Ok(Value::Boolean(s1.starts_with(&s2)))
            },
            CoreFunction::Contains(str1, str2) => {
                let s1 = str1.evaluate(cx, context)?.convert_to_string(cx);
                let s2 = str2.evaluate(cx, context)?.convert_to_string(cx);
                Ok(Value::Boolean(s1.contains(&s2)))
            },
            CoreFunction::SubstringBefore(str1, str2) => {
                let s1 = str1.evaluate(cx, context)?.convert_to_string(cx);
                let s2 = str2.evaluate(cx, context)?.convert_to_string(cx);
                Ok(Value::String(substring_before(&s1, &s2)))
            },
            CoreFunction::SubstringAfter(str1, str2) => {
                let s1 = str1.evaluate(cx, context)?.convert_to_string(cx);
                let s2 = str2.evaluate(cx, context)?.convert_to_string(cx);
                Ok(Value::String(substring_after(&s1, &s2)))
            },
            CoreFunction::Substring(source_expression, start, length) => {
                let source = source_expression
                    .evaluate(cx, context)?
                    .convert_to_string(cx);
                let start = start.evaluate(cx, context)?.convert_to_number(cx);
                let result = if let Some(length_expression) = length {
                    let length = length_expression
                        .evaluate(cx, context)?
                        .convert_to_number(cx);
                    substring(&source, start, Some(length))
                } else {
                    substring(&source, start, None)
                };
                Ok(Value::String(result))
            },
            CoreFunction::StringLength(expr_opt) => {
                let string = match expr_opt {
                    Some(expr) => expr.evaluate(cx, context)?.convert_to_string(cx),
                    None => context.context_node.text_content(),
                };
                Ok(Value::Number(string.chars().count() as f64))
            },
            CoreFunction::NormalizeSpace(expr_opt) => {
                let string = match expr_opt {
                    Some(expr) => expr.evaluate(cx, context)?.convert_to_string(cx),
                    None => context.context_node.text_content(),
                };

                Ok(Value::String(normalize_space(&string)))
            },
            CoreFunction::Translate(str1, str2, str3) => {
                let string = str1.evaluate(cx, context)?.convert_to_string(cx);
                let from = str2.evaluate(cx, context)?.convert_to_string(cx);
                let to = str3.evaluate(cx, context)?.convert_to_string(cx);
                Ok(Value::String(translate(&string, &from, &to)))
            },
            CoreFunction::Number(expr_opt) => {
                let val = match expr_opt {
                    Some(expr) => expr.evaluate(cx, context)?,
                    None => Value::String(context.context_node.text_content()),
                };
                Ok(Value::Number(val.convert_to_number(cx)))
            },
            CoreFunction::Sum(expr) => {
                let nodes = expr.evaluate(cx, context).and_then(try_extract_nodeset)?;
                let sum = nodes
                    .iter()
                    .map(|node| parse_number_from_string(&node.text_content()))
                    .sum();
                Ok(Value::Number(sum))
            },
            CoreFunction::Floor(expr) => {
                let num = expr.evaluate(cx, context)?.convert_to_number(cx);
                Ok(Value::Number(num.floor()))
            },
            CoreFunction::Ceiling(expr) => {
                let num = expr.evaluate(cx, context)?.convert_to_number(cx);
                Ok(Value::Number(num.ceil()))
            },
            CoreFunction::Round(expr) => {
                let num = expr.evaluate(cx, context)?.convert_to_number(cx);
                Ok(Value::Number(num.round()))
            },
            CoreFunction::Boolean(expr) => Ok(Value::Boolean(
                expr.evaluate(cx, context)?.convert_to_boolean(),
            )),
            CoreFunction::Not(expr) => Ok(Value::Boolean(
                !expr.evaluate(cx, context)?.convert_to_boolean(),
            )),
            CoreFunction::True => Ok(Value::Boolean(true)),
            CoreFunction::False => Ok(Value::Boolean(false)),
            CoreFunction::Lang(expr) => {
                let context_lang = context.context_node.language();
                let lang = expr.evaluate(cx, context)?.convert_to_string(cx);
                Ok(Value::Boolean(lang_matches(context_lang.as_deref(), &lang)))
            },
        }
    }
}
#[cfg(test)]
mod tests {
    use super::{lang_matches, substring, substring_after, substring_before};
    use crate::functions::{normalize_space, translate};

    #[test]
    fn test_substring_before() {
        assert_eq!(substring_before("hello world", "world"), "hello ");
        assert_eq!(substring_before("prefix:name", ":"), "prefix");
        assert_eq!(substring_before("no-separator", "xyz"), "");
        assert_eq!(substring_before("", "anything"), "");
        assert_eq!(substring_before("multiple:colons:here", ":"), "multiple");
        assert_eq!(substring_before("start-match-test", "start"), "");
    }

    #[test]
    fn test_substring_after() {
        assert_eq!(substring_after("hello world", "hello "), "world");
        assert_eq!(substring_after("prefix:name", ":"), "name");
        assert_eq!(substring_after("no-separator", "xyz"), "");
        assert_eq!(substring_after("", "anything"), "");
        assert_eq!(substring_after("multiple:colons:here", ":"), "colons:here");
        assert_eq!(substring_after("test-end-match", "match"), "");
    }

    #[test]
    fn test_substring() {
        assert_eq!(substring("hello world", 1.0, Some(5.0)), "hello");
        assert_eq!(substring("hello world", 7.0, Some(5.0)), "world");
        assert_eq!(substring("hello", 2.0, Some(3.0)), "ell");
        assert_eq!(substring("hello", -4.0, Some(2.0)), "");
        assert_eq!(substring("hello", 1.0, None), "hello");
        assert_eq!(substring("hello", 3.0, Some(10.0)), "llo");
        assert_eq!(substring("hello", 6.0, Some(1.0)), "");
        assert_eq!(substring("", 1.0, Some(5.0)), "");
        assert_eq!(substring("hello", 1.0, Some(0.0)), "");
        assert_eq!(substring("hello", 1.0, Some(-5.0)), "");
    }

    #[test]
    fn test_substring_with_out_of_bounds_index() {
        assert_eq!(substring("Servo", 43.0, None), "");
    }

    #[test]
    fn test_substring_with_multi_byte_characters() {
        assert_eq!(substring("🦞🦞🦞", 2.0, None), "🦞🦞");
    }

    #[test]
    fn test_substring_with_infinity() {
        assert_eq!(substring("hello", f64::NEG_INFINITY, Some(1.0)), "");
        assert_eq!(substring("hello", f64::NEG_INFINITY, None), "hello");
        assert_eq!(
            substring("hello", f64::NEG_INFINITY, Some(f64::INFINITY)),
            ""
        );
        assert_eq!(substring("hello", f64::INFINITY, Some(3.0)), "");
    }

    #[test]
    fn test_substring_with_nan() {
        assert_eq!(substring("hello", f64::NAN, Some(1.0)), "");
        assert_eq!(substring("hello", 1.0, Some(f64::NAN)), "");
    }

    #[test]
    fn test_substring_with_round_arguments() {
        assert_eq!(substring("hello", 1.5, Some(2.6)), "ell");
        assert_eq!(substring("hello", -1.5, Some(3.0)), "h");
    }

    #[test]
    fn test_substring_with_start_before_string() {
        assert_eq!(substring("hello", 0.0, Some(3.0)), "he");
    }

    #[test]
    fn test_lang_matches() {
        assert!(lang_matches(Some("en"), "en"));
        assert!(lang_matches(Some("EN"), "en"));
        assert!(lang_matches(Some("en"), "EN"));
        assert!(lang_matches(Some("en-US"), "en"));
        assert!(lang_matches(Some("en-GB"), "en"));

        assert!(!lang_matches(Some("eng"), "en"));
        assert!(!lang_matches(Some("fr"), "en"));
        assert!(!lang_matches(Some("fr-en"), "en"));
        assert!(!lang_matches(None, "en"));
    }

    #[test]
    fn test_normalize_space() {
        assert_eq!(normalize_space(" "), "");
        assert_eq!(normalize_space("\n\t\r "), "");
        assert_eq!(normalize_space("no-space"), "no-space");
        assert_eq!(normalize_space("one space"), "one space");
        assert_eq!(normalize_space("more    whitespace"), "more whitespace");
        assert_eq!(
            normalize_space("  \t leading  and trailing\n"),
            "leading and trailing"
        );
    }

    #[test]
    fn test_translate() {
        assert_eq!(translate("", "", ""), "");
        assert_eq!(translate("", "abc", ""), "");
        assert_eq!(translate("abcd", "abc", ""), "d");
        assert_eq!(translate("abcd", "abc", "cba"), "cbad");
        assert_eq!(translate("abc", "", "abc"), "abc");
    }

    #[test]
    fn test_translate_with_multi_byte_characters() {
        assert_eq!(translate("a🦞b😐c🦞d", "😐c", "🤨🤖"), "a🦞b🤨🤖🦞d");
    }
}
