use std::{io, path::Path};

use gpui::{Context, EntityInputHandler, Window};
use tempest_agent::{
    event::{AgentEvent, ProposedEdit, ToolKind, ToolStatus, ToolSubject, TurnEnd},
    preset::AgentId,
};

use crate::{
    foundation::Foundation,
    state::{
        agent_chat::{
            store::Store,
            transcript::{CardStatus, Content, RequestStatus, Session, Status},
        },
        agent_chat_scenes::AgentChatScene,
        dock::ToolWindowId,
        git_view::DiffBase,
        settings,
        settings_dialog::Page,
    },
};

const CONVERSATION: &str = "conversation";
const READ_ONLY: &str = "read-only";
const API_REVIEW: &str = "api-review";

pub fn seed_saved_agent_chat_scene(
    directory: &Path,
    root: &Path,
    kind: AgentChatScene,
) -> io::Result<()> {
    match kind {
        AgentChatScene::Conversation => {
            let store = Store::open(directory, root)?;
            let mut session = saved_session(
                AgentId::Claude,
                "How can we share the greeting between Rust and TypeScript?",
                "## Share the greeting\n\n- Keep formatting in one function.\n- Pass a name to `greet`.\n\n```rust\nfn greet(name: &str) -> String {\n    format!(\"Hello, {name}!\")\n}\n```\n\n```ts\nconst greeting = greet(\"World\");\n```",
                vec!["src/lib.rs:L1–L3".into(), "src/main.ts".into()],
            );
            for (id, kind, title, subject, edit) in [
                (
                    "read",
                    ToolKind::Read,
                    "Read",
                    Some(ToolSubject::Path("src/lib.rs".into())),
                    None,
                ),
                ("run", ToolKind::Run, "cargo test", None, None),
                (
                    "edit",
                    ToolKind::Edit,
                    "Edit",
                    None,
                    Some(ProposedEdit {
                        path: "src/lib.rs".into(),
                        old_text: Some("format!(\"Hello!\")\n".into()),
                        new_text: "format!(\"Hello, {name}!\")\n".into(),
                    }),
                ),
            ] {
                session.apply(AgentEvent::ToolCall {
                    id: id.into(),
                    kind,
                    title: title.into(),
                    subject,
                    detail: None,
                    edit,
                });
                session.apply(AgentEvent::ToolUpdate {
                    id: id.into(),
                    status: ToolStatus::Completed,
                    detail: None,
                    edit: None,
                });
            }
            store.save(CONVERSATION, &session, 1, 1)
        }
        AgentChatScene::Sessions => {
            let store = Store::open(directory, root)?;
            let draft = saved_session(
                AgentId::Claude,
                "Review the Rust API",
                "The API takes a name and returns a greeting.",
                vec![],
            );
            store.save(API_REVIEW, &draft, 1, 1)?;
            let examples = saved_session(
                AgentId::Claude,
                "Write examples for the README",
                "Show the greeting with a name and with a blank input.",
                vec!["README.md".into()],
            );
            store.save("readme-examples", &examples, 2, 2)?;
            let mut archived = saved_session(
                AgentId::Gemini,
                "Summarize the TypeScript entry point",
                "The TypeScript entry point exports the greeting formatter.",
                vec![],
            );
            archived.can_load = false;
            store.save(READ_ONLY, &archived, 3, 3)
        }
        _ => Ok(()),
    }
}

fn saved_session(agent: AgentId, prompt: &str, reply: &str, chips: Vec<String>) -> Session {
    let mut session = Session::new(agent);
    session.begin_turn(prompt.into(), chips);
    session.apply(AgentEvent::SessionReady {
        session_id: "sess-fixture-0001".into(),
        can_load: true,
    });
    session.apply(AgentEvent::TextDelta(reply.into()));
    session.apply(AgentEvent::TurnEnd(TurnEnd::EndTurn));
    session
}

impl Foundation {
    pub fn prepare_agent_chat_scene_driver(
        &mut self,
        kind: AgentChatScene,
        bin: &Path,
        cx: &mut Context<Self>,
    ) {
        self.prepare_web_scene_driver();
        self.run_environment = Some(bin.as_os_str().to_owned());
        let mut fixture_settings = serde_json::json!({
            "agents.claude.path": bin.join("claude"),
        });
        if kind == AgentChatScene::Settings {
            fixture_settings["agents.codex.path"] = serde_json::json!(bin.join("codex-acp"));
            fixture_settings["agents.custom.command"] = serde_json::json!("sample-acp");
        }
        self.apply_settings(
            settings::load(&self.settings, Some(&fixture_settings.to_string())),
            cx,
        );
    }

    pub fn advance_agent_chat_scene(
        &mut self,
        kind: AgentChatScene,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if self.trust_dialog_visible() {
            self.answer_folder_trust(kind.requires_folder_trust(), cx);
            return false;
        }
        if self.server_trust() != Some(kind.requires_folder_trust()) || !self.tree_scene_ready(cx) {
            return false;
        }
        if kind != AgentChatScene::Settings && !self.dock.showing(ToolWindowId::AgentChat) {
            self.show_tool_window(ToolWindowId::AgentChat, window, cx);
        }
        let ready = match kind {
            AgentChatScene::Empty if self.agent_launch_config().is_some() => {
                if !self.agent_chat_composer_focused() {
                    self.focus_agent_chat_composer(window, cx);
                }
                true
            }
            AgentChatScene::NotInstalled => self.agent_install_command().is_some(),
            AgentChatScene::Untrusted => self.agent_discovery_scope().is_none(),
            AgentChatScene::Conversation => self.arrange_agent_chat_saved(CONVERSATION, window, cx),
            AgentChatScene::Busy => self.arrange_agent_chat_turn("Update the greeting", window, cx),
            AgentChatScene::Sessions => self.arrange_agent_chat_sessions(window, cx),
            AgentChatScene::PermissionEdit | AgentChatScene::DiffTab => {
                self.arrange_agent_chat_permission(kind, ToolKind::Edit, window, cx)
            }
            AgentChatScene::PermissionCommand => {
                self.arrange_agent_chat_permission(kind, ToolKind::Run, window, cx)
            }
            AgentChatScene::Mention => self.arrange_agent_chat_mention(window, cx),
            AgentChatScene::Settings => self.arrange_agent_settings(window, cx),
            AgentChatScene::Empty => false,
        };
        if ready {
            self.hold_scene_caret(cx);
        }
        ready
    }

    fn arrange_agent_settings(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if self.settings_dialog.is_none() {
            self.open_settings_dialog(Page::Agents, window, cx);
            return false;
        }
        self.settings_sidebar_revealed()
            && (0..tempest_agent::preset::PRESETS.len())
                .all(|index| self.agent_settings_location(index).is_some())
    }

    fn arrange_agent_chat_saved(
        &mut self,
        id: &str,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if self.agent_chat.active.id == id {
            return self.agent_chat.active.conversation.settled();
        }
        if !self.agent_chat.sessions.loading_selection() {
            self.select_agent_chat(id.to_owned(), window, cx);
        }
        false
    }

    fn arrange_agent_chat_sessions(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if self.agent_chat.active.id == READ_ONLY {
            let settled = self.agent_chat.active.conversation.settled()
                && self
                    .agent_chat_status()
                    .is_some_and(|status| status.working == 1);
            if settled && !self.agent_chat_session_menu_open() {
                self.open_agent_chat_session_menu(cx);
                return false;
            }
            return settled;
        }
        if self.agent_chat.sessions.loading_selection()
            || !self.arrange_agent_chat_saved(API_REVIEW, window, cx)
        {
            return false;
        }
        if self.agent_chat.active.needs_continue() {
            self.continue_agent_chat(window, cx);
            return false;
        }
        if self.arrange_agent_chat_turn("Update the greeting", window, cx) {
            self.arrange_agent_chat_saved(READ_ONLY, window, cx);
        }
        false
    }

    fn arrange_agent_chat_turn(
        &mut self,
        prompt: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let active = &self.agent_chat.active;
        if active.conversation.session.status == Status::Working {
            return active.started
                && active.conversation.session.open_tail().is_some()
                && active.conversation.settled();
        }
        self.start_agent_chat_scene_turn(prompt, window, cx);
        false
    }

    fn start_agent_chat_scene_turn(
        &mut self,
        prompt: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.agent_chat.active.conversation.session.status == Status::Idle
            && self.agent_launch_config().is_some()
        {
            self.focus_agent_chat_composer(window, cx);
            self.replace_text_in_range(None, prompt, window, cx);
            self.send_agent_chat_prompt(window, cx);
            self.hold_scene_caret(cx);
        }
    }

    fn arrange_agent_chat_permission(
        &mut self,
        kind: AgentChatScene,
        tool: ToolKind,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        self.start_agent_chat_scene_turn(
            match tool {
                ToolKind::Edit => "Update the greeting for blank names",
                _ => "Run the greeting tests",
            },
            window,
            cx,
        );
        let active = &self.agent_chat.active;
        let session = &active.conversation.session;
        let Some((index, _)) = session.items().iter().enumerate().find(|(_, item)| {
            matches!(item.content, Content::Card {
                kind,
                status: CardStatus::Request(RequestStatus::Pending),
                ..
            } if kind == tool)
        }) else {
            return false;
        };
        if tool == ToolKind::Run {
            return true;
        }
        let row = session.dropped() + index;
        if !matches!(
            active
                .conversation
                .previews
                .get(&row)
                .and_then(|preview| preview.result(0)),
            Some(Ok(_))
        ) {
            return false;
        }
        if kind == AgentChatScene::DiffTab
            && !self
                .documents
                .active()
                .and_then(|doc| doc.diff())
                .is_some_and(|diff| {
                    diff.base
                        == (DiffBase::AgentProposal {
                            session: active.parse_owner,
                            row,
                            edit_index: 0,
                        })
                })
        {
            let id = active.id.clone();
            self.open_agent_proposal(&id, row, 0, window, cx);
            return false;
        }
        true
    }

    fn arrange_agent_chat_mention(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if self.agent_launch_config().is_none() {
            return false;
        }
        if !self.agent_chat_composer_focused() {
            self.focus_agent_chat_composer(window, cx);
        }
        if self.agent_chat.composer.input.text().is_empty() {
            self.replace_text_in_range(None, "@", window, cx);
            self.hold_scene_caret(cx);
        }
        self.agent_chat
            .composer
            .mention
            .as_ref()
            .is_some_and(|mention| mention.popup.state() == crate::state::popup::ListState::Results)
    }
}
