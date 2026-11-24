use std::fmt;
use std::io::{self, BufRead, BufReader, Read, Write};

pub const MAX_HEADER_BYTES: usize = 16 * 1024;
pub const MAX_BODY_BYTES: usize = 256 * 1024 * 1024;

#[derive(Debug)]
pub enum FrameError {
    Io(io::Error),
    HeaderTooLarge,
    BodyTooLarge(usize),
    MissingContentLength,
    DuplicateContentLength,
    InvalidHeader,
    UnexpectedEof,
}

impl fmt::Display for FrameError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io(error) => error.fmt(f),
            Self::HeaderTooLarge => write!(f, "DAP headers exceed {MAX_HEADER_BYTES} bytes"),
            Self::BodyTooLarge(size) => {
                write!(f, "DAP body of {size} bytes exceeds {MAX_BODY_BYTES} bytes")
            }
            Self::MissingContentLength => f.write_str("missing DAP Content-Length header"),
            Self::DuplicateContentLength => f.write_str("duplicate DAP Content-Length header"),
            Self::InvalidHeader => f.write_str("invalid DAP header"),
            Self::UnexpectedEof => f.write_str("unexpected EOF in DAP frame"),
        }
    }
}

impl std::error::Error for FrameError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Io(error) => Some(error),
            _ => None,
        }
    }
}

pub struct FrameReader<R: Read> {
    reader: BufReader<R>,
}

impl<R: Read> FrameReader<R> {
    pub fn new(reader: R) -> Self {
        Self {
            reader: BufReader::new(reader),
        }
    }

    pub fn read_frame(&mut self) -> Result<Option<Vec<u8>>, FrameError> {
        let mut line = Vec::new();
        let mut header_bytes = 0;
        let mut content_length = None;
        loop {
            line.clear();
            let count = self
                .reader
                .by_ref()
                .take((MAX_HEADER_BYTES - header_bytes + 1) as u64)
                .read_until(b'\n', &mut line)
                .map_err(FrameError::Io)?;
            if count == 0 && header_bytes == 0 {
                return Ok(None);
            }
            header_bytes += count;
            if header_bytes > MAX_HEADER_BYTES {
                return Err(FrameError::HeaderTooLarge);
            }
            if !line.ends_with(b"\n") {
                return Err(FrameError::UnexpectedEof);
            }
            let header = line
                .strip_suffix(b"\r\n")
                .ok_or(FrameError::InvalidHeader)?;
            if header.is_empty() {
                break;
            }
            let (name, value) = header.split_at(
                header
                    .iter()
                    .position(|&byte| byte == b':')
                    .ok_or(FrameError::InvalidHeader)?,
            );
            if !header.is_ascii() || name.is_empty() {
                return Err(FrameError::InvalidHeader);
            }
            if name.eq_ignore_ascii_case(b"Content-Length") {
                if content_length.is_some() {
                    return Err(FrameError::DuplicateContentLength);
                }
                let value = value[1..].trim_ascii();
                if value.is_empty() || !value.iter().all(u8::is_ascii_digit) {
                    return Err(FrameError::InvalidHeader);
                }
                let length = value.iter().fold(0_usize, |length, digit| {
                    length
                        .saturating_mul(10)
                        .saturating_add(usize::from(digit - b'0'))
                });
                content_length = Some(length);
            }
        }

        let length = content_length.ok_or(FrameError::MissingContentLength)?;
        if length > MAX_BODY_BYTES {
            return Err(FrameError::BodyTooLarge(length));
        }
        let mut body = vec![0; length];
        self.reader
            .read_exact(&mut body)
            .map_err(|error| match error.kind() {
                io::ErrorKind::UnexpectedEof => FrameError::UnexpectedEof,
                _ => FrameError::Io(error),
            })?;
        Ok(Some(body))
    }
}

pub fn write_frame<W: Write>(writer: &mut W, body: &[u8]) -> io::Result<()> {
    write!(writer, "Content-Length: {}\r\n\r\n", body.len())?;
    writer.write_all(body)?;
    writer.flush()
}
