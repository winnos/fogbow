use super::log_path;
use std::path::PathBuf;

#[test]
fn legacy_env_lsp_log_is_used_when_the_new_key_is_empty() {
    let read = |current: &str| {
        log_path(|name| match name {
            "FOGBOW_LSP_LOG" => Some(current.into()),
            "TEMPEST_LSP_LOG" => Some("old-log.jsonl".into()),
            _ => None,
        })
    };
    assert_eq!(read(""), Some(PathBuf::from("old-log.jsonl")));
    assert_eq!(read("new-log.jsonl"), Some(PathBuf::from("new-log.jsonl")));
}
