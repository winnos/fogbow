use std::io::Write;

use flate2::{Compression, write::GzEncoder};
use tar::{Builder, Header};
use tempfile::NamedTempFile;

pub fn regular(tar: &mut Builder<Vec<u8>>, path: &str, mode: u32, bytes: &[u8]) {
    let mut header = Header::new_ustar();
    header.set_mode(mode);
    header.set_size(bytes.len() as u64);
    tar.append_data(&mut header, path, bytes).unwrap();
}

pub fn compress(tar: &[u8]) -> NamedTempFile {
    let mut file = NamedTempFile::new().unwrap();
    gzip_member(&mut file, tar);
    file
}

pub fn gzip_member(output: impl Write, bytes: &[u8]) {
    let mut gzip = GzEncoder::new(output, Compression::fast());
    gzip.write_all(bytes).unwrap();
    gzip.finish().unwrap();
}

pub fn raw_entry(tar: &mut Vec<u8>, path: &[u8], kind: u8, data: &[u8]) {
    tar.extend_from_slice(&raw_header(path, kind, data.len(), b""));
    tar.extend_from_slice(data);
    tar.resize(tar.len().next_multiple_of(512), 0);
}

pub fn raw_header(path: &[u8], kind: u8, size: usize, link: &[u8]) -> [u8; 512] {
    let mut header = [0; 512];
    header[..path.len()].copy_from_slice(path);
    octal(&mut header[100..108], 0o644);
    octal(&mut header[108..116], 0);
    octal(&mut header[116..124], 0);
    octal(&mut header[124..136], size);
    octal(&mut header[136..148], 0);
    header[148..156].fill(b' ');
    header[156] = kind;
    header[157..157 + link.len()].copy_from_slice(link);
    if kind == b'S' {
        header[257..265].copy_from_slice(b"ustar  \0");
        octal(&mut header[483..495], 0);
    } else {
        header[257..265].copy_from_slice(b"ustar\x0000");
    }
    let checksum = header.iter().map(|&byte| usize::from(byte)).sum();
    octal(&mut header[148..155], checksum);
    header[155] = b' ';
    header
}

pub fn finish(tar: &mut Vec<u8>) -> NamedTempFile {
    tar.write_all(&[0; 1024]).unwrap();
    compress(tar)
}

fn octal(mut field: &mut [u8], value: usize) {
    let width = field.len() - 1;
    write!(field, "{value:0width$o}\0").unwrap();
    assert!(field.is_empty());
}
