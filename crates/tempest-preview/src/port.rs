use crate::PreviewError;
use sha2::{Digest, Sha256};
use std::{io, ops::Range, path::Path};

pub const PORT_WINDOW: Range<u16> = 31500..32000;
const WINDOW_SIZE: u16 = PORT_WINDOW.end - PORT_WINDOW.start;

/// 31500 + (the first eight bytes of SHA-256 of the canonical root bytes,
/// interpreted as a big-endian integer) mod 500.
pub fn preferred_port(canonical_root: &Path) -> u16 {
    let digest = Sha256::digest(canonical_root.as_os_str().as_encoded_bytes());
    let hash = u64::from_be_bytes(digest[..8].try_into().unwrap());
    PORT_WINDOW.start + (hash % u64::from(WINDOW_SIZE)) as u16
}

pub(crate) fn claim<T>(
    start: u16,
    mut taken: impl FnMut(u16) -> bool,
    mut bind: impl FnMut(u16) -> io::Result<T>,
) -> Result<T, PreviewError> {
    debug_assert!(PORT_WINDOW.contains(&start));
    let start_offset = start - PORT_WINDOW.start;
    for offset in 0..WINDOW_SIZE {
        let port = PORT_WINDOW.start + (start_offset + offset) % WINDOW_SIZE;
        if taken(port) {
            continue;
        }
        match bind(port) {
            Ok(listener) => return Ok(listener),
            Err(error) if error.kind() == io::ErrorKind::AddrInUse => continue,
            Err(error) => return Err(PreviewError::Io(error)),
        }
    }
    Err(PreviewError::NoFreePort)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn probes_in_order_and_wraps_inside_the_window() {
        let mut probes = Vec::new();
        let result = claim(
            31998,
            |port| {
                probes.push(port);
                port != 31501
            },
            Ok,
        );
        assert_eq!(probes, [31998, 31999, 31500, 31501]);
        assert_eq!(result.unwrap(), 31501);
    }

    #[test]
    fn skips_a_port_that_accepts_connections_without_binding_it() {
        let port = claim(
            31500,
            |port| port == 31500,
            |port| {
                assert_eq!(port, 31501);
                Ok(port)
            },
        )
        .unwrap();
        assert_eq!(port, 31501);
    }

    #[test]
    fn skips_a_port_whose_bind_reports_address_in_use() {
        let mut attempts = Vec::new();
        let port = claim(
            31500,
            |_| false,
            |port| {
                attempts.push(port);
                if port == 31500 {
                    Err(io::ErrorKind::AddrInUse.into())
                } else {
                    Ok(port)
                }
            },
        )
        .unwrap();
        assert_eq!(attempts, [31500, 31501]);
        assert_eq!(port, 31501);
    }

    #[test]
    fn gives_no_free_port_after_five_hundred_attempts() {
        let mut attempts = Vec::new();
        let result = claim(
            31500,
            |_| false,
            |port| {
                attempts.push(port);
                Err::<(), _>(io::ErrorKind::AddrInUse.into())
            },
        );
        assert!(matches!(result, Err(PreviewError::NoFreePort)));
        assert_eq!(attempts, (31500..32000).collect::<Vec<_>>());
    }

    #[test]
    fn returns_other_bind_errors() {
        let result = claim(
            31500,
            |_| false,
            |port| {
                assert_eq!(port, 31500);
                Err::<(), _>(io::ErrorKind::PermissionDenied.into())
            },
        );
        assert!(
            matches!(result, Err(PreviewError::Io(error)) if error.kind() == io::ErrorKind::PermissionDenied)
        );
    }
}
