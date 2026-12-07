//! Emmet abbreviation expansion for HTML, JSX, and CSS.

mod css;
mod extract;
mod markup;
mod parse;
mod snippet;

use std::{error::Error, fmt};

pub use extract::abbreviation_before;
pub use snippet::Expansion;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Syntax {
    Html,
    Jsx,
    Css,
}

pub struct Options<'a> {
    pub syntax: Syntax,
    pub indent: &'a str,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct EmmetError {
    pub kind: ErrorKind,
    pub offset: usize,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum ErrorKind {
    Empty,
    UnexpectedCharacter(char),
    UnclosedGroup,
    UnclosedAttributes,
    UnclosedText,
    InvalidMultiplier,
    UnknownCssAbbreviation,
    TooLarge,
}

impl fmt::Display for EmmetError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let message = match self.kind {
            ErrorKind::Empty => "empty abbreviation",
            ErrorKind::UnexpectedCharacter(character) => {
                return write!(
                    f,
                    "unexpected character {character:?} at byte {}",
                    self.offset
                );
            }
            ErrorKind::UnclosedGroup => "unclosed group",
            ErrorKind::UnclosedAttributes => "unclosed attribute list",
            ErrorKind::UnclosedText => "unclosed text",
            ErrorKind::InvalidMultiplier => "expected a positive multiplier that fits in usize",
            ErrorKind::UnknownCssAbbreviation => "unknown CSS abbreviation",
            ErrorKind::TooLarge => "expansion exceeds 15 KiB",
        };
        write!(f, "{message} at byte {}", self.offset)
    }
}

impl Error for EmmetError {}

pub const MAX_EXPANSION_BYTES: usize = 15 * 1024;

pub fn expand(abbreviation: &str, options: &Options<'_>) -> Result<Expansion, EmmetError> {
    if abbreviation.trim().is_empty() {
        return Err(EmmetError {
            kind: ErrorKind::Empty,
            offset: 0,
        });
    }

    let mut output = snippet::Builder::default();
    match options.syntax {
        Syntax::Html | Syntax::Jsx => {
            let nodes = parse::parse(abbreviation)?;
            markup::render(&nodes, options, &mut output)?;
        }
        Syntax::Css => css::render(abbreviation, &mut output)?,
    }
    Ok(output.finish())
}
