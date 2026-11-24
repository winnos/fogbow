use crate::{EmmetError, ErrorKind, MAX_EXPANSION_BYTES};

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct Expansion {
    snippet: String,
    text: String,
    tab_stops: Vec<usize>,
}

impl Expansion {
    /// Snippet text with numbered tab stops and escaped literal dollars, closing braces, and backslashes.
    pub fn snippet(&self) -> &str {
        &self.snippet
    }

    /// The same text with tab stops removed.
    pub fn text(&self) -> String {
        self.text.clone()
    }

    /// Byte offsets into the plain text, with the first tab stop as the initial caret position.
    pub fn tab_stops(&self) -> Vec<usize> {
        self.tab_stops.clone()
    }
}

#[derive(Default)]
pub(crate) struct Builder(Expansion);

impl Builder {
    pub(crate) fn is_empty(&self) -> bool {
        self.0.snippet.is_empty()
    }

    pub(crate) fn push(&mut self, text: &str, offset: usize) -> Result<(), EmmetError> {
        let remaining = MAX_EXPANSION_BYTES - self.0.snippet.len();
        if text.len() > remaining
            || text.match_indices(['$', '}', '\\']).count() > remaining - text.len()
        {
            return Err(too_large(offset));
        }
        for character in text.chars() {
            if matches!(character, '$' | '}' | '\\') {
                self.0.snippet.push('\\');
            }
            self.0.snippet.push(character);
        }
        self.0.text.push_str(text);
        Ok(())
    }

    pub(crate) fn tab_stop(&mut self, offset: usize) -> Result<(), EmmetError> {
        let stop = format!("${{{}}}", self.0.tab_stops.len() + 1);
        if stop.len() > MAX_EXPANSION_BYTES - self.0.snippet.len() {
            return Err(too_large(offset));
        }
        self.0.tab_stops.push(self.0.text.len());
        self.0.snippet.push_str(&stop);
        Ok(())
    }

    pub(crate) fn finish(self) -> Expansion {
        self.0
    }
}

pub(crate) fn too_large(offset: usize) -> EmmetError {
    EmmetError {
        kind: ErrorKind::TooLarge,
        offset,
    }
}
