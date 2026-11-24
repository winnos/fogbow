use tempest_process::Stream;

const MAX_LINE_BYTES: usize = 64 * 1024;

#[derive(Default)]
pub(crate) struct Lines {
    stdout: PendingLine,
    stderr: PendingLine,
}

#[derive(Default)]
struct PendingLine {
    bytes: Vec<u8>,
    oversized: bool,
}

impl Lines {
    pub(crate) fn push(&mut self, stream: Stream, bytes: &[u8], mut line: impl FnMut(&[u8])) {
        let pending = match stream {
            Stream::Stdout => &mut self.stdout,
            Stream::Stderr => &mut self.stderr,
        };
        for chunk in bytes.split_inclusive(|byte| *byte == b'\n') {
            let terminated = chunk.strip_suffix(b"\n");
            let content = terminated.unwrap_or(chunk);
            if !pending.oversized {
                if content.len() <= MAX_LINE_BYTES - pending.bytes.len() {
                    pending.bytes.extend_from_slice(content);
                } else {
                    pending.bytes.clear();
                    pending.oversized = true;
                }
            }
            if terminated.is_some() {
                if !pending.oversized {
                    line(&pending.bytes);
                    pending.bytes.clear();
                }
                pending.oversized = false;
            }
        }
    }

    pub(crate) fn finish(self, mut line: impl FnMut(&[u8])) {
        for pending in [&self.stdout.bytes, &self.stderr.bytes] {
            if !pending.is_empty() {
                line(pending);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn oversized_lines_are_discarded_and_normal_lines_resume() {
        let at_limit = vec![b'x'; 64 * 1024];
        let mut lines = Lines::default();
        let mut emitted = Vec::new();
        let mut record = |line: &[u8]| emitted.push(line.to_vec());

        lines.push(Stream::Stdout, &at_limit, &mut record);
        lines.push(Stream::Stdout, b"\n", &mut record);

        lines.push(Stream::Stdout, &at_limit, &mut record);
        lines.push(Stream::Stdout, b"overflow", &mut record);
        lines.push(Stream::Stderr, b"stderr\n", &mut record);
        lines.push(Stream::Stdout, b"discard this too\nnormal\n", &mut record);
        lines.push(Stream::Stdout, b"trailing", &mut record);
        lines.push(Stream::Stderr, &at_limit, &mut record);
        lines.push(Stream::Stderr, b"discard at EOF", &mut record);
        lines.finish(record);

        assert_eq!(
            emitted.iter().map(Vec::len).collect::<Vec<_>>(),
            [64 * 1024, 6, 6, 8]
        );
        assert_eq!(
            &emitted[1..],
            [b"stderr".as_slice(), b"normal", b"trailing"]
        );
    }
}
