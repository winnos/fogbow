//! Evidence reported when the TypeScript language server stops.

use crate::rpc::{self, TraceRecord, TraceSink};
use serde_json::Value;
use std::{collections::VecDeque, sync::Mutex, time::Duration};
use tokio::{sync::mpsc, task::JoinHandle};

const STDERR_BYTES: usize = 16 * 1024;
const DRAIN_TIMEOUT: Duration = Duration::from_millis(200);
const MIB: u64 = 1024 * 1024;
const AUTO_LIMIT_MB: u32 = 4096;
const ABORT_EXIT_CODE: i32 = 134;
const HEAP_THRESHOLD_PERCENT: u64 = 60;

#[derive(Debug, PartialEq, Eq)]
pub struct Exit {
    pub code: Option<i32>,
    pub signal: Option<String>,
}

fn parse_exit(code: &str, signal: &str) -> Option<Exit> {
    let code = match code {
        "null" => None,
        code => Some(code.parse().ok()?),
    };
    let signal = match signal {
        "null" => None,
        signal if signal.starts_with("SIG") && !signal.contains(char::is_whitespace) => {
            Some(signal.to_owned())
        }
        _ => return None,
    };
    Some(Exit { code, signal })
}

pub fn exit_from_log(message: &str) -> Option<Exit> {
    let fields = message
        .trim()
        .strip_prefix("[lspserver] [tsclient] [tsserver] Exited. Code: ")?;
    let (code, signal) = fields.split_once(". Signal: ")?;
    parse_exit(code, signal)
}

pub fn exit_from_stderr(tail: &str) -> Option<Exit> {
    tail.lines().rev().find_map(|line| {
        let (_, fields) = line.split_once("tsserver process has exited (exit code: ")?;
        let (fields, _) = fields.split_once("). Stopping the server.")?;
        let (code, signal) = fields.split_once(", signal: ")?;
        parse_exit(code, signal)
    })
}

pub fn heap_marker(text: &str) -> bool {
    [
        "JavaScript heap out of memory",
        "Reached heap limit",
        "Ineffective mark-compacts near heap limit",
        "Allocation failed - process out of memory",
    ]
    .iter()
    .any(|marker| text.contains(marker))
}

pub fn out_of_memory(
    exit: Option<&Exit>,
    heap_marker: bool,
    peak_child_bytes: u64,
    limit_mb: u32,
) -> bool {
    let effective_mb = if limit_mb == 0 {
        AUTO_LIMIT_MB
    } else {
        limit_mb
    };
    let threshold = (u64::from(effective_mb) * MIB * HEAP_THRESHOLD_PERCENT).div_ceil(100);
    heap_marker
        || (peak_child_bytes >= threshold
            && exit.is_some_and(|exit| {
                exit.code == Some(ABORT_EXIT_CODE) || exit.signal.as_deref() == Some("SIGABRT")
            }))
}

#[derive(Default)]
pub(crate) struct Observer {
    exit: Option<Exit>,
    marker: bool,
    stderr: VecDeque<u8>,
}

impl Observer {
    pub(crate) fn stderr(&mut self, bytes: &[u8]) {
        let bytes = &bytes[bytes.len().saturating_sub(STDERR_BYTES)..];
        let discard = (self.stderr.len() + bytes.len()).saturating_sub(STDERR_BYTES);
        drop(self.stderr.drain(..discard));
        self.stderr.extend(bytes);
    }

    pub(crate) fn notification(observer: &Mutex<Self>, method: &str, params: &Value) {
        if matches!(method, "window/logMessage" | "window/showMessage")
            && let Some(message) = params["message"].as_str()
        {
            let mut observer = observer.lock().unwrap();
            observer.marker |= heap_marker(message);
            if method == "window/logMessage"
                && params["type"] == 1
                && let Some(exit) = exit_from_log(message)
            {
                observer.exit = Some(exit);
            }
        }
    }

    fn finish(mut self, peak_child_bytes: u64, limit_mb: u32) -> (Option<Exit>, bool) {
        let tail = String::from_utf8_lossy(self.stderr.make_contiguous());
        let exit = self.exit.or_else(|| exit_from_stderr(&tail));
        let oom = out_of_memory(
            exit.as_ref(),
            self.marker || heap_marker(&tail),
            peak_child_bytes,
            limit_mb,
        );
        (exit, oom)
    }

    pub(crate) fn classify(
        observer: &Mutex<Self>,
        peak_child_bytes: u64,
        limit_mb: u32,
        trace: Option<&TraceSink>,
    ) -> bool {
        let observer = std::mem::take(&mut *observer.lock().unwrap());
        let (exit, out_of_memory) = observer.finish(peak_child_bytes, limit_mb);
        if let Some(trace) = trace {
            let code = exit
                .as_ref()
                .and_then(|exit| exit.code)
                .map_or_else(|| "null".into(), |code| code.to_string());
            let signal = exit
                .as_ref()
                .and_then(|exit| exit.signal.as_deref())
                .unwrap_or("null");
            let peak_child_mb = peak_child_bytes / MIB;
            trace(TraceRecord::Client(format!(
                "server exit: code={code} signal={signal} peak_child_mb={peak_child_mb} out_of_memory={out_of_memory}"
            )));
        }
        out_of_memory
    }
}

pub(crate) async fn drain(
    observer: &Mutex<Observer>,
    incoming: &mut mpsc::UnboundedReceiver<rpc::Event>,
    stderr: &mut JoinHandle<()>,
) {
    let notifications = async {
        while let Some(event) = incoming.recv().await {
            match event {
                rpc::Event::Notification { method, params } => {
                    Observer::notification(observer, &method, &params);
                }
                rpc::Event::Closed(_) => incoming.close(),
            }
        }
    };
    let _ = tokio::time::timeout(DRAIN_TIMEOUT, futures::future::join(notifications, stderr)).await;
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::memory::{Member, Sample};

    #[test]
    fn the_wrapper_exit_log_is_parsed() {
        for (report, code, signal) in [
            ("null. Signal: SIGABRT", None, Some("SIGABRT")),
            ("134. Signal: null", Some(134), None),
            ("1. Signal: null", Some(1), None),
        ] {
            let message = format!("[lspserver] [tsclient] [tsserver] Exited. Code: {report}");
            assert_eq!(
                exit_from_log(&message),
                Some(Exit {
                    code,
                    signal: signal.map(str::to_owned)
                })
            );
        }
        assert_eq!(exit_from_log("garbage"), None);
        assert_eq!(
            exit_from_log("[lspserver] [tsclient] [tsserver] Exited. Code: nope. Signal: SIGABRT"),
            None
        );
    }

    #[test]
    fn the_thrown_exit_error_is_parsed_from_a_stack_trace() {
        let stderr = "Error: tsserver process has exited (exit code: null, signal: SIGABRT). Stopping the server.\n    at wrapper.mjs:25519:19";
        assert_eq!(
            exit_from_stderr(stderr),
            Some(Exit {
                code: None,
                signal: Some("SIGABRT".into())
            })
        );
        assert_eq!(exit_from_stderr("Error: some other server failed"), None);
    }

    #[test]
    fn heap_markers_are_recognised() {
        for marker in [
            "JavaScript heap out of memory",
            "Reached heap limit",
            "Ineffective mark-compacts near heap limit",
            "Allocation failed - process out of memory",
        ] {
            assert!(heap_marker(&format!("FATAL ERROR: {marker}\n    at node")));
        }
        assert!(!heap_marker("some unrelated allocation failed"));
        assert!(out_of_memory(None, true, 0, 0));

        let params = serde_json::json!({"type":1,"message":"FATAL ERROR: Reached heap limit"});
        for kind in ["window/logMessage", "window/showMessage", "other"] {
            let observer = Mutex::new(Observer::default());
            Observer::notification(&observer, kind, &params);
            assert_eq!(
                observer.into_inner().unwrap().finish(0, 0),
                (None, kind != "other")
            );
        }
    }

    #[test]
    fn an_abort_needs_memory_near_the_limit_to_count() {
        const MB: u64 = 1024 * 1024;
        let sample = Sample {
            leader: 1,
            members: vec![Member {
                pid: 2,
                resident_bytes: 30 * MB,
                footprint_bytes: 70 * MB,
            }],
        };
        for (code, signal, peak, limit, expected) in [
            (None, Some("SIGABRT"), 60 * MB, 100, true),
            (Some(134), None, 60 * MB, 100, true),
            (Some(1), None, 100 * MB, 100, false),
            (None, Some("SIGTERM"), 100 * MB, 100, false),
            (None, Some("SIGABRT"), 60 * MB - 1, 100, false),
            (None, Some("SIGABRT"), sample.largest_child(), 100, true),
            (None, Some("SIGABRT"), 2458 * MB, 0, true),
            (None, Some("SIGABRT"), 2457 * MB, 0, false),
        ] {
            let exit = Exit {
                code,
                signal: signal.map(str::to_owned),
            };
            assert_eq!(
                out_of_memory(Some(&exit), false, peak, limit),
                expected,
                "{exit:?}, peak {peak}, limit {limit}"
            );
        }
        assert!(!out_of_memory(None, false, 100 * MB, 100));
    }

    #[test]
    fn the_stderr_tail_is_bounded() {
        let mut observer = Observer::default();
        observer.stderr(b"JavaScript heap out of memory");
        for _ in 0..10 {
            observer.stderr(&[b'x'; 4096]);
        }
        assert_eq!(observer.stderr.len(), 16 * 1024);
        assert_eq!(observer.finish(0, 0), (None, false));

        let mut observer = Observer::default();
        observer.stderr(&[b'x'; 32 * 1024]);
        observer.stderr(b"\nFATAL ERROR: JavaScript heap out ");
        observer.stderr(b"of memory\n");
        assert_eq!(observer.stderr.len(), 16 * 1024);
        assert_eq!(observer.finish(0, 0), (None, true));
    }
}
