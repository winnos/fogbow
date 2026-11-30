use super::{restart, setup, shutdown, wait_owner};
use crate::state::{lsp::tests::Fixture, settings};
use gpui::TestAppContext;
use serde_json::Value;

fn initialization_options(fixture: &Fixture) -> Vec<Value> {
    fixture
        .messages()
        .into_iter()
        .filter(|message| message["method"] == "initialize")
        .map(|message| message["params"]["initializationOptions"].clone())
        .collect()
}

#[gpui::test]
fn restart_applies_a_changed_limit(cx: &mut TestAppContext) {
    let fixture = Fixture::new(false);
    let path = fixture.root.join("memory.ts");
    std::fs::write(&path, "export const value = 1;\n").unwrap();
    let (owner, mut v) = setup(cx, &fixture);
    owner.update(&mut v, |view, cx| {
        view.server_memory.override_mb = None;
        view.open_document(path, cx);
        view.respond_dialog(crate::state::dialog::Choice::Trust, cx);
    });
    wait_owner(&owner, &mut v, |view| view.language_server_ready());
    let old_pid = owner.read_with(&v, |view, _| view.language_server_process_id().unwrap());
    assert_eq!(
        initialization_options(&fixture)[0]["maxTsServerMemory"],
        4096
    );

    owner.update(&mut v, |view, cx| {
        let settings = settings::load(
            &view.settings,
            Some(r#"{"typescript.tsserver.maxMemory":6144}"#),
        );
        view.apply_settings(settings, cx);
        assert_eq!(view.settings.typescript_max_memory, 6144);
    });
    v.run_until_parked();
    owner.read_with(&v, |view, _| {
        assert_eq!(view.language_server_process_id(), Some(old_pid));
    });
    assert_eq!(initialization_options(&fixture).len(), 1);

    restart(&owner, &mut v);
    wait_owner(&owner, &mut v, |view| {
        view.language_server_process_id()
            .is_some_and(|pid| pid != old_pid)
    });
    shutdown(&owner, &mut v);
    let options = initialization_options(&fixture);
    assert_eq!(options.len(), 2);
    assert_eq!(options[1]["maxTsServerMemory"], 6144);
}

#[gpui::test]
fn auto_omits_the_option_on_the_wire(cx: &mut TestAppContext) {
    let fixture = Fixture::new(false);
    let path = fixture.root.join("memory.ts");
    std::fs::write(&path, "export const value = 1;\n").unwrap();
    let (owner, mut v) = setup(cx, &fixture);
    owner.update(&mut v, |view, cx| {
        view.server_memory.override_mb = None;
        let settings = settings::load(
            &view.settings,
            Some(r#"{"typescript.tsserver.maxMemory":0}"#),
        );
        view.apply_settings(settings, cx);
        assert_eq!(view.settings.typescript_max_memory, 0);
        view.open_document(path, cx);
        view.respond_dialog(crate::state::dialog::Choice::Trust, cx);
    });
    wait_owner(&owner, &mut v, |view| view.language_server_ready());
    shutdown(&owner, &mut v);
    let options = initialization_options(&fixture);
    assert_eq!(options.len(), 1);
    assert!(
        options[0]
            .as_object()
            .unwrap()
            .get("maxTsServerMemory")
            .is_none()
    );
}
