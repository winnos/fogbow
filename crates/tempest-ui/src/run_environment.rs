use std::{env, ffi::OsString, path::PathBuf, thread};

use futures::{
    FutureExt,
    channel::oneshot,
    future::{BoxFuture, Shared},
};
use gpui::{App, Global};

use crate::state::run_environment::{DEADLINE, Resolution, resolve};

type Lookup = Shared<BoxFuture<'static, Resolution>>;

#[derive(Default)]
struct RunEnvironment {
    lookup: Option<Lookup>,
}

impl Global for RunEnvironment {}

impl RunEnvironment {
    fn get(&mut self, resolve: impl FnOnce() -> Lookup) -> Lookup {
        self.lookup.get_or_insert_with(resolve).clone()
    }
}

pub(crate) fn path(injected: Option<&OsString>, cx: &mut App) -> Lookup {
    if let Some(path) = injected {
        return futures::future::ready(Resolution {
            path: path.clone(),
            used_fallback: false,
        })
        .boxed()
        .shared();
    }
    if !cx.has_global::<RunEnvironment>() {
        cx.set_global(RunEnvironment::default());
    }
    cx.global_mut::<RunEnvironment>().get(|| {
        let fallback = env::var_os("PATH").unwrap_or_default();
        let shell = env::var_os("SHELL")
            .filter(|shell| !shell.is_empty())
            .map(PathBuf::from)
            .unwrap_or_else(|| {
                PathBuf::from(if cfg!(target_os = "macos") {
                    "/bin/zsh"
                } else {
                    "/bin/sh"
                })
            });
        let home = env::home_dir();
        let (send, receive) = oneshot::channel();
        let system_path = fallback.clone();
        thread::spawn(move || {
            let _ = send.send(resolve(&shell, home.as_deref(), system_path, DEADLINE));
        });
        async move {
            receive.await.unwrap_or(Resolution {
                path: fallback,
                used_fallback: true,
            })
        }
        .boxed()
        .shared()
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolution_happens_once_for_concurrent_requests() {
        let mut shared = RunEnvironment::default();
        let (send, receive) = oneshot::channel();
        let first = shared.get(|| async { receive.await.unwrap() }.boxed().shared());
        let second = shared.get(|| panic!("a second request started another lookup"));
        assert!(first.peek().is_none());
        assert!(second.peek().is_none());
        let path = Resolution {
            path: "/resolved".into(),
            used_fallback: false,
        };
        send.send(path.clone()).unwrap();
        let (one, two) = futures::executor::block_on(futures::future::join(first, second));
        assert_eq!(one, path);
        assert_eq!(two, path);
    }
}
