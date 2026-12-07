use super::js_debug_env_with;

#[test]
fn legacy_env_js_debug_is_used_when_the_new_key_is_empty() {
    let lookup = |name: &str| match name {
        "FOGBOW_JS_DEBUG" => Some("".into()),
        "TEMPEST_JS_DEBUG" => Some("old-adapter".into()),
        _ => None,
    };
    assert_eq!(js_debug_env_with(lookup), Some("old-adapter".into()));
}
