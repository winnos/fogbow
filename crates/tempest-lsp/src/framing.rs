//! Byte-oriented Content-Length framing, independent of JSON and LSP messages.
use std::io;
use tokio::io::{AsyncBufReadExt, AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, BufReader};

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
        loop {
            let mut line = Vec::new();
            if self.reader.read_until(b'\n', &mut line).await? == 0 {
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
