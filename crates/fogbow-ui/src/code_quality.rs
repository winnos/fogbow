use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};

use futures::{FutureExt, channel::oneshot, future::BoxFuture};
use gpui::{AnyElement, Context, Task, div, prelude::*};

use crate::{
    eslint::Eslint,
    foundation::Foundation,
    project_errors::ProjectCheck,
    theme_adapter::{ThemeAdapter, color, length},
};

#[derive(Default)]
pub(crate) struct CodeQuality {
    pub(crate) project: ProjectCheck,
    processes: Vec<Process>,
    shutting_down: bool,
    pub(crate) eslint: Eslint,
    pub(crate) notice: Option<(String, Option<Task<()>>)>,
    pub(crate) prettier: crate::reformat::PrettierDeclarations,
    pub(crate) stylelint: crate::stylelint::Stylelint,
    pub(crate) dependency_audit_pending: bool,
}

struct Process {
    cancel: Arc<AtomicBool>,
    exited: oneshot::Receiver<()>,
}

impl CodeQuality {
    pub(crate) fn is_shutting_down(&self) -> bool {
        self.shutting_down
    }

    /// The worker keeps the sender until its process has exited and been reaped.
    pub(crate) fn register(&mut self) -> (Arc<AtomicBool>, oneshot::Sender<()>) {
        self.processes
            .retain_mut(|process| matches!(process.exited.try_recv(), Ok(None)));
        let (finished, exited) = oneshot::channel();
        let cancel = Arc::new(AtomicBool::new(self.shutting_down));
        self.processes.push(Process {
            cancel: cancel.clone(),
            exited,
        });
        (cancel, finished)
    }

    pub(crate) fn shutdown(&mut self) -> Vec<BoxFuture<'static, ()>> {
        self.shutting_down = true;
        self.project.stop();
        let mut exits: Vec<_> = self
            .processes
            .drain(..)
            .filter_map(|mut process| {
                if !matches!(process.exited.try_recv(), Ok(None)) {
                    return None;
                }
                process.cancel.store(true, Ordering::Relaxed);
                let exit: BoxFuture<'static, ()> = Box::pin(async move {
                    let _ = process.exited.await;
                });
                Some(exit)
            })
            .collect();
        exits.extend(self.eslint.stop().map(FutureExt::boxed));
        exits.extend(self.stylelint.stop().map(FutureExt::boxed));
        exits
    }
}

impl Foundation {
    pub(crate) fn quality_notice(&mut self, message: String, cx: &mut Context<Self>) {
        let timer = cx
            .background_executor()
            .timer(std::time::Duration::from_secs(4));
        let dismiss = cx.spawn(async move |this, cx| {
            timer.await;
            let _ = this.update(cx, |this, cx| {
                this.code_quality.notice = None;
                cx.notify();
            });
        });
        self.code_quality.notice = Some((message, Some(dismiss)));
        cx.notify();
    }

    pub(crate) fn quality_status(
        &self,
        a: &ThemeAdapter,
        cx: &Context<Self>,
    ) -> impl IntoIterator<Item = AnyElement> {
        let text = self
            .code_quality
            .notice
            .as_ref()
            .map(|(text, _)| text.clone())
            .or_else(|| {
                self.code_quality
                    .eslint
                    .stopped
                    .as_ref()
                    .map(|reason| format!("ESLint stopped: {reason}"))
            });
        let notice = text.map(|text| {
            div()
                .debug_selector(|| "quality-status".into())
                .min_w(length(a.scales.space.step_0))
                .text_ellipsis()
                .text_color(color(a.theme.color.text_secondary))
                .child(text)
                .into_any_element()
        });
        self.save_actions_status(a, cx).into_iter().chain(notice)
    }
}
