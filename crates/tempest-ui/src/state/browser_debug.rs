use std::time::{Duration, Instant};

use super::{
    debug::BrowserLaunch,
    runs::{RunId, State},
    url_scan::browser_url,
};

pub(crate) const URL_WAIT: Duration = Duration::from_secs(60);

pub(crate) struct PendingBrowserDebug {
    pub(crate) run: RunId,
    pub(crate) name: String,
    pub(crate) launch: BrowserLaunch,
    pub(crate) own_url: Option<String>,
    pub(crate) deadline: Instant,
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Poll {
    Waiting,
    Ready(String),
    Failed(String),
}

impl PendingBrowserDebug {
    pub(crate) fn poll(&self, url: Option<&str>, state: &State, now: Instant) -> Poll {
        if !matches!(state, State::Starting | State::Running | State::Stopping) {
            return Poll::Failed(format!(
                "Dev server '{}' exited before printing a URL",
                self.name
            ));
        }
        if now >= self.deadline {
            return Poll::Failed(format!("'{}' printed no URL within 60 s", self.name));
        }
        if let Some(url) = url.and_then(browser_url) {
            return Poll::Ready(self.own_url.clone().unwrap_or_else(|| url.into_owned()));
        }
        Poll::Waiting
    }

    pub(crate) fn status(&self) -> String {
        format!("Waiting for '{}' to print a URL…", self.name)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::debug::BrowserLaunchRequest;

    fn wait(now: Instant) -> PendingBrowserDebug {
        PendingBrowserDebug {
            run: RunId(0),
            name: "dev".into(),
            launch: BrowserLaunch {
                browser: tempest_dap::BrowserKind::Chrome,
                request: BrowserLaunchRequest::Launch { url: None },
                web_root: "/project".into(),
            },
            own_url: None,
            deadline: now + URL_WAIT,
        }
    }

    #[test]
    fn a_url_makes_the_wait_ready() {
        let now = Instant::now();
        let wait = wait(now);
        assert_eq!(
            wait.poll(Some("http://0.0.0.0:5173/"), &State::Running, now),
            Poll::Ready("http://localhost:5173/".into())
        );
    }

    #[test]
    fn the_configuration_url_wins_over_the_dependency_url() {
        let now = Instant::now();
        let mut wait = wait(now);
        wait.own_url = Some("https://localhost:9000/app".into());
        assert_eq!(wait.poll(None, &State::Running, now), Poll::Waiting);
        assert_eq!(
            wait.poll(Some("http://localhost:5173/"), &State::Running, now),
            Poll::Ready("https://localhost:9000/app".into())
        );
    }

    #[test]
    fn an_exited_run_fails_the_wait() {
        let now = Instant::now();
        assert_eq!(
            wait(now).poll(
                None,
                &State::Exited(tempest_process::ExitStatus::Code(1)),
                now
            ),
            Poll::Failed("Dev server 'dev' exited before printing a URL".into())
        );
    }

    #[test]
    fn the_wait_fails_at_60_seconds_and_not_before() {
        let now = Instant::now();
        let wait = wait(now);
        assert_eq!(
            wait.poll(
                None,
                &State::Running,
                wait.deadline - Duration::from_nanos(1)
            ),
            Poll::Waiting
        );
        assert_eq!(
            wait.poll(None, &State::Running, wait.deadline),
            Poll::Failed("'dev' printed no URL within 60 s".into())
        );
    }
}
