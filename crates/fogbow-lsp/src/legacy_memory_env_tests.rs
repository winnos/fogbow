use super::memory_override_with;

#[test]
fn legacy_env_tsserver_memory_is_used_when_the_new_key_is_unset() {
    let read = |current: Option<&str>| {
        memory_override_with(|name| match name {
            "FOGBOW_TSSERVER_MAX_MEMORY_MB" => current.map(Into::into),
            "TEMPEST_TSSERVER_MAX_MEMORY_MB" => Some("8192".into()),
            _ => None,
        })
    };
    assert_eq!(read(None), Some(8192));
    assert_eq!(read(Some("4096")), Some(4096));
    assert_eq!(read(Some("invalid")), None);
}
