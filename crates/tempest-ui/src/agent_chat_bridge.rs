//! Keep the agent's runtime and event stream alive independently of the dock.

use std::{io, thread};

use gpui::{Context, Task, Window};
use tempest_agent::{
    event::{AgentEvent, PromptPart, TurnEnd},
    process::SpawnError,
    session::{self, Config, Session},
};
use tokio::sync::{mpsc, oneshot};

use crate::{foundation::Foundation, state::agent_chat::transcript::Status};

impl Foundation {
    pub(crate) fn send_agent_chat_prompt(&mut self, window: &Window, cx: &mut Context<Self>) {
        if self.agent_discovery_scope().is_none()
            || self.agent_chat.sessions.loading_selection()
            || self.agent_chat.active.starting
            || self.agent_chat.active.needs_continue()
        {
            return;
        }
        let config = if self.agent_chat.active.session.is_none() {
            let Some(config) = self.agent_launch_config() else {
                return;
            };
            Some(config)
        } else {
            None
        };
        let panel = &mut self.agent_chat;
        let text = panel.composer.input.text();
        if text.trim().is_empty()
            || !panel
                .active
                .conversation
                .begin_turn(text.clone(), Vec::new())
        {
            return;
        }
        if let Some((agent, _)) = &config {
            panel.active.conversation.session.agent = *agent;
        }
        panel.composer.clear();
        self.remember_active_agent_chat();
        let parts = vec![PromptPart::Text(text)];
        let id = self.agent_chat.active.id.clone();
        if let Some(session) = &self.agent_chat.active.session {
            if !session.prompt(parts) {
                self.agent_chat.active.session = None;
                self.agent_chat_send_failed(&id, window, cx);
            }
            return;
        }
        let (_, config) = config.expect("a new session requires a launch configuration");
        self.launch_agent_chat(config, Some(parts), window, cx);
    }

    pub(crate) fn continue_agent_chat(&mut self, window: &Window, cx: &mut Context<Self>) {
        if !self.agent_chat.active.needs_continue() {
            return;
        }
        let Some((_, mut config)) = self.agent_launch_config() else {
            return;
        };
        config.resume = self
            .agent_chat
            .active
            .conversation
            .session
            .agent_session_id
            .clone();
        self.launch_agent_chat(config, None, window, cx);
    }

    fn launch_agent_chat(
        &mut self,
        config: Config,
        parts: Option<Vec<PromptPart>>,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        let id = self.agent_chat.active.id.clone();
        let resuming = config.resume.is_some();
        self.agent_chat.active.starting = true;
        if resuming {
            self.agent_chat.active.conversation.session.status = Status::Idle;
        }
        let startup = self.start_agent_chat_session(config, window, cx);
        cx.spawn_in(window, async move |view, cx| {
            let started = startup.await;
            let _ = view.update_in(cx, |view, window, cx| {
                let Some(chat) = view.agent_chat.chat_mut(&id) else {
                    return;
                };
                chat.starting = false;
                if matches!(
                    chat.conversation.session.status,
                    Status::Exited | Status::ReadOnly
                ) {
                    return;
                }
                match started {
                    Ok(session) => {
                        if parts.is_some_and(|parts| !session.prompt(parts)) {
                            view.agent_chat_send_failed(&id, window, cx);
                        } else {
                            if chat.stopping {
                                session.interrupt();
                            }
                            chat.session = Some(session);
                        }
                    }
                    Err(error) => {
                        let event = if resuming {
                            AgentEvent::ResumeFailed(error.to_string())
                        } else {
                            AgentEvent::TurnEnd(TurnEnd::Error(error.to_string()))
                        };
                        view.apply_agent_chat_events_for(&id, [event], window, cx);
                    }
                }
                view.request_agent_chat_frame(window, cx);
            });
        })
        .detach();
    }

    fn agent_chat_send_failed(&mut self, id: &str, window: &Window, cx: &mut Context<Self>) {
        self.apply_agent_chat_events_for(
            id,
            [AgentEvent::TurnEnd(TurnEnd::Error(
                "Could not send the prompt to the agent.".into(),
            ))],
            window,
            cx,
        );
    }

    pub(crate) fn stop_agent_chat_turn(&mut self) -> bool {
        let panel = &mut self.agent_chat.active;
        if panel.conversation.session.status != Status::Working {
            return false;
        }
        if !panel.stopping {
            panel.stopping = true;
            if let Some(session) = &panel.session {
                session.interrupt();
            }
        }
        true
    }

    pub(crate) fn start_agent_chat_session(
        &mut self,
        config: Config,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> impl Future<Output = Result<Session, SpawnError>> + use<> {
        let (started, startup) = oneshot::channel();
        let (send, receive) = mpsc::unbounded_channel();
        let worker = thread::Builder::new()
            .name("agent-chat".into())
            .spawn(move || {
                let runtime = match tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build()
                {
                    Ok(runtime) => runtime,
                    Err(error) => {
                        let _ = started.send(Err(error.into()));
                        return;
                    }
                };
                runtime.block_on(async move {
                    match session::start(config) {
                        Ok((session, mut events)) => {
                            if let Err(Ok(session)) = started.send(Ok(session)) {
                                session.shutdown_now().await;
                                return;
                            }
                            while let Some(event) = events.recv().await {
                                // Keep driving shutdown even if the view has dropped its receiver.
                                let _ = send.send(event);
                            }
                        }
                        Err(error) => {
                            let _ = started.send(Err(error));
                        }
                    }
                });
            });
        let chat = &mut self.agent_chat.active;
        chat.events = Some(consume(chat.id.clone(), receive, window, cx));
        async move {
            worker?;
            startup
                .await
                .map_err(|_| io::Error::other("Agent session worker exited"))?
        }
    }
}

pub(crate) fn consume(
    id: String,
    mut events: mpsc::UnboundedReceiver<AgentEvent>,
    window: &Window,
    cx: &Context<Foundation>,
) -> Task<()> {
    cx.spawn_in(window, async move |view, cx| {
        let mut pending = Vec::new();
        while let Some(first) = events.recv().await {
            pending.push(first);
            // Take the available burst. Events arriving during application wake
            // this same task and share the pending redraw.
            for _ in 0..events.len() {
                if let Ok(event) = events.try_recv() {
                    pending.push(event);
                }
            }
            if !cx
                .update(|window, app| {
                    view.update(app, |view, cx| {
                        view.apply_agent_chat_events_for(&id, pending.drain(..), window, cx);
                    })
                    .is_ok()
                })
                .unwrap_or(false)
            {
                break;
            }
        }
    })
}
