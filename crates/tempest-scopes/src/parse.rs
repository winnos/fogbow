use std::fmt;

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct PatternError {
    pub offset: usize,
    pub len: usize,
    pub message: String,
}

impl fmt::Display for PatternError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "Column {}: {}", self.offset + 1, self.message)
    }
}

impl std::error::Error for PatternError {}

#[derive(Debug, Eq, PartialEq)]
pub enum Expr {
    Glob {
        pattern: String,
        offset: usize,
        len: usize,
    },
    Not(Box<Expr>),
    And(Vec<Expr>),
    Or(Vec<Expr>),
}

pub fn parse(pattern: &str) -> Result<Expr, PatternError> {
    let mut parser = Parser {
        rest: pattern,
        offset: 0,
    };
    let expr = parser.or(0)?;
    match parser.peek() {
        None => Ok(expr),
        Some(')') => Err(parser.error("Unexpected ')'")),
        Some(_) => Err(parser.error("Expected '&&' or '||' between patterns")),
    }
}

// Bound recursion on project data. Flat chains of && and || do not add depth.
const MAX_NESTING: usize = 128;

struct Parser<'a> {
    rest: &'a str,
    offset: usize,
}

impl Parser<'_> {
    fn or(&mut self, depth: usize) -> Result<Expr, PatternError> {
        let first = self.and(depth)?;
        if !self.take_operator("||") {
            return Ok(first);
        }
        let mut terms = vec![first];
        loop {
            terms.push(self.and(depth)?);
            if !self.take_operator("||") {
                return Ok(Expr::Or(terms));
            }
        }
    }

    fn and(&mut self, depth: usize) -> Result<Expr, PatternError> {
        let first = self.unary(depth)?;
        if !self.take_operator("&&") {
            return Ok(first);
        }
        let mut terms = vec![first];
        loop {
            terms.push(self.unary(depth)?);
            if !self.take_operator("&&") {
                return Ok(Expr::And(terms));
            }
        }
    }

    fn unary(&mut self, depth: usize) -> Result<Expr, PatternError> {
        self.skip_whitespace();
        if depth > MAX_NESTING {
            return Err(self.error("Pattern is nested too deeply"));
        }

        let offset = self.offset;
        match self.peek() {
            Some('!') => {
                self.bump();
                Ok(Expr::Not(Box::new(self.unary(depth + 1)?)))
            }
            Some('(') => {
                self.bump();
                let expr = self.or(depth + 1)?;
                match self.peek() {
                    Some(')') => {
                        self.bump();
                        Ok(expr)
                    }
                    None => {
                        Err(self.error(format!("Expected ')' for '(' at column {}", offset + 1)))
                    }
                    Some(_) => Err(self.error("Expected '&&' or '||' between patterns")),
                }
            }
            Some(')') => Err(self.error("Unexpected ')'")),
            Some('"') => {
                self.bump();
                let start = self.rest;
                let Some(end) = start.find('"') else {
                    return Err(PatternError {
                        offset,
                        len: 1,
                        message: "Unclosed quote".into(),
                    });
                };
                if end == 0 {
                    return Err(PatternError {
                        offset,
                        len: 2,
                        message: "Expected a pattern".into(),
                    });
                }
                let pattern = &start[..end];
                self.rest = &start[end + 1..];
                self.offset += pattern.chars().count() + 1;
                Ok(Expr::Glob {
                    pattern: pattern.into(),
                    offset,
                    len: self.offset - offset,
                })
            }
            None => Err(self.error("Expected a pattern")),
            Some(_) => self.glob(),
        }
    }

    fn glob(&mut self) -> Result<Expr, PatternError> {
        let start = self.rest;
        let offset = self.offset;
        while let Some(ch) = self.peek() {
            if ch.is_whitespace()
                || matches!(ch, '(' | ')' | '"')
                || self.rest.starts_with("&&")
                || self.rest.starts_with("||")
            {
                break;
            }
            self.bump();
        }
        if self.offset == offset {
            return Err(self.error("Expected a pattern"));
        }
        Ok(Expr::Glob {
            pattern: start[..start.len() - self.rest.len()].into(),
            offset,
            len: self.offset - offset,
        })
    }

    fn take_operator(&mut self, operator: &str) -> bool {
        self.skip_whitespace();
        if let Some(rest) = self.rest.strip_prefix(operator) {
            self.rest = rest;
            self.offset += operator.len();
            true
        } else {
            false
        }
    }

    fn peek(&self) -> Option<char> {
        self.rest.chars().next()
    }

    fn bump(&mut self) {
        if let Some(ch) = self.peek() {
            self.rest = &self.rest[ch.len_utf8()..];
            self.offset += 1;
        }
    }

    fn skip_whitespace(&mut self) {
        while self.peek().is_some_and(char::is_whitespace) {
            self.bump();
        }
    }

    fn error(&self, message: impl Into<String>) -> PatternError {
        PatternError {
            offset: self.offset,
            len: usize::from(!self.rest.is_empty()),
            message: message.into(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn glob(pattern: &str, offset: usize, len: usize) -> Expr {
        Expr::Glob {
            pattern: pattern.into(),
            offset,
            len,
        }
    }

    #[test]
    fn precedence_is_not_then_and_then_or() {
        assert_eq!(
            parse("a||b&&!c").unwrap(),
            Expr::Or(vec![
                glob("a", 0, 1),
                Expr::And(vec![glob("b", 3, 1), Expr::Not(Box::new(glob("c", 7, 1)))]),
            ]),
        );
    }

    #[test]
    fn parentheses_group_and_quotes_hold_spaces_and_operators() {
        assert_eq!(
            parse("(a || b) && \"a && (b)!\"").unwrap(),
            Expr::And(vec![
                Expr::Or(vec![glob("a", 1, 1), glob("b", 6, 1)]),
                glob("a && (b)!", 12, 11),
            ]),
        );
    }

    #[test]
    fn a_bang_inside_brackets_is_glob_syntax() {
        assert_eq!(parse("[!a].ts").unwrap(), glob("[!a].ts", 0, 7));
    }

    #[test]
    fn each_syntax_error_reports_its_character_column() {
        for (pattern, offset, len, message) in [
            ("", 0, 0, "Expected a pattern"),
            ("a && ", 5, 0, "Expected a pattern"),
            ("a b", 2, 1, "Expected '&&' or '||' between patterns"),
            (")", 0, 1, "Unexpected ')'"),
            ("\"a", 0, 1, "Unclosed quote"),
        ] {
            assert_eq!(
                parse(pattern).unwrap_err(),
                PatternError {
                    offset,
                    len,
                    message: message.into(),
                },
                "{pattern:?}",
            );
        }
    }

    #[test]
    fn columns_count_characters_not_bytes() {
        let error = parse("tiếng/** second").unwrap_err();
        assert_eq!(error.offset, 9);
        assert_eq!(
            error.to_string(),
            "Column 10: Expected '&&' or '||' between patterns",
        );
    }

    #[test]
    fn the_unclosed_parenthesis_sample_names_the_end_and_the_open_column() {
        let error = parse("src/** && (lib/**").unwrap_err();
        assert_eq!(error.len, 0);
        assert_eq!(
            error.to_string(),
            "Column 18: Expected ')' for '(' at column 11",
        );
    }
}
