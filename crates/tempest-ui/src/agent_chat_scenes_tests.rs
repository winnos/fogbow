use std::{
    borrow::Cow,
    fs,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};

use gpui::{TestAppContext, VisualTestContext, size};

use crate::{
    foundation::Foundation,
    state::{
        agent_chat_scenes::AgentChatScene,
        scenes::{self, Step},
        theme::Appearance,
    },
    theme_adapter::{ThemeAdapter, length},
    tree::TreeScene,
};

mod fixture {
    use crate as tempest_ui;
    include!("../../tempest/src/agent_fixture.rs");
}

// Record the actual strings sent through GPUI's layout, including canvas text.
struct SceneText {
    home: Option<String>,
    rendered_home: AtomicBool,
    rendered_empty_hint: AtomicBool,
}

impl gpui::PlatformTextSystem for SceneText {
    fn add_fonts(&self, fonts: Vec<Cow<'static, [u8]>>) -> gpui::Result<()> {
        gpui::NoopTextSystem.add_fonts(fonts)
    }

    fn all_font_names(&self) -> Vec<String> {
        gpui::NoopTextSystem.all_font_names()
    }

    fn font_id(&self, font: &gpui::Font) -> gpui::Result<gpui::FontId> {
        gpui::NoopTextSystem.font_id(font)
    }

    fn font_metrics(&self, font: gpui::FontId) -> gpui::FontMetrics {
        gpui::NoopTextSystem.font_metrics(font)
    }

    fn typographic_bounds(
        &self,
        font: gpui::FontId,
        glyph: gpui::GlyphId,
    ) -> gpui::Result<gpui::Bounds<f32>> {
        gpui::NoopTextSystem.typographic_bounds(font, glyph)
    }

    fn advance(&self, font: gpui::FontId, glyph: gpui::GlyphId) -> gpui::Result<gpui::Size<f32>> {
        gpui::NoopTextSystem.advance(font, glyph)
    }

    fn glyph_for_char(&self, font: gpui::FontId, ch: char) -> Option<gpui::GlyphId> {
        gpui::NoopTextSystem.glyph_for_char(font, ch)
    }

    fn glyph_raster_bounds(
        &self,
        params: &gpui::RenderGlyphParams,
    ) -> gpui::Result<gpui::Bounds<gpui::DevicePixels>> {
        gpui::NoopTextSystem.glyph_raster_bounds(params)
    }

    fn rasterize_glyph(
        &self,
        params: &gpui::RenderGlyphParams,
        bounds: gpui::Bounds<gpui::DevicePixels>,
    ) -> gpui::Result<(gpui::Size<gpui::DevicePixels>, Vec<u8>)> {
        gpui::NoopTextSystem.rasterize_glyph(params, bounds)
    }

    fn layout_line(
        &self,
        text: &str,
        size: gpui::Pixels,
        runs: &[gpui::FontRun],
    ) -> gpui::LineLayout {
        if self.home.as_ref().is_some_and(|home| text.contains(home)) {
            self.rendered_home.store(true, Ordering::Relaxed);
        }
        if text == "Ask about the current file · type @ to add files" {
            self.rendered_empty_hint.store(true, Ordering::Relaxed);
        }
        gpui::NoopTextSystem.layout_line(text, size, runs)
    }

    fn recommended_rendering_mode(
        &self,
        font: gpui::FontId,
        size: gpui::Pixels,
    ) -> gpui::TextRenderingMode {
        gpui::NoopTextSystem.recommended_rendering_mode(font, size)
    }
}

fn scene(
    name: &str,
    kind: AgentChatScene,
    appearance: Appearance,
    selectors: &[&'static str],
) -> bool {
    assert_eq!(
        scenes::find(name).unwrap().steps,
        [Step::ShowShell, Step::MainTree, Step::AgentChat(kind)]
    );
    let text = Arc::new(SceneText {
        home: std::env::var("HOME").ok().filter(|home| !home.is_empty()),
        rendered_home: AtomicBool::new(false),
        rendered_empty_hint: AtomicBool::new(false),
    });
    let mut cx =
        TestAppContext::build_with_text_system(gpui::TestDispatcher::new(0), None, text.clone());
    cx.executor().allow_parking();
    let temporary = tempfile::tempdir().unwrap();
    let root = temporary.path().join("agent-chat-sample");
    fs::create_dir_all(root.join("src/session")).unwrap();
    fs::write(
        root.join("src/session/store.ts"),
        include_str!("../../../fixtures/agent-chat-sample/src/session/store.ts"),
    )
    .unwrap();
    fs::write(
        root.join("src/lib.rs"),
        include_str!("../../../fixtures/agent-chat-sample/src/lib.rs"),
    )
    .unwrap();
    let support = temporary.path().join("support");
    fs::create_dir(&support).unwrap();
    let bin = fixture::stage(&support, &root, kind).unwrap();
    cx.update(|app| {
        gpui_component::init(app);
        app.set_global(ThemeAdapter::new(appearance));
        crate::theme_adapter::register_fonts(app);
    });
    let window = cx.add_window(|window, cx| {
        let mut view = Foundation::new(window, cx);
        view.config_directory = Some(support.clone());
        view.open_project(root.clone(), cx);
        view.prepare_agent_chat_scene_driver(kind, &bin, cx);
        view.begin_folder_trust(support, cx);
        view.show_shell(cx);
        view.arrange_tree(TreeScene::Main, cx);
        view
    });
    let owner = window.root(&mut cx).unwrap();
    let mut visual = VisualTestContext::from_window(window.into(), &cx);
    visual.simulate_resize(size(length(1440.), length(900.)));
    crate::run_tests::wait(&mut cx, |_| {
        visual.update(|window, cx| {
            window.simulate_next_frame(cx);
            owner.update(cx, |view, cx| {
                view.advance_agent_chat_scene(kind, window, cx)
            })
        }) && selectors
            .iter()
            .all(|selector| visual.debug_bounds(selector).is_some())
    });
    owner.read_with(&visual, |view, cx| {
        assert_eq!(view.server_trust(), Some(kind.requires_folder_trust()));
        assert!(view.scene_caret_held());
        if kind == AgentChatScene::Settings {
            use crate::state::{
                agent_chat::settings::{AgentChoice, Mode},
                settings_dialog::Page,
            };
            use tempest_agent::discovery::Located;
            assert_eq!(view.settings_dialog.as_ref().unwrap().page, Page::Agents);
            assert_eq!(view.settings.agents_default, AgentChoice::Claude);
            assert_eq!(view.settings.agents_claude_mode, Mode::Ask);
            for (index, executable) in [(0, "claude"), (2, "codex-acp"), (3, "sample-acp")] {
                assert_eq!(
                    view.agent_settings_location(index),
                    Some(&Located::Executable(bin.join(executable)))
                );
            }
            assert!(matches!(
                view.agent_settings_location(1),
                Some(Located::NotInstalled(Some(_)))
            ));
        }
        if kind == AgentChatScene::Untrusted {
            assert!(!view.agent_discovery_requested());
        } else if kind == AgentChatScene::Empty {
            assert!(view.agent_chat_composer_focused());
            let (_, config) = view.agent_launch_config().unwrap();
            assert_eq!(config.executable, bin.join("claude"));
            assert_eq!(config.path, bin.as_os_str());
        } else if kind == AgentChatScene::Conversation {
            assert_eq!(view.agent_chat.active.id, "conversation");
        } else if matches!(kind, AgentChatScene::Busy | AgentChatScene::Sessions) {
            let status = view.agent_chat_status().unwrap();
            assert_eq!(status.working, 1);
            let adapter = cx.global::<ThemeAdapter>();
            assert_eq!(
                status.tint(adapter),
                crate::theme_adapter::color(adapter.theme.color.status_busy)
            );
            if kind == AgentChatScene::Sessions {
                let ids = view.agent_chat.sessions.menu_ids.as_ref().unwrap();
                let rows = &view.menu.as_ref().unwrap().state.levels[0].rows;
                for id in ["api-review", "readme-examples", "read-only"] {
                    let index = ids.iter().position(|entry| entry == id).unwrap();
                    if id == "api-review" {
                        assert!(rows[index].title().starts_with("Working · "));
                    } else if id == "read-only" {
                        assert!(rows[index].checked);
                        assert!(rows[index].title().starts_with("Read-only · "));
                    }
                }
                assert_eq!(
                    view.agent_chat.active.conversation.session.status,
                    crate::state::agent_chat::transcript::Status::ReadOnly
                );
            }
        }
    });
    let pid = fs::read_to_string(bin.join("claude.pid")).ok();
    assert_eq!(
        pid.is_some(),
        matches!(
            kind,
            AgentChatScene::Busy
                | AgentChatScene::Sessions
                | AgentChatScene::PermissionEdit
                | AgentChatScene::PermissionCommand
                | AgentChatScene::DiffTab
        )
    );
    if matches!(
        kind,
        AgentChatScene::PermissionEdit | AgentChatScene::DiffTab
    ) {
        assert_eq!(
            fs::read_to_string(root.join("src/lib.rs")).unwrap(),
            include_str!("../../../fixtures/agent-chat-sample/src/lib.rs")
        );
    }
    if kind == AgentChatScene::Mention {
        let menu = visual.debug_bounds("agent-chat-mentions").unwrap();
        let composer = visual.debug_bounds("agent-chat-composer").unwrap();
        assert!(menu.bottom() <= composer.top());
    }
    visual.run_until_parked();
    assert!(
        !text.rendered_home.load(Ordering::Relaxed),
        "{name} rendered a home-directory path"
    );
    let frames = visual.update(|window, _| {
        window
            .frame_duration_snapshot()
            .draw_duration_histogram
            .len()
    });
    assert!(frames > 0);
    visual.executor().advance_clock(Duration::from_secs(2));
    visual.run_until_parked();
    assert_eq!(
        visual.update(|window, _| window
            .frame_duration_snapshot()
            .draw_duration_histogram
            .len()),
        frames
    );
    assert_eq!(
        visual.update(|window, cx| window.simulate_next_frame(cx)),
        0,
        "{name} scheduled another frame"
    );
    let exits = owner.update(&mut visual, |view, _| view.shutdown_agent_chats());
    futures::executor::block_on(futures::future::join_all(exits));
    cx.quit();
    text.rendered_empty_hint.load(Ordering::Relaxed)
}

#[test]
fn empty_scene_reaches_idle() {
    for appearance in [Appearance::Dark, Appearance::Light] {
        scene(
            "agent-chat-empty",
            AgentChatScene::Empty,
            appearance,
            &["agent-chat-empty", "agent-chat-composer"],
        );
    }
}

#[test]
fn empty_scene_renders_the_file_mention_hint() {
    for appearance in [Appearance::Dark, Appearance::Light] {
        assert!(scene(
            "agent-chat-empty",
            AgentChatScene::Empty,
            appearance,
            &["agent-chat-empty"],
        ));
    }
}

#[test]
fn not_installed_scene_reaches_idle() {
    for appearance in [Appearance::Dark, Appearance::Light] {
        scene(
            "agent-chat-not-installed",
            AgentChatScene::NotInstalled,
            appearance,
            &[
                "agent-chat-not-installed",
                "agent-chat-install-command",
                "agent-chat-copy-install",
            ],
        );
    }
}

#[test]
fn untrusted_scene_reaches_idle_without_starting_an_agent() {
    for appearance in [Appearance::Dark, Appearance::Light] {
        scene(
            "agent-chat-untrusted",
            AgentChatScene::Untrusted,
            appearance,
            &["agent-chat-untrusted"],
        );
    }
}

#[test]
fn conversation_scene_reaches_idle() {
    for appearance in [Appearance::Dark, Appearance::Light] {
        scene(
            "agent-chat-conversation",
            AgentChatScene::Conversation,
            appearance,
            &[
                "agent-chat-session-picker",
                "agent-chat-list",
                "agent-chat-continue",
            ],
        );
    }
}

#[test]
fn busy_scene_reaches_idle_with_the_busy_status_item() {
    for appearance in [Appearance::Dark, Appearance::Light] {
        scene(
            "agent-chat-busy",
            AgentChatScene::Busy,
            appearance,
            &[
                "agent-chat-row-1",
                "agent-chat-working",
                "agent-chat-stop",
                "status-item-agent-chat",
            ],
        );
    }
}

#[test]
fn sessions_scene_reaches_idle_with_a_running_and_read_only_session() {
    for appearance in [Appearance::Dark, Appearance::Light] {
        scene(
            "agent-chat-sessions",
            AgentChatScene::Sessions,
            appearance,
            &["menu-row-0-0", "menu-row-0-1", "menu-row-0-2"],
        );
    }
}

#[test]
fn edit_permission_scene_reaches_idle_with_the_file_unchanged() {
    for appearance in [Appearance::Dark, Appearance::Light] {
        scene(
            "agent-chat-permission-edit",
            AgentChatScene::PermissionEdit,
            appearance,
            &[
                "agent-chat-card-diff-1",
                "agent-chat-accept-1",
                "agent-chat-reject-1",
                "agent-chat-open-diff-1",
            ],
        );
    }
}

#[test]
fn command_permission_scene_reaches_idle_with_the_request_held() {
    for appearance in [Appearance::Dark, Appearance::Light] {
        scene(
            "agent-chat-permission-command",
            AgentChatScene::PermissionCommand,
            appearance,
            &[
                "agent-chat-card-pending-1",
                "agent-chat-allow-1",
                "agent-chat-reject-1",
            ],
        );
    }
}

#[test]
fn diff_tab_scene_reaches_idle_with_the_proposal_open() {
    for appearance in [Appearance::Dark, Appearance::Light] {
        scene(
            "agent-chat-diff-tab",
            AgentChatScene::DiffTab,
            appearance,
            &[
                "diff-viewport",
                "agent-chat-diff-accept-1",
                "agent-chat-diff-reject-1",
            ],
        );
    }
}

#[test]
fn mention_scene_reaches_idle_with_project_files_above_the_composer() {
    for appearance in [Appearance::Dark, Appearance::Light] {
        scene(
            "agent-chat-mention",
            AgentChatScene::Mention,
            appearance,
            &[
                "agent-chat-mentions",
                "agent-chat-mention-src/lib.rs",
                "agent-chat-composer",
            ],
        );
    }
}

#[test]
fn agents_settings_scene_reaches_idle_with_the_staged_presets() {
    for appearance in [Appearance::Dark, Appearance::Light] {
        scene(
            "agent-settings",
            AgentChatScene::Settings,
            appearance,
            &[
                "settings-agents-page",
                "settings-agents",
                "settings-agents-default-claude",
                "settings-agents-claude-status",
                "settings-agents-gemini-copy",
                "settings-agents-codex-status",
                "settings-agents-custom-status",
                "agents.claude.path",
                "settings-agents-claude-ask",
            ],
        );
    }
}
