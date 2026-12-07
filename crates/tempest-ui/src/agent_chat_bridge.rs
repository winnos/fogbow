//! Keep the agent's runtime and event stream alive independently of the dock.

use std::{io, thread};

use gpui::{Context, Task, Window};
use tempest_agent::{
    event::AgentEvent,
    process::SpawnError,
    session::{self, Config, Session},
};
use tokio::sync::{mpsc, oneshot};

use crate::foundation::Foundation;

impl Foundation {
    #[allow(
        dead_code,
        reason = "The composer launches the agent on its first prompt"
    )]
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
