use std::ops::Range;

use crate::Syntax;

/// Finds the abbreviation ending at a UTF-8 byte offset on the current line.
/// Delimited markup text and attributes can contain ordinary token separators.
pub fn abbreviation_before(source: &str, caret: usize, syntax: Syntax) -> Option<Range<usize>> {
    let prefix = source.get(..caret)?;
    let line = prefix.rsplit(['\n', '\r']).next()?;
    let markup = syntax != Syntax::Css;
    let mut start = 0;
    let mut delimiters = Vec::new();
    let mut quote = None;
    let mut escaped = false;
    let mut tag = false;
    let mut previous = None;
    for (offset, ch) in line.char_indices() {
        let end = offset + ch.len_utf8();
        let prior = previous.replace(ch);
        if std::mem::take(&mut escaped) {
            continue;
        }
        if let Some(open) = quote {
            if ch == open {
                quote = None;
                if delimiters.is_empty() {
                    start = end;
                }
            } else if ch == '\\' {
                escaped = true;
            }
            continue;
        }
        match delimiters.last().map(|&(ch, _)| ch) {
            Some('}') => match ch {
                '}' => {
                    delimiters.pop();
                }
                '{' => delimiters.push(('}', offset)),
                '\\' => escaped = true,
                _ => {}
            },
            Some(']') => match ch {
                ']' => {
                    delimiters.pop();
                }
                '"' | '\'' => quote = Some(ch),
                _ => {}
            },
            _ => match ch {
                '(' if markup => delimiters.push((')', offset)),
                ')' if delimiters.last().is_some_and(|&(close, _)| close == ')') => {
                    delimiters.pop();
                }
                '[' if markup => delimiters.push((']', offset)),
                '{' if syntax == Syntax::Jsx && (offset == start || prior == Some(')')) => {
                    delimiters.clear();
                    start = end;
                }
                '{' if markup => delimiters.push(('}', offset)),
                '<' if markup => {
                    tag = true;
                    delimiters.clear();
                    start = end;
                }
                '>' if markup && (tag || prior == Some('=')) => {
                    tag = false;
                    delimiters.clear();
                    start = end;
                }
                '"' | '\'' | '`' => {
                    // An unclosed quote can still contain an explicit action candidate.
                    start = end;
                    delimiters.clear();
                    if tag {
                        quote = Some(ch);
                    }
                }
                ch if ch.is_alphanumeric()
                    || matches!(ch, '_' | '-' | '+' | '.' | '#')
                    || markup && matches!(ch, '>' | '*' | '^' | '$' | '@' | ':')
                    || !markup && matches!(ch, '%' | '!') => {}
                ch if ch.is_whitespace() && !delimiters.is_empty() => {}
                _ => {
                    delimiters.clear();
                    start = end;
                }
            },
        }
    }
    if syntax == Syntax::Jsx {
        // An unmatched leading parenthesis is JavaScript's expression wrapper.
        for (closing, opening) in delimiters {
            if closing == ')' && matches!(line[start..opening].trim(), "" | "return") {
                start = opening + 1;
            }
        }
    }
    let candidate = line.get(start..)?.trim_start();
    (candidate.chars().any(char::is_alphanumeric) && !candidate.ends_with(char::is_whitespace))
        .then(|| caret - candidate.len()..caret)
}
