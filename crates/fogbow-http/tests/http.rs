#[path = "http/curl.rs"]
mod curl;
#[path = "http/env.rs"]
mod env;
#[path = "http/history.rs"]
mod history;
#[path = "http/parse.rs"]
mod parse;
#[path = "http/protocol.rs"]
mod protocol;
#[path = "http/redirect.rs"]
mod redirect;
#[path = "http/resolve.rs"]
mod resolve;
#[path = "http/run.rs"]
mod run;
#[path = "http/script.rs"]
mod script;
#[path = "http/smoke.rs"]
mod smoke;
#[path = "http/stream.rs"]
mod stream;
mod support;
#[path = "http/timeout.rs"]
mod timeout;
#[path = "http/tls.rs"]
mod tls;

#[path = "http/legacy_config.rs"]
mod legacy_config;
