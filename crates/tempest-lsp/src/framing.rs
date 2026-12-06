//! Byte-oriented Content-Length and newline framing.
use std::io;
use tokio::io::{AsyncBufReadExt, AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, BufReader};

const MAX_HEADER_BYTES: usize = 16 * 1024;
const MAX_BODY_BYTES: usize = 256 * 1024 * 1024;
const MAX_LINE_BYTES: usize = 8 * 1024 * 1024;

pub struct FrameReader<R> {
    reader: BufReader<R>,
}
impl<R: AsyncRead + Unpin> FrameReader<R> {
    pub fn new(reader: R) -> Self {
        Self {
            reader: BufReader::new(reader),
        }
    }

    /// None is a clean EOF between messages; partial frames are errors.
    pub async fn read_frame(&mut self) -> io::Result<Option<Vec<u8>>> {
        let mut content_length = None;
        let mut seen_header = false;
        let mut header_bytes = 0;
        loop {
            let mut line = Vec::new();
            let count = (&mut self.reader)
                .take((MAX_HEADER_BYTES - header_bytes + 1) as u64)
                .read_until(b'\n', &mut line)
                .await?;
            header_bytes += count;
            if header_bytes > MAX_HEADER_BYTES {
                return Err(invalid("frame header exceeds size limit"));
            }
            if count == 0 {
                return if seen_header {
                    Err(io::Error::new(
                        io::ErrorKind::UnexpectedEof,
                        "incomplete frame header",
                    ))
                } else {
                    Ok(None)
                };
            }
            seen_header = true;
            let line = line
                .strip_suffix(b"\r\n")
                .ok_or_else(|| invalid("header needs CRLF"))?;
            if line.is_empty() {
                break;
            }
            if !line.is_ascii() {
                return Err(invalid("header must be ASCII"));
            }
            let header = std::str::from_utf8(line).map_err(|_| invalid("invalid header"))?;
            let (name, value) = header
                .split_once(':')
                .ok_or_else(|| invalid("invalid header"))?;
            if name.eq_ignore_ascii_case("Content-Length") {
                if content_length.is_some() {
                    return Err(invalid("duplicate Content-Length"));
                }
                let value = value.trim();
                if value.is_empty() || !value.bytes().all(|byte| byte.is_ascii_digit()) {
                    return Err(invalid("invalid Content-Length"));
                }
                content_length = Some(
                    value
                        .parse::<usize>()
                        .map_err(|_| invalid("invalid Content-Length"))?,
                );
            }
        }
        let length = content_length.ok_or_else(|| invalid("missing Content-Length"))?;
        if length > MAX_BODY_BYTES {
            return Err(invalid("Content-Length exceeds size limit"));
        }
        let mut body = Vec::new();
        body.try_reserve_exact(length).map_err(io::Error::other)?;
        body.resize(length, 0);
        self.reader.read_exact(&mut body).await?;
        Ok(Some(body))
    }
}

pub async fn write_frame<W: AsyncWrite + Unpin>(writer: &mut W, body: &[u8]) -> io::Result<()> {
    writer
        .write_all(format!("Content-Length: {}\r\n\r\n", body.len()).as_bytes())
        .await?;
    writer.write_all(body).await?;
    writer.flush().await
}

pub(crate) struct LineReader<R> {
    reader: BufReader<R>,
}

pub(crate) enum Line {
    Body(Vec<u8>),
    Oversized,
}

impl<R: AsyncRead + Unpin> LineReader<R> {
    pub(crate) fn new(reader: R) -> Self {
        Self {
            reader: BufReader::new(reader),
        }
    }

    /// An oversized line is discarded through its delimiter before being reported.
    pub(crate) async fn read_line(&mut self) -> io::Result<Option<Line>> {
        let mut line = Vec::new();
        let mut oversized = false;
        loop {
            let available = self.reader.fill_buf().await?;
            if available.is_empty() {
                return if oversized {
                    Ok(Some(Line::Oversized))
                } else {
                    Ok((!line.iter().all(u8::is_ascii_whitespace)).then_some(Line::Body(line)))
                };
            }
            let newline = available.iter().position(|byte| *byte == b'\n');
            let size = newline.unwrap_or(available.len());
            oversized |= line.len() + size > MAX_LINE_BYTES;
            if !oversized {
                line.extend_from_slice(&available[..size]);
            }
            self.reader.consume(size + usize::from(newline.is_some()));
            if newline.is_some() {
                if oversized {
                    return Ok(Some(Line::Oversized));
                }
                if !line.iter().all(u8::is_ascii_whitespace) {
                    return Ok(Some(Line::Body(line)));
                }
                line.clear();
            }
        }
    }
}

pub(crate) async fn write_line<W: AsyncWrite + Unpin>(
    writer: &mut W,
    body: &[u8],
) -> io::Result<()> {
    writer.write_all(body).await?;
    writer.write_all(b"\n").await?;
    writer.flush().await
}
fn invalid(message: &'static str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message)
}

#[cfg(test)]
mod tests {
    use super::*;
    fn run(future: impl std::future::Future<Output = ()>) {
        tokio::runtime::Builder::new_current_thread()
            .build()
            .unwrap()
            .block_on(future);
    }

    #[test]
    fn framing_lines_skip_blanks_and_recover_after_oversized_records() {
        run(async {
            let mut bytes = b" \r\n\n".to_vec();
            bytes.extend(std::iter::repeat_n(b'x', MAX_LINE_BYTES + 1));
            bytes.extend_from_slice(b"\n");
            write_line(&mut bytes, br#"{"text":"valid"}"#)
                .await
                .unwrap();
            bytes.extend_from_slice(b"last");
            let mut reader = LineReader::new(bytes.as_slice());
            assert!(matches!(
                reader.read_line().await.unwrap(),
                Some(Line::Oversized)
            ));
            assert!(matches!(reader.read_line().await.unwrap(),
                Some(Line::Body(body)) if body == br#"{"text":"valid"}"#));
            assert!(matches!(reader.read_line().await.unwrap(),
                Some(Line::Body(body)) if body == b"last"));
            assert!(reader.read_line().await.unwrap().is_none());
        });
    }
    #[test]
    fn framing_roundtrip() {
        run(async {
            let body = "{\"text\":\"tiếng Việt\"}".as_bytes();
            let mut wire = Vec::new();
            write_frame(&mut wire, body).await.unwrap();
            assert!(wire.starts_with(format!("Content-Length: {}\r\n\r\n", body.len()).as_bytes()));
            let mut reader = FrameReader::new(wire.as_slice());
            assert_eq!(reader.read_frame().await.unwrap().unwrap(), body);
            assert!(reader.read_frame().await.unwrap().is_none());
            let mut wire = Vec::new();
            write_frame(&mut wire, &[0, 255]).await.unwrap();
            assert_eq!(
                FrameReader::new(wire.as_slice())
                    .read_frame()
                    .await
                    .unwrap()
                    .unwrap(),
                [0, 255]
            );
        });
    }
    #[test]
    fn framing_handles_split_and_coalesced_reads() {
        run(async {
            let (mut writer, reader) = tokio::io::duplex(1);
            let task = tokio::spawn(async move {
                let bytes = b"Content-Type: application/vscode-jsonrpc; charset=utf-8\r\ncontent-length: 3\r\n\r\noneContent-Length: 3\r\n\r\ntwoContent-Length: 0\r\n\r\n";
                for byte in bytes {
                    writer.write_all(&[*byte]).await.unwrap();
                }
            });
            let mut reader = FrameReader::new(reader);
            for expected in [b"one".as_slice(), b"two", b""] {
                assert_eq!(reader.read_frame().await.unwrap().unwrap(), expected);
            }
            assert!(reader.read_frame().await.unwrap().is_none());
            task.await.unwrap();
            let mut reader = FrameReader::new(
                b"Content-Length: 1\r\n\r\naContent-Length: 1\r\n\r\nb".as_slice(),
            );
            assert_eq!(reader.read_frame().await.unwrap().unwrap(), b"a");
            assert_eq!(reader.read_frame().await.unwrap().unwrap(), b"b");
        });
    }
    #[test]
    fn framing_rejects_missing_or_bad_content_length() {
        run(async {
            for bytes in [
                b"\r\n".as_slice(),
                b"Content-Type: application/json\r\n\r\n",
                b"Content-Length: no\r\n\r\n",
                b"Content-Length: -1\r\n\r\n",
                b"Content-Length: +1\r\n\r\n",
                b"Content-Length: \r\n\r\n",
                b"Content-Length: 999999999999999999999999\r\n\r\n",
                b"Content-Length: 0\r\nContent-Length: 0\r\n\r\n",
                b"Content-Length: 0\n\n",
            ] {
                assert_eq!(
                    FrameReader::new(bytes)
                        .read_frame()
                        .await
                        .unwrap_err()
                        .kind(),
                    io::ErrorKind::InvalidData,
                    "{bytes:?}"
                );
            }
            for bytes in [
                b"Content-Length: 2\r\n\r\na".as_slice(),
                b"Content-Length: 2\r\n",
            ] {
                assert_eq!(
                    FrameReader::new(bytes)
                        .read_frame()
                        .await
                        .unwrap_err()
                        .kind(),
                    io::ErrorKind::UnexpectedEof
                );
            }
        });
    }
}

#[cfg(test)]
mod limits_tests {
    use super::*;
    #[test]
    fn oversized_headers_and_bodies_are_protocol_errors() {
        tokio::runtime::Builder::new_current_thread()
            .build()
            .unwrap()
            .block_on(async {
                let huge_line = format!(
                    "X-Extra: {}\r\nContent-Length: 0\r\n\r\n",
                    "a".repeat(16 * 1024)
                );
                let many_lines = format!("{}Content-Length: 0\r\n\r\n", "X: a\r\n".repeat(4096));
                for header in [
                    huge_line,
                    many_lines,
                    "Content-Length: 268435457\r\n\r\n".into(),
                ] {
                    let error = FrameReader::new(header.as_bytes())
                        .read_frame()
                        .await
                        .unwrap_err();
                    assert_eq!(error.kind(), io::ErrorKind::InvalidData);
                    assert!(error.to_string().contains("limit"));
                }
            });
    }
}
