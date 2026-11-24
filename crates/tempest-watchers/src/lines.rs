use tempest_process::Stream;

#[derive(Default)]
pub(crate) struct Lines {
    stdout: Vec<u8>,
    stderr: Vec<u8>,
}

impl Lines {
    pub(crate) fn push(&mut self, stream: Stream, mut bytes: &[u8], mut line: impl FnMut(&[u8])) {
        let pending = match stream {
            Stream::Stdout => &mut self.stdout,
            Stream::Stderr => &mut self.stderr,
        };
        while let Some(end) = bytes.iter().position(|byte| *byte == b'\n') {
            pending.extend_from_slice(&bytes[..end]);
            line(pending);
            pending.clear();
            bytes = &bytes[end + 1..];
        }
        pending.extend_from_slice(bytes);
    }

    pub(crate) fn finish(self, mut line: impl FnMut(&[u8])) {
        for pending in [&self.stdout, &self.stderr] {
            if !pending.is_empty() {
                line(pending);
            }
        }
    }
}
