//! Bounded framing for newline-delimited JSON.

use serde_json::Value;

/// Maximum record size in bytes, excluding the newline.
pub const MAX_LINE_BYTES: usize = 8 * 1024 * 1024;

#[derive(PartialEq, Eq)]
pub enum Record {
    Json(Value),
    Invalid,
    Oversized,
}

#[derive(Default)]
pub struct LineSplitter {
    pending: Vec<u8>,
    discarding: bool,
}

impl LineSplitter {
    /// Emit complete records in order as bytes arrive. An oversized record is
    /// reported once, and subsequent bytes on that line are discarded.
    pub fn push(&mut self, mut bytes: &[u8], mut emit: impl FnMut(Record)) {
        while !bytes.is_empty() {
            let newline = bytes.iter().position(|&byte| byte == b'\n');
            let end = newline.unwrap_or(bytes.len());
            if !self.discarding {
                if end > MAX_LINE_BYTES - self.pending.len() {
                    self.pending.clear();
                    self.discarding = true;
                    emit(Record::Oversized);
                } else if self.pending.is_empty() && newline.is_some() {
                    emit(parse(&bytes[..end]));
                } else {
                    self.pending.extend_from_slice(&bytes[..end]);
                    if newline.is_some() {
                        emit(parse(&self.pending));
                        self.pending.clear();
                    }
                }
            }
            if newline.is_none() {
                break;
            }
            self.discarding = false;
            bytes = &bytes[end + 1..];
        }
    }

    /// Emit an unterminated final record at EOF, if one remains.
    pub fn finish(self) -> Option<Record> {
        (!self.pending.is_empty()).then(|| parse(&self.pending))
    }
}

fn parse(bytes: &[u8]) -> Record {
    serde_json::from_slice(bytes).map_or(Record::Invalid, Record::Json)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn split(chunks: &[&[u8]]) -> Vec<Record> {
        let mut splitter = LineSplitter::default();
        let mut records = Vec::new();
        for chunk in chunks {
            splitter.push(chunk, |record| records.push(record));
        }
        records.extend(splitter.finish());
        records
    }

    #[test]
    fn emits_a_line_split_across_three_chunks_once() {
        assert!(
            split(&[b"{", b"\"text\":\"hi", b"\"}\n"]) == [Record::Json(json!({"text": "hi"}))]
        );
    }

    #[test]
    fn emits_two_lines_from_one_chunk() {
        assert!(
            split(&[b"true\nfalse\n"]) == [Record::Json(json!(true)), Record::Json(json!(false))]
        );
    }

    #[test]
    fn emits_the_unterminated_line_at_eof() {
        assert!(
            split(&[b"true\nfalse"]) == [Record::Json(json!(true)), Record::Json(json!(false))]
        );
    }

    #[test]
    fn skips_an_oversized_line_after_reporting_it_once() {
        let mut line = vec![b' '; MAX_LINE_BYTES];
        line[0] = b'1';
        assert!(split(&[&line, b"\n"]) == [Record::Json(json!(1))]);
        assert!(
            split(&[&line, b"   ", &line, b"\ntrue\n"])
                == [Record::Oversized, Record::Json(json!(true))]
        );
        assert!(split(&[&line, b" "]) == [Record::Oversized]);
    }

    #[test]
    fn recovers_after_invalid_json() {
        assert!(split(&[b"broken\n42\n"]) == [Record::Invalid, Record::Json(json!(42))]);
    }

    #[test]
    fn accepts_crlf() {
        assert!(split(&[b"42\r", b"\n"]) == [Record::Json(json!(42))]);
    }
}
