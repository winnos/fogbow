use sha2::{Digest, Sha256};
use std::{collections::BTreeSet, path::Path};
use tempest_preview::{PORT_WINDOW, preferred_port};

#[test]
fn preferred_port_is_stable_and_inside_the_window() {
    let root = tempfile::tempdir().unwrap().path().canonicalize().unwrap();
    let port = preferred_port(&root);
    assert_eq!(port, preferred_port(&root));
    assert_eq!(PORT_WINDOW, 31500..32000);
    assert!(PORT_WINDOW.contains(&port));
}

#[test]
fn preferred_port_matches_the_documented_formula() {
    let root = tempfile::tempdir().unwrap();
    let root = root.path().canonicalize().unwrap();
    let digest = Sha256::digest(root.as_os_str().as_encoded_bytes());
    let prefix = u64::from_be_bytes(digest[..8].try_into().unwrap());
    assert_eq!(preferred_port(&root), 31500 + (prefix % 500) as u16);
}

#[test]
fn different_roots_spread_across_the_window() {
    let ports: BTreeSet<_> = (0..64)
        .map(|index| preferred_port(&Path::new("/preview-test").join(index.to_string())))
        .collect();
    assert!(ports.len() >= 48);
    assert!(ports.iter().all(|port| PORT_WINDOW.contains(port)));
}
