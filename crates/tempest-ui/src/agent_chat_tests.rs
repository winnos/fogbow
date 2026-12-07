use crate::{
    actions,
    foundation::Foundation,
    input::tests::setup_document,
    state::{dock::ToolWindowId, trust::FolderTrust},
};
use gpui::{Entity, TestAppContext, VisualTestContext};

fn workbench(
    cx: &mut TestAppContext,
    trusted: Option<bool>,
) -> (tempfile::TempDir, Entity<Foundation>, VisualTestContext) {
    cx.executor().allow_parking();
    let (project, owner, mut visual) = setup_document(cx, "example.txt", b"");
    owner.update(&mut visual, |view, cx| {
        let root = project.path().to_owned();
        let support = root.join("support");
        view.open_project(root.clone(), cx);
        view.config_directory = Some(support.clone());
        let mut trust = FolderTrust::load(root, support);
        view.folder_trust = Some(match trusted {
            Some(true) => {
                let (trust, result) = trust.persist();
                result.unwrap();
                trust
            }
            Some(false) => {
                trust.dont_trust();
                trust
            }
            None => trust,
        });
    });
    visual.run_until_parked();
    (project, owner, visual)
}

#[gpui::test]
fn the_action_toggles_agent_chat_on_the_right(cx: &mut TestAppContext) {
    let (_project, owner, mut visual) = workbench(cx, Some(true));
    visual.dispatch_action(actions::AgentChat);
    assert!(visual.debug_bounds("dock-right").is_some());
    assert!(visual.debug_bounds("agent-chat-empty").is_some());
    assert!(visual.debug_bounds("agent-chat-untrusted").is_none());
    owner.read_with(&visual, |view, _| {
        assert!(view.tool_window_focused(ToolWindowId::AgentChat));
    });
    visual.dispatch_action(actions::AgentChat);
    owner.read_with(&visual, |view, _| {
        assert!(!view.dock.showing(ToolWindowId::AgentChat));
    });
}

#[gpui::test]
fn an_untrusted_or_undecided_project_shows_the_disabled_panel(cx: &mut TestAppContext) {
    let (_project, owner, mut visual) = workbench(cx, None);
    visual.dispatch_action(actions::AgentChat);
    assert!(visual.debug_bounds("agent-chat-untrusted").is_some());
    assert!(visual.debug_bounds("agent-chat-empty").is_none());
    owner.update(&mut visual, |view, cx| {
        view.folder_trust.as_mut().unwrap().dont_trust();
        cx.notify();
    });
    assert!(visual.debug_bounds("agent-chat-untrusted").is_some());
    assert!(visual.debug_bounds("agent-chat-empty").is_none());
}
