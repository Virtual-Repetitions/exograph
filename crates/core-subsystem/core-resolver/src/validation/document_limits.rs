// Copyright Exograph, Inc. All rights reserved.
//
// Use of this software is governed by the Business Source License
// included in the LICENSE file at the root of this repository.
//
// As of the Change Date specified in that file, in accordance with
// the Business Source License, use of this software will be governed
// by the Apache License, Version 2.0.

//! Limits on how deeply a GraphQL document may nest and how far its fragment spreads are followed.
//!
//! The parser and the validator recurse once per level of nesting, and the validator once per
//! fragment spread it follows. These limits bound that recursion. [`check_nesting_depth`] checks
//! the document text with a plain loop, before parsing. The fragment limits are checked where the
//! validator follows spreads (see [`DocumentLimits::max_fragment_depth`]).

use async_graphql_parser::Pos;

use super::validation_error::ValidationError;

/// Deepest bracket nesting (`{`, `[` and `(` together) accepted in a document. The standard
/// introspection query has 10. The parser itself refuses selection sets nested deeper than 64.
pub const DEFAULT_MAX_NESTING_DEPTH: usize = 64;

/// Longest chain of fragment spreads (a spread inside a fragment that is itself spread, and so on)
/// along any path of a document. The standard introspection query uses 3.
pub const DEFAULT_MAX_FRAGMENT_DEPTH: usize = 32;

/// Most fragment spreads expanded while validating one operation. Bounds the total work of
/// expanding spreads, which can otherwise grow exponentially with the number of fragments.
pub const DEFAULT_MAX_FRAGMENT_SPREADS: usize = 1000;

/// Limits applied to every GraphQL document before and during validation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DocumentLimits {
    /// See [`DEFAULT_MAX_NESTING_DEPTH`].
    pub max_nesting_depth: usize,
    /// See [`DEFAULT_MAX_FRAGMENT_DEPTH`].
    pub max_fragment_depth: usize,
    /// See [`DEFAULT_MAX_FRAGMENT_SPREADS`].
    pub max_fragment_spreads: usize,
}

impl Default for DocumentLimits {
    fn default() -> Self {
        Self {
            max_nesting_depth: DEFAULT_MAX_NESTING_DEPTH,
            max_fragment_depth: DEFAULT_MAX_FRAGMENT_DEPTH,
            max_fragment_spreads: DEFAULT_MAX_FRAGMENT_SPREADS,
        }
    }
}

/// Refuse a document whose brackets nest deeper than `max_depth`, without recursing.
///
/// Every recursive rule of the executable GraphQL grammar (selection sets, inline fragments,
/// list and object values, list types) passes through a bracket, so the parser's recursion depth
/// is bounded by the bracket depth this function measures. Brackets inside strings, block strings
/// and comments do not count, matching how the parser reads them:
///
/// - `#` starts a comment that runs to the end of the line.
/// - `"` starts a string that ends at the next unescaped `"`. A backslash escapes the next
///   character. (A string the parser would reject, such as one broken by a newline, ends the
///   parse there, so how the text after it is counted does not matter.)
/// - `"""` starts a block string that ends at the next `"""` not written as `\"""`. When there is
///   no such end, the parser instead reads `""` as an empty string and goes on, so in that case
///   every opening bracket left in the document is counted as if it nested.
///
/// Closing brackets that close nothing are ignored: the parser stops at them.
pub fn check_nesting_depth(query: &str, max_depth: usize) -> Result<(), ValidationError> {
    let bytes = query.as_bytes();
    let len = bytes.len();
    let mut depth: usize = 0;
    let mut i = 0;

    let too_deep = |at: usize| {
        tracing::warn!(
            max_depth,
            "Refused a GraphQL document nested deeper than the allowed maximum"
        );
        ValidationError::DocumentTooDeep {
            max_depth,
            pos: position_of(query, at),
        }
    };

    while i < len {
        match bytes[i] {
            b'#' => {
                while i < len && bytes[i] != b'\n' && bytes[i] != b'\r' {
                    i += 1;
                }
            }
            b'"' if bytes[i..].starts_with(b"\"\"\"") => match block_string_end(bytes, i + 3) {
                Some(end) => i = end,
                None => {
                    // Unterminated block string: the parser falls back to reading `""` and
                    // continues, so count the remaining opening brackets as nested.
                    let remaining_opens = bytes[i..]
                        .iter()
                        .filter(|b| matches!(b, b'{' | b'[' | b'('))
                        .count();
                    if depth + remaining_opens > max_depth {
                        return Err(too_deep(i));
                    }
                    return Ok(());
                }
            },
            b'"' => {
                i += 1;
                while i < len {
                    match bytes[i] {
                        b'\\' => i += 2,
                        b'"' => {
                            i += 1;
                            break;
                        }
                        b'\n' | b'\r' => break,
                        _ => i += 1,
                    }
                }
            }
            b'{' | b'[' | b'(' => {
                depth += 1;
                if depth > max_depth {
                    return Err(too_deep(i));
                }
                i += 1;
            }
            b'}' | b']' | b')' => {
                depth = depth.saturating_sub(1);
                i += 1;
            }
            _ => i += 1,
        }
    }

    Ok(())
}

/// The index just past the `"""` that closes a block string whose content starts at `start`, or
/// `None` if it is never closed. `\"""` inside the content does not close it.
fn block_string_end(bytes: &[u8], start: usize) -> Option<usize> {
    let mut i = start;
    while i < bytes.len() {
        if bytes[i..].starts_with(b"\\\"\"\"") {
            i += 4;
        } else if bytes[i..].starts_with(b"\"\"\"") {
            return Some(i + 3);
        } else {
            i += 1;
        }
    }
    None
}

/// Line and column (both from 1, column in characters) of a byte offset.
fn position_of(query: &str, offset: usize) -> Pos {
    let before = &query[..offset];
    let line_start = before.rfind('\n').map(|n| n + 1).unwrap_or(0);
    Pos {
        line: before.matches('\n').count() + 1,
        column: before[line_start..].chars().count() + 1,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn depth_ok(query: &str, max: usize) -> bool {
        check_nesting_depth(query, max).is_ok()
    }

    #[test]
    fn counts_all_bracket_kinds_together() {
        assert!(depth_ok("{ a(x: [{b: 1}]) }", 4));
        assert!(!depth_ok("{ a(x: [{b: 1}]) }", 3));
        assert!(depth_ok("query($v: [[Int]]) { a }", 3));
        assert!(!depth_ok("query($v: [[Int]]) { a }", 2));
    }

    #[test]
    fn siblings_do_not_add_up() {
        let query = "{ a { b } c { d } e { f { g } } }";
        assert!(depth_ok(query, 3));
        assert!(!depth_ok(query, 2));
    }

    #[test]
    fn brackets_in_strings_do_not_count() {
        let query = r#"{ a(x: "[[[[[[{{{{{((((") }"#;
        assert!(depth_ok(query, 2));
        // An escaped quote does not end the string.
        let query = r#"{ a(x: "\" [[[[[[ \\\" {{{{") }"#;
        assert!(depth_ok(query, 2));
    }

    #[test]
    fn closing_brackets_in_strings_do_not_hide_nesting() {
        // If the `]]]]` inside the string counted, the depth would look like 3 at the end.
        let query = r#"{ a(x: [[[ "]]]]]]]]" [[[[ 1 ]]]] ]]]) }"#;
        assert!(!depth_ok(query, 8));
        assert!(depth_ok(query, 9));
    }

    #[test]
    fn brackets_in_block_strings_do_not_count() {
        let query = "{ a(x: \"\"\"\n [[[[[[ {{{{ \n \"quoted\" \\\"\"\" ]]]]\n\"\"\") }";
        assert!(depth_ok(query, 2));
    }

    #[test]
    fn closing_brackets_in_block_strings_do_not_hide_nesting() {
        let query = "{ a(x: [[[ \"\"\" ]]]]]] \"\"\" [[[[ 1 ]]]] ]]]) }";
        assert!(!depth_ok(query, 8));
        assert!(depth_ok(query, 9));
    }

    #[test]
    fn brackets_in_comments_do_not_count() {
        let query = "{ # [[[[[[ {{{{{ \"\n  a # ]]]] }}}}\r  b\r\n}";
        assert!(depth_ok(query, 1));
        // A closing bracket in a comment does not hide nesting either.
        let query = "{ a(x: [[[ # ]]]]]]]]\n [[[[ 1 ]]]] ]]]) }";
        assert!(!depth_ok(query, 8));
    }

    #[test]
    fn quotes_in_comments_do_not_start_strings() {
        // If the `"` in the comment started a string, the brackets after it would be hidden.
        let query = "{ # \"\n a(x: [[[[1]]]]) }";
        assert!(!depth_ok(query, 5));
        assert!(depth_ok(query, 6));
    }

    #[test]
    fn unterminated_block_string_counts_every_later_bracket() {
        // The parser reads `""` and then `" x"` as two strings, so the list after them is
        // parsed for real.
        let query = format!(
            "{{ a(x: [\"\"\" x\" {}1{}]) }}",
            "[".repeat(10),
            "]".repeat(10)
        );
        assert!(!depth_ok(&query, 12));
        assert!(depth_ok(&query, 13));
    }

    #[test]
    fn unbalanced_closers_do_not_reduce_depth_below_zero() {
        let query = format!(
            "]]]]]]]]]] {{ a(x: {}1{}) }}",
            "[".repeat(10),
            "]".repeat(10)
        );
        assert!(!depth_ok(&query, 11));
        assert!(depth_ok(&query, 12));
    }

    #[test]
    fn reports_where_the_limit_was_crossed() {
        let err = check_nesting_depth("{\n  a(x: [[1]])\n}", 2).unwrap_err();
        match err {
            ValidationError::DocumentTooDeep { max_depth, pos } => {
                assert_eq!(max_depth, 2);
                assert_eq!((pos.line, pos.column), (2, 8));
            }
            other => panic!("unexpected error {other:?}"),
        }
    }

    #[test]
    fn message_does_not_echo_the_document() {
        let query = format!(
            "{{ secret_field(x: {}1{}) }}",
            "[".repeat(100),
            "]".repeat(100)
        );
        let message = check_nesting_depth(&query, 64).unwrap_err().to_string();
        assert!(!message.contains("secret_field"));
        assert!(!message.contains('['));
    }

    #[test]
    fn handles_multibyte_text() {
        let query = "{ a(x: \"é[[[\") # ü{{{\n b(y: [\"ö\"]) }";
        assert!(depth_ok(query, 3));
        assert!(!depth_ok(query, 2));
    }

    #[test]
    fn huge_inputs_are_scanned_in_linear_time() {
        // About 2 MB each: one pass, no quadratic rescans.
        let query = "\"\"\"[".repeat(500_000);
        let started = std::time::Instant::now();
        assert!(!depth_ok(&query, 64));
        let flat = "{ a } ".repeat(350_000);
        assert!(depth_ok(&flat, 64));
        let strings = "\"[[[[[[[[\" ".repeat(200_000);
        assert!(depth_ok(&strings, 1));
        assert!(started.elapsed() < std::time::Duration::from_secs(10));
    }
}
