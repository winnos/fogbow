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
        if self.agent_discovery_scope().is_none() {
            return;
        }
        let config = if self.agent_chat.session.is_none() {
            let Some(config) = self.agent_launch_config() else {
                return;
            };
            Some(config)
        } else {
            None
        };
        let panel = &mut self.agent_chat;
        let text = panel.composer.input.text();
        if text.trim().is_empty() || !panel.conversation.begin_turn(text.clone(), Vec::new()) {
            return;
        }
        panel.composer.clear();
        let parts = vec![PromptPart::Text(text)];
        if let Some(session) = &panel.session {
            if !session.prompt(parts) {
                self.agent_chat.session = None;
                self.agent_chat_send_failed(window, cx);
            }
            return;
        }

        let (agent, config) = config.expect("a new session requires a launch configuration");
        self.agent_chat.conversation.session.agent = agent;
        let startup = self.start_agent_chat_session(config, window, cx);
        cx.spawn_in(window, async move |view, cx| {
            let started = startup.await;
            let _ = cx.update(|window, app| {
                let _ = view.update(app, |view, cx| {
                    let panel = &mut view.agent_chat;
                    if panel.conversation.session.status != Status::Working {
                        return;
                    }
                    match started {
                        Ok(session) if session.prompt(parts) => {
                            if panel.stopping {
                                session.interrupt();
                            }
                            panel.session = Some(session);
                        }
                        Ok(_) => view.agent_chat_send_failed(window, cx),
                        Err(error) => view.apply_agent_chat_events(
                            [AgentEvent::TurnEnd(TurnEnd::Error(error.to_string()))],
                            window,
                            cx,
                        ),
                    }
                });
            });
        })
        .detach();
    }

    fn agent_chat_send_failed(&mut self, window: &Window, cx: &mut Context<Self>) {
        self.apply_agent_chat_events(
            [AgentEvent::TurnEnd(TurnEnd::Error(
                "Could not send the prompt to the agent.".into(),
            ))],
            window,
            cx,
        );
    }

    pub(crate) fn stop_agent_chat_turn(&mut self) -> bool {
        let panel = &mut self.agent_chat;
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
        self.agent_chat.events = Some(consume(receive, window, cx));
        async move {
            worker?;
            startup
                .await
                .map_err(|_| io::Error::other("Agent session worker exited"))?
        }
    }
}

pub(crate) fn consume(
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
                        view.apply_agent_chat_events(pending.drain(..), window, cx);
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
