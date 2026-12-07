//! Shell sessions and PTY delivery for the Terminal dock panel.
use crate::{
    actions,
    dock_panels::header_control,
    foundation::Foundation,
    grid::Grid,
    project_switch::{Shutdown, bounded_exit},
    run_panel::run_url_label,
    state::{
        actions::{ActionContext, ActionId},
        dock::ToolWindowId,
        inspector_offer::{InspectorOffer, Matcher},
        label,
        terminal::{self, Chunk, Emulator, Stream, paste_bytes},
    },
    terminal_input::{GridInput, MarkedText},
    theme_adapter::{TerminalPalette, ThemeAdapter, color, length, resolve_terminal_display_reply},
};
use alacritty_terminal::event::WindowSize;
use futures::{
    FutureExt, StreamExt,
    channel::{mpsc, oneshot},
    future::BoxFuture,
};
use gpui::{prelude::*, *};
use std::{
    ffi::{CString, OsStr, OsString},
    io,
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
        mpsc as thread_channel,
    },
    thread,
    time::Duration,
};
use tempest_process::{ExitStatus, ProcessError, Spec, pty};

const INITIAL_SIZE: pty::Size = pty::Size { rows: 24, cols: 80 };
const WRITE_CHUNK: usize = 64 * 1024;

#[derive(Clone)]
pub(crate) struct Environment {
    pub(crate) shell: PathBuf,
    pub(crate) args: Vec<OsString>,
    pub(crate) env: Vec<(OsString, OsString)>,
}

impl Default for Environment {
    fn default() -> Self {
        Self::from_app(|name| std::env::var_os(name), system_locale())
    }
}

impl Environment {
    pub(crate) fn from_app(var: impl Fn(&str) -> Option<OsString>, locale: Option<String>) -> Self {
        let shell = var("SHELL")
            .filter(|path| !path.is_empty())
            .map_or_else(|| PathBuf::from("/bin/zsh"), PathBuf::from);
        let mut env = vec![
            ("TERM".into(), "xterm-256color".into()),
            ("COLORTERM".into(), "truecolor".into()),
            ("TERM_PROGRAM".into(), "Tempest".into()),
        ];
        if ["LC_ALL", "LC_CTYPE", "LANG"]
            .into_iter()
            .all(|name| var(name).is_none_or(|value| value.is_empty()))
        {
            let locale = locale
                .and_then(|name| {
                    let identifier = name.split('@').next()?;
                    let locale = CString::new(format!("{identifier}.UTF-8")).ok()?;
                    let handle = unsafe {
                        libc::newlocale(libc::LC_CTYPE_MASK, locale.as_ptr(), std::ptr::null_mut())
                    };
                    if handle.is_null() {
                        return None;
                    }
                    unsafe { libc::freelocale(handle) };
                    locale.into_string().ok()
                })
                .unwrap_or_else(|| "en_US.UTF-8".into());
            env.push(("LANG".into(), locale.clone().into()));
            env.push(("LC_CTYPE".into(), locale.into()));
        }
        Self {
            shell,
            args: vec!["-i".into(), "-l".into()],
            env,
        }
    }

    fn spec(&self, root: &Path) -> Spec {
        Spec {
            program: self.shell.clone(),
            args: self.args.clone(),
            cwd: root.to_owned(),
            env: self.env.clone(),
            env_remove: [
                "TERM_PROGRAM_VERSION",
                "TERM_SESSION_ID",
                "LC_TERMINAL",
                "LC_TERMINAL_VERSION",
                "ITERM_SESSION_ID",
                "ITERM_PROFILE",
            ]
            .map(OsString::from)
            .into(),
        }
    }
}

fn system_locale() -> Option<String> {
    #[cfg(target_os = "macos")]
    return Some(
        objc2_foundation::NSLocale::currentLocale()
            .localeIdentifier()
            .to_string(),
    );
    #[cfg(not(target_os = "macos"))]
    None
}

struct Process {
    handle: pty::Handle,
    killed: Arc<AtomicBool>,
    exited: Arc<AtomicBool>,
    exit: Option<oneshot::Receiver<()>>,
    display: Arc<Mutex<(TerminalPalette, WindowSize)>>,
    title: Arc<Mutex<Option<String>>>,
}

impl Process {
    fn kill(&self) {
        if !self.killed.swap(true, Ordering::AcqRel) {
            self.handle.kill();
        }
    }
}

impl Drop for Process {
    fn drop(&mut self) {
        self.kill();
    }
}

#[derive(Default)]
struct OfferState {
    matcher: Matcher,
    offer: Option<InspectorOffer>,
    foreground_group: Option<libc::pid_t>,
    shell_group: Option<libc::pid_t>,
    dismissed: bool,
}

impl OfferState {
    fn visible(&self) -> Option<&InspectorOffer> {
        self.offer.as_ref().filter(|_| !self.dismissed)
    }

    fn clear(&mut self) -> bool {
        self.foreground_group = None;
        self.offer.take().is_some()
    }

    fn feed(&mut self, bytes: &[u8], foreground: impl FnOnce() -> Option<libc::pid_t>) -> bool {
        let banner = self.matcher.feed(bytes);
        if self.offer.is_none() && banner.is_none() {
            return false;
        }
        let group = foreground();
        // Background inspectors can print while the shell owns the foreground.
        let expired = self
            .foreground_group
            .zip(group)
            .is_some_and(|(previous, current)| {
                previous != current && Some(previous) != self.shell_group
            });
        if expired {
            self.clear();
        }
        let Some(offer) = banner else {
            return expired;
        };
        let changed = self.visible() != Some(&offer);
        self.offer = Some(offer);
        self.foreground_group = group;
        self.dismissed = false;
        changed
    }

    fn pty_chunk(
        &mut self,
        event: pty::Event,
        foreground: impl FnOnce() -> Option<libc::pid_t>,
    ) -> (Chunk<ExitStatus>, bool) {
        match event {
            pty::Event::Output(bytes) => {
                let offer_changed = self.feed(&bytes, foreground);
                (Chunk::Output(Stream::Pty, bytes), offer_changed)
            }
            pty::Event::Exited(status) => {
                let offer_changed = self.clear();
                (Chunk::Exited(status), offer_changed)
            }
        }
    }
}

pub(crate) struct Session {
    pub(crate) grid: Arc<Grid>,
    pub(crate) marked: Option<MarkedText>,
    pub(crate) input: Option<thread_channel::Sender<Input>>,
    title: String,
    process: Option<Process>,
    offer: Arc<Mutex<OfferState>>,
}

impl Session {
    pub(crate) fn live_group(&self) -> Option<libc::pid_t> {
        let process = self.process.as_ref()?;
        (!process.exited.load(Ordering::Acquire)).then(|| process.handle.child_group())
    }

    pub(crate) fn scene(title: &str, emulator: Emulator) -> Self {
        Self::scene_with_output(title, emulator, &[])
    }

    pub(crate) fn scene_with_output(title: &str, mut emulator: Emulator, bytes: &[u8]) -> Self {
        let mut offer = OfferState::default();
        if !bytes.is_empty() {
            offer.feed(bytes, || None);
            emulator.feed_scene_once(bytes);
        }
        Self {
            grid: Grid::new(emulator),
            marked: None,
            input: None,
            title: title.into(),
            process: None,
            offer: Arc::new(Mutex::new(offer)),
        }
    }

    #[cfg(test)]
    pub(crate) fn set_shell_group(&self, group: libc::pid_t) {
        self.offer.lock().unwrap().shell_group = Some(group);
    }

    #[cfg(test)]
    pub(crate) fn inject_pty_event(&self, event: pty::Event) -> bool {
        self.inject_pty_event_with_foreground(event, || None)
    }

    #[cfg(test)]
    pub(crate) fn inject_pty_event_with_foreground(
        &self,
        event: pty::Event,
        foreground: impl FnOnce() -> Option<libc::pid_t>,
    ) -> bool {
        let (_, offer_changed) = self.offer.lock().unwrap().pty_chunk(event, foreground);
        offer_changed
    }

    fn stop(mut self) -> Option<BoxFuture<'static, ()>> {
        let process = self.process.as_mut()?;
        process.kill();
        process.exit.take().map(|exit| {
            async {
                let _ = exit.await;
            }
            .boxed()
        })
    }

    fn title(&self) -> String {
        self.process
            .as_ref()
            .and_then(|process| process.title.lock().unwrap().clone())
            .filter(|title| !title.is_empty())
            .unwrap_or_else(|| self.title.clone())
    }

    pub(crate) fn write(&self, bytes: Vec<u8>) {
        if !bytes.is_empty()
            && let Some(input) = &self.input
        {
            let _ = input.send(Input::Bytes(bytes));
        }
    }

    pub(crate) fn paste(&self, text: &str) {
        let bracketed = self.grid.emulator.lock().bracketed_paste();
        self.write(paste_bytes(text, bracketed));
    }
}

pub(crate) enum Input {
    Bytes(Vec<u8>),
    Exited,
}

#[derive(Default)]
pub(crate) struct TerminalPanel {
    pub(crate) sessions: Vec<Session>,
    pub(crate) active: usize,
    closed: Vec<Shutdown>,
    error: Option<String>,
    sequence: usize,
}

impl TerminalPanel {
    pub(crate) fn live(&self) -> impl Iterator<Item = (String, libc::pid_t)> + '_ {
        self.sessions
            .iter()
            .filter_map(|session| session.live_group().map(|pid| (session.title(), pid)))
    }

    fn start(
        &mut self,
        env: &Environment,
        root: &Path,
        cx: &mut Context<Self>,
    ) -> Result<(), ProcessError> {
        let session = pty::spawn(&env.spec(root), INITIAL_SIZE)?;
        let emulator = Emulator::new(INITIAL_SIZE.rows.into(), INITIAL_SIZE.cols.into(), false);
        let title = emulator.title();
        let grid = Grid::new(emulator);
        let handle = session.handle();
        let killed = Arc::new(AtomicBool::new(false));
        let exited = Arc::new(AtomicBool::new(false));
        let display = Arc::new(Mutex::new((
            TerminalPalette::new(&cx.global::<ThemeAdapter>().theme.color),
            WindowSize {
                num_lines: INITIAL_SIZE.rows,
                num_cols: INITIAL_SIZE.cols,
                cell_width: 0,
                cell_height: 0,
            },
        )));
        let (wake, mut wakes) = mpsc::unbounded();
        let (exit_sender, exit) = oneshot::channel();
        let (input, writes) = thread_channel::channel();
        let writer = handle.clone();
        thread::spawn(move || write_input(writes, |chunk| writer.write(chunk)));
        let replies = input.clone();
        let drain_grid = grid.clone();
        let drain_display = display.clone();
        let drain_killed = killed.clone();
        let drain_exited = exited.clone();
        let drain_handle = handle.clone();
        let offer = Arc::new(Mutex::new(OfferState {
            shell_group: Some(handle.child_group()),
            ..OfferState::default()
        }));
        let drain_offer = offer.clone();
        thread::spawn(move || {
            terminal::drain(
                |receive| loop {
                    match receive.read(session.events())? {
                        pty::Event::Output(_) if drain_killed.load(Ordering::Acquire) => {}
                        event => {
                            let (chunk, offer_changed) = drain_offer
                                .lock()
                                .unwrap()
                                .pty_chunk(event, || drain_handle.foreground_group());
                            // An inactive grid may stay dirty until the user opens it.
                            if offer_changed {
                                let _ = wake.unbounded_send(());
                            }
                            return Ok(chunk);
                        }
                    }
                },
                &drain_grid.emulator,
                &drain_grid.dirty,
                || {
                    let _ = wake.unbounded_send(());
                },
                |reply| {
                    let (palette, metrics) = *drain_display.lock().unwrap();
                    if let Some(text) = resolve_terminal_display_reply(reply, &palette, metrics) {
                        let _ = replies.send(Input::Bytes(text.into_bytes()));
                    }
                },
                |_| {},
            );
            drain_offer.lock().unwrap().clear();
            drain_exited.store(true, Ordering::Release);
            let _ = exit_sender.send(());
            let _ = wake.unbounded_send(());
            let _ = replies.send(Input::Exited);
        });
        cx.spawn(async move |panel, cx| {
            while wakes.next().await.is_some() {
                if panel.update(cx, |_, cx| cx.notify()).is_err() {
                    break;
                }
            }
        })
        .detach();

        let shell = env.shell.file_name().unwrap_or(OsStr::new("shell"));
        let title_text = label::single_line(&shell.to_string_lossy());
        self.sequence += 1;
        let title_text = if self.sequence > 1 {
            format!("{title_text} {}", self.sequence)
        } else {
            title_text
        };
        self.sessions.push(Session {
            grid,
            marked: None,
            input: Some(input),
            title: title_text,
            process: Some(Process {
                handle,
                killed,
                exited,
                exit: Some(exit),
                display,
                title,
            }),
            offer,
        });
        self.active = self.sessions.len() - 1;
        Ok(())
    }

    pub(crate) fn close(&mut self, tab: usize, cx: &mut Context<Self>) {
        if tab >= self.sessions.len() {
            return;
        }
        if let Some(exit) = self.sessions.remove(tab).stop() {
            self.closed.retain(|exit| exit.peek().is_none());
            let exit = bounded_exit(exit);
            cx.background_spawn(exit.clone()).detach();
            self.closed.push(exit);
        }
        if tab < self.active || self.active == self.sessions.len() {
            self.active = self.active.saturating_sub(1);
        }
        cx.notify();
    }

    fn kill_all(&mut self) -> Vec<BoxFuture<'static, ()>> {
        self.active = 0;
        self.closed
            .drain(..)
            .map(FutureExt::boxed)
            .chain(self.sessions.drain(..).filter_map(Session::stop))
            .collect()
    }
}

pub(crate) fn write_input(
    writes: thread_channel::Receiver<Input>,
    mut write: impl FnMut(&[u8]) -> io::Result<()>,
) {
    while let Ok(Input::Bytes(bytes)) = writes.recv() {
        if write_chunks(&bytes, &mut write).is_err() {
            break;
        }
    }
}

fn write_chunks(bytes: &[u8], mut write: impl FnMut(&[u8]) -> io::Result<()>) -> io::Result<()> {
    for chunk in bytes.chunks(WRITE_CHUNK) {
        loop {
            match write(chunk) {
                Ok(()) => break,
                Err(error) if error.kind() == io::ErrorKind::WouldBlock => {
                    thread::sleep(Duration::from_millis(2));
                }
                Err(error) => return Err(error),
            }
        }
    }
    Ok(())
}

impl Foundation {
    fn active_terminal<'a>(&self, cx: &'a App) -> Option<&'a Session> {
        let panel = self.terminal.as_ref()?.read(cx);
        panel.sessions.get(panel.active)
    }

    pub(crate) fn terminal_action_context(&self, context: &mut ActionContext, cx: &App) {
        if self.terminal_focused()
            && let Some(session) = self.active_terminal(cx)
        {
            context.terminal_focused = true;
            context.terminal_has_selection = session.grid.emulator.lock().has_selection();
        }
    }

    pub(crate) fn register_terminal_actions(
        &self,
        el: Stateful<Div>,
        context: &ActionContext,
        cx: &Context<Self>,
    ) -> Stateful<Div> {
        el.when(
            self.project_root.is_some()
                && !self.project_switch_waiting
                && !self.quit_started
                && ActionId::NewTerminalSession.spec().enabled(context, true),
            |el| {
                el.on_action(
                    cx.listener(|this, _: &actions::NewTerminalSession, window, cx| {
                        if !this.terminal_focused() {
                            this.toggle_tool_window(ToolWindowId::Terminal, window, cx);
                        }
                        this.new_shell_session(window, cx);
                    }),
                )
            },
        )
        .when(
            ActionId::CloseTerminalSession.spec().enabled(context, true),
            |el| {
                el.on_action(
                    cx.listener(|this, _: &actions::CloseTerminalSession, window, cx| {
                        let Some(tab) = this.terminal.as_ref().map(|panel| panel.read(cx).active)
                        else {
                            return;
                        };
                        this.close_terminal_session(tab, window, cx);
                    }),
                )
                .on_action(cx.listener(|this, _: &actions::ClearTerminal, window, cx| {
                    let Some(panel) = &this.terminal else { return };
                    panel.update(cx, |panel, cx| {
                        if panel.finish_mark(false, cx) {
                            window.notify_text_input_changed(&this.focus_handle);
                        }
                        if let Some(session) = panel.sessions.get(panel.active) {
                            session.grid.emulator.lock().clear();
                            cx.notify();
                        }
                    });
                }))
                .on_action(cx.listener(|this, _: &actions::TerminalPaste, window, cx| {
                    crate::clipboard_history::sync(cx);
                    if let Some(text) = cx.read_from_clipboard().and_then(|item| item.text()) {
                        this.paste_terminal(&text, window, cx);
                    }
                }))
                .on_action(cx.listener(
                    |this, _: &actions::TerminalSelectAll, _, cx| {
                        if let Some(session) = this.active_terminal(cx) {
                            session.grid.emulator.lock().select_all();
                            cx.notify();
                        }
                    },
                ))
            },
        )
        .when(ActionId::TerminalCopy.spec().enabled(context, true), |el| {
            el.on_action(cx.listener(|this, _: &actions::TerminalCopy, _, cx| {
                let text = this
                    .active_terminal(cx)
                    .and_then(|session| session.grid.emulator.lock().selected_text());
                if let Some(text) = text {
                    crate::clipboard_history::write(ClipboardItem::new_string(text), cx);
                }
            }))
        })
        .when(ActionId::NextDockTab.spec().enabled(context, true), |el| {
            el.on_action(cx.listener(|this, _: &actions::NextDockTab, window, cx| {
                this.cycle_dock_tab(true, window, cx);
            }))
            .on_action(cx.listener(
                |this, _: &actions::PreviousDockTab, window, cx| {
                    this.cycle_dock_tab(false, window, cx);
                },
            ))
        })
    }

    fn paste_terminal(&self, text: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.commit_terminal_mark(window, cx);
        if let Some(session) = self.active_terminal(cx) {
            session.paste(text);
        }
    }

    fn cycle_dock_tab(&mut self, next: bool, window: &mut Window, cx: &mut Context<Self>) {
        if self.tool_window_focused(ToolWindowId::Run) {
            self.cycle_run_tab(next, cx);
        }
        if self.tool_window_focused(ToolWindowId::Terminal)
            && let Some(panel) = &self.terminal
        {
            let panel = panel.read(cx);
            let count = panel.sessions.len();
            if count > 1 {
                let index = if next {
                    (panel.active + 1) % count
                } else {
                    (panel.active + count - 1) % count
                };
                self.activate_terminal_session(index, window, cx);
            }
        }
    }

    fn close_terminal_session(&self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(panel) = &self.terminal {
            if panel.read(cx).active == index {
                self.commit_terminal_mark(window, cx);
            }
            panel.update(cx, |panel, cx| panel.close(index, cx));
        }
    }

    pub(crate) fn terminal_panel(&mut self, cx: &mut Context<Self>) -> Entity<TerminalPanel> {
        self.terminal
            .get_or_insert_with(|| {
                let panel = cx.new(|_| TerminalPanel::default());
                cx.observe(&panel, |this, _, cx| {
                    this.refresh_terminal_attach_offers(cx);
                    cx.notify();
                })
                .detach();
                panel
            })
            .clone()
    }

    pub(crate) fn terminal_inspector_offers(&self, cx: &App) -> Vec<(String, InspectorOffer)> {
        let Some(panel) = &self.terminal else {
            return Vec::new();
        };
        panel
            .read(cx)
            .sessions
            .iter()
            .filter_map(|session| {
                let offer = session.offer.lock().unwrap().visible().cloned()?;
                Some((session.title.clone(), offer))
            })
            .collect()
    }

    pub(crate) fn clear_terminal_inspector_offers(&self, host: &str, port: u16, cx: &App) {
        if let Some(panel) = &self.terminal {
            for session in &panel.read(cx).sessions {
                let mut state = session.offer.lock().unwrap();
                if state
                    .offer
                    .as_ref()
                    .is_some_and(|offer| offer.endpoint() == (host, port))
                {
                    state.clear();
                }
            }
        }
    }

    pub(crate) fn ensure_shell_session(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.terminal_scene.is_none()
            && self
                .terminal
                .as_ref()
                .is_none_or(|panel| panel.read(cx).sessions.is_empty())
        {
            self.new_shell_session(window, cx);
        }
    }

    pub(crate) fn new_shell_session(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.quit_started || self.project_switch_waiting || self.terminal_scene.is_some() {
            return;
        }
        let Some(project) = self.project_root.as_deref() else {
            return;
        };
        let project = project.to_owned();
        self.commit_terminal_mark(window, cx);
        let panel = self.terminal_panel(cx);
        panel.update(cx, |panel, cx| {
            panel.error = panel
                .start(&self.terminal_environment, &project, cx)
                .err()
                .map(|error| format!("Could not start the shell: {error}"));
            cx.notify();
        });
    }

    pub(crate) fn kill_child_processes(&mut self, cx: &mut App) -> Vec<BoxFuture<'static, ()>> {
        let debug_exit = self.shutdown_debug();
        let mut exits = self.runs.kill_all();
        exits.extend(self.terminal.as_ref().map_or_else(Vec::new, |panel| {
            panel.update(cx, |panel, cx| {
                let exits = panel.kill_all();
                cx.notify();
                exits
            })
        }));
        exits.extend(debug_exit);
        exits.extend(self.shutdown_test_runs());
        exits.extend(self.shutdown_git());
        exits.extend(self.shutdown_clone());
        exits.extend(self.code_quality.shutdown());
        exits.extend(self.shutdown_local_history());
        exits.extend(self.shutdown_code_style());
        exits.extend(self.file_watchers.shutdown());
        exits.extend(self.status_items.ports.shutdown_perf_listener(cx));
        exits.extend(self.shutdown_python_detection());
        exits.extend(self.shutdown_cargo_run());
        exits.extend(self.shutdown_agent_chats());
        exits
    }

    fn terminal_debugger_offer(
        &self,
        session: &Session,
        a: &ThemeAdapter,
        cx: &Context<Self>,
    ) -> Option<Div> {
        let target = session.offer.lock().unwrap().visible().cloned()?;
        let controller = &self.debug.controller;
        if controller.live() && controller.attach_target() == Some(target.endpoint()) {
            return None;
        }

        let enabled = self.debug_start_disabled_reason().is_none();
        let label = format!("Debugger listening on {}", target.address());
        let attach_state = session.offer.clone();
        let dismiss_state = session.offer.clone();
        let dismiss_target = target.clone();
        let s = &a.scales;
        let c = &a.theme.color;
        Some(
            div()
                .debug_selector(|| "terminal-debugger-offer".into())
                .flex()
                .items_center()
                .flex_shrink_0()
                .gap(length(s.space.step_1_5))
                .px(length(s.metric.dock_tab_padding_x))
                .border_b(length(s.border.hairline))
                .border_color(color(c.border_subtle))
                .bg(color(c.surface_chrome))
                .child(run_url_label(&label, a).flex_1())
                .child(
                    header_control(
                        "terminal-attach-debugger",
                        "Attach Debugger",
                        "icons/bug.svg",
                        enabled,
                        a,
                    )
                    .when(enabled, |el| {
                        el.on_click(cx.listener(move |this, _, window, cx| {
                            let still_visible =
                                attach_state.lock().unwrap().visible() == Some(&target);
                            if still_visible
                                && let Err(reason) =
                                    this.start_attach(target.host.clone(), target.port, window, cx)
                            {
                                this.show_attach_refusal(reason, cx);
                            }
                        }))
                    }),
                )
                .child(
                    header_control(
                        "terminal-debugger-offer-dismiss",
                        "",
                        "icons/x.svg",
                        true,
                        a,
                    )
                    .on_click(cx.listener(move |this, _, _, cx| {
                        {
                            let mut state = dismiss_state.lock().unwrap();
                            if state.visible() == Some(&dismiss_target) {
                                state.dismissed = true;
                            }
                        }
                        this.refresh_terminal_attach_offers(cx);
                        cx.notify();
                    })),
                ),
        )
    }

    pub(crate) fn terminal_view(&self, a: &ThemeAdapter, cx: &Context<Self>) -> AnyElement {
        let c = &a.theme.color;
        let s = &a.scales;
        let panel = self.terminal.as_ref().expect("visible terminal panel");
        let sessions = &panel.read(cx).sessions;
        let active = panel.read(cx).active;
        let untrusted = self.terminal_scene
            == Some(crate::state::scenes::Step::DockTerminalUntrusted)
            || (self.terminal_scene.is_none()
                && self.project_root.is_some()
                && self.folder_trust.as_ref().and_then(|trust| trust.answer()) != Some(true));
        let can_start = self.project_root.is_some() && self.terminal_scene.is_none();
        let control = |icon: &'static str| {
            div()
                .flex()
                .items_center()
                .justify_center()
                .size(length(s.metric.tab_close_box))
                .rounded(length(s.radius.sm))
                .hover(|style| style.bg(color(c.fill_hover)))
                .cursor_pointer()
                .child(
                    svg()
                        .path(icon)
                        .size(length(s.metric.icon_sm))
                        .text_color(color(c.text_secondary)),
                )
        };
        let tabs = sessions
            .iter()
            .enumerate()
            .map(|(index, session)| {
                div()
                    .id(("terminal-tab", index))
                    .debug_selector(move || format!("terminal-tab-{index}"))
                    .flex()
                    .h_full()
                    .items_center()
                    .gap(length(s.space.step_1_5))
                    .px(length(s.metric.dock_tab_padding_x))
                    .text_color(color(c.text_secondary))
                    .when(active == index, |el| {
                        el.bg(color(c.fill_active))
                            .text_color(color(c.text_primary))
                    })
                    .cursor_pointer()
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.activate_terminal_session(index, window, cx);
                    }))
                    .child(
                        div()
                            .max_w(length(s.metric.tab_max_width))
                            .truncate()
                            .child(session.title()),
                    )
                    .child(
                        control("icons/x.svg")
                            .id(("terminal-close", index))
                            .debug_selector(move || format!("terminal-close-{index}"))
                            .on_click(cx.listener(move |this, _, window, cx| {
                                cx.stop_propagation();
                                this.close_terminal_session(index, window, cx);
                            })),
                    )
            })
            .collect::<Vec<_>>();
        let grid = sessions.get(active).map(|session| {
            let display = session
                .process
                .as_ref()
                .map(|process| (process.display.clone(), process.handle.clone()));
            let palette = TerminalPalette::new(c);
            let input = GridInput {
                panel: panel.clone(),
                focus: self.terminal_focused().then(|| self.focus_handle.clone()),
                marked: session.marked.clone(),
            };
            session
                .grid
                .view(a, Some(input), move |metrics, resized| {
                    if let Some((display, handle)) = &display {
                        *display.lock().unwrap() = (palette, metrics);
                        if resized
                            && let Err(error) = handle.resize(pty::Size {
                                rows: metrics.num_lines,
                                cols: metrics.num_cols,
                            })
                            && error.kind() != io::ErrorKind::BrokenPipe
                        {
                            log::warn!("Could not resize the terminal: {error}");
                        }
                    }
                })
                .into_any_element()
        });
        let error = panel.read(cx).error.clone();
        let add = cx.listener(|this, _, window, cx| this.new_shell_session(window, cx));
        div()
            .flex()
            .flex_col()
            .flex_1()
            .min_h(length(s.space.step_0))
            .when(!tabs.is_empty(), |el| {
                el.child(
                    div()
                        .flex()
                        .items_center()
                        .flex_shrink_0()
                        .h(length(s.metric.dock_tabstrip_height))
                        .border_b(length(s.border.hairline))
                        .border_color(color(c.border_subtle))
                        .bg(color(c.surface_chrome))
                        .children(tabs)
                        .child(
                            control("icons/plus.svg")
                                .id("terminal-add")
                                .debug_selector(|| "terminal-add".into())
                                .when(can_start, |el| el.on_click(add)),
                        ),
                )
            })
            .when(untrusted, |el| {
                el.child(crate::dock_panels::terminal_notice(a))
            })
            .children(error.map(|error| div().text_color(color(c.diag_error)).child(error)))
            .children(
                sessions
                    .get(active)
                    .and_then(|session| self.terminal_debugger_offer(session, a, cx)),
            )
            .child(grid.unwrap_or_else(|| {
                div()
                    .debug_selector(|| "dock-empty".into())
                    .flex()
                    .flex_1()
                    .items_center()
                    .justify_center()
                    .gap(length(s.space.step_2))
                    .text_color(color(c.text_muted))
                    .child("No terminal sessions")
                    .when(can_start, |el| {
                        el.child(
                            div()
                                .id("terminal-new")
                                .debug_selector(|| "terminal-new".into())
                                .px(length(s.metric.dock_tab_padding_x))
                                .rounded(length(s.radius.sm))
                                .bg(color(c.fill_active))
                                .text_color(color(c.text_primary))
                                .cursor_pointer()
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.new_shell_session(window, cx)
                                }))
                                .child("New session"),
                        )
                    })
                    .into_any_element()
            }))
            .into_any_element()
    }
}
