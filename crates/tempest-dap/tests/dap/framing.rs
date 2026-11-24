use std::io::{self, Read};
use tempest_dap::framing::{
    FrameError, FrameReader, MAX_BODY_BYTES, MAX_HEADER_BYTES, write_frame,
};

struct Bytewise<R>(R);

impl<R: Read> Read for Bytewise<R> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let limit = buf.len().min(1);
        self.0.read(&mut buf[..limit])
    }
}

#[test]
fn reads_a_frame_delivered_one_byte_at_a_time() {
    let mut reader = FrameReader::new(Bytewise(&b"Content-Length: 2\r\n\r\n{}"[..]));
    assert_eq!(reader.read_frame().unwrap().as_deref(), Some(&b"{}"[..]));
}

#[test]
fn reads_two_frames_from_one_read() {
    let mut reader = FrameReader::new(&b"Content-Length: 1\r\n\r\n1Content-Length: 1\r\n\r\n2"[..]);
    assert_eq!(reader.read_frame().unwrap().unwrap(), b"1");
    assert_eq!(reader.read_frame().unwrap().unwrap(), b"2");
}

#[test]
fn accepts_a_lowercase_length_header_and_ignores_other_headers() {
    let bytes = b"Content-Type: application/json\r\ncontent-length:  2 \r\n\r\n{}";
    assert_eq!(
        FrameReader::new(&bytes[..]).read_frame().unwrap().unwrap(),
        b"{}"
    );
}

#[test]
fn eof_between_frames_is_a_clean_close() {
    let mut reader = FrameReader::new(&b"Content-Length: 0\r\n\r\n"[..]);
    assert_eq!(reader.read_frame().unwrap(), Some(Vec::new()));
    assert_eq!(reader.read_frame().unwrap(), None);
}

#[test]
fn eof_inside_a_header_is_an_error() {
    for bytes in ["Content-Length: 42", "Content-Length: 42\r\n"] {
        assert!(matches!(
            FrameReader::new(bytes.as_bytes()).read_frame(),
            Err(FrameError::UnexpectedEof)
        ));
    }
}

#[test]
fn eof_inside_a_body_is_an_error() {
    let bytes = b"Content-Length: 2\r\n\r\n{";
    assert!(matches!(
        FrameReader::new(&bytes[..]).read_frame(),
        Err(FrameError::UnexpectedEof)
    ));
}

#[test]
fn rejects_a_missing_length() {
    let bytes = b"Content-Type: application/json\r\n\r\n";
    assert!(matches!(
        FrameReader::new(&bytes[..]).read_frame(),
        Err(FrameError::MissingContentLength)
    ));
}

#[test]
fn rejects_a_duplicate_length() {
    let bytes = b"Content-Length: 0\r\ncontent-length: 0\r\n\r\n";
    assert!(matches!(
        FrameReader::new(&bytes[..]).read_frame(),
        Err(FrameError::DuplicateContentLength)
    ));
}

#[test]
fn rejects_a_non_decimal_length() {
    for value in ["", "+1", "-1", "1 2", "0xff"] {
        let input = format!("Content-Length: {value}\r\n\r\n");
        assert!(matches!(
            FrameReader::new(input.as_bytes()).read_frame(),
            Err(FrameError::InvalidHeader)
        ));
    }
}

#[test]
fn rejects_a_bare_line_feed_header() {
    let bytes = b"Content-Length: 0\n\r\n";
    assert!(matches!(
        FrameReader::new(&bytes[..]).read_frame(),
        Err(FrameError::InvalidHeader)
    ));
}

#[test]
fn rejects_an_oversized_header() {
    let bytes = format!(
        "Content-Length: 0\r\nX: {}\r\n\r\n",
        "a".repeat(MAX_HEADER_BYTES)
    );
    assert!(matches!(
        FrameReader::new(bytes.as_bytes()).read_frame(),
        Err(FrameError::HeaderTooLarge)
    ));
}

#[test]
fn rejects_an_oversized_body_without_reading_it() {
    struct NoBody;

    impl Read for NoBody {
        fn read(&mut self, _: &mut [u8]) -> io::Result<usize> {
            panic!("reader tried to read the oversized body");
        }
    }

    let length = MAX_BODY_BYTES + 1;
    let header = format!("Content-Length: {length}\r\n\r\n");
    let reader = header.as_bytes().chain(NoBody);
    assert!(
        matches!(FrameReader::new(reader).read_frame(), Err(FrameError::BodyTooLarge(n)) if n == length)
    );
}

#[test]
fn write_then_read_round_trips_utf8() {
    let body = br#"{"x":1}"#;
    let utf8 = "{\"text\":\"Đà Nẵng\"}".as_bytes();
    let mut wire = Vec::new();
    write_frame(&mut wire, utf8).unwrap();
    write_frame(&mut wire, body).unwrap();
    let mut reader = FrameReader::new(wire.as_slice());
    assert_eq!(reader.read_frame().unwrap().unwrap(), utf8);
    assert_eq!(reader.read_frame().unwrap().unwrap(), body);
}

#[test]
fn a_large_header_does_not_allocate_the_body_before_reading() {
    struct Eof;

    impl Read for Eof {
        fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
            assert!(
                buffer.len() < MAX_BODY_BYTES,
                "read requested the entire declared body"
            );
            Ok(0)
        }
    }

    let header = format!("Content-Length: {MAX_BODY_BYTES}\r\n\r\n");
    let mut reader = FrameReader::new(header.as_bytes().chain(Eof));
    assert!(matches!(
        reader.read_frame(),
        Err(FrameError::UnexpectedEof)
    ));
}
