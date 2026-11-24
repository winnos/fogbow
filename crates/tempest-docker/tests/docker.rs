use tempest_docker::{DockerEnv, Endpoint, TlsFiles};

#[path = "docker/cli_spec.rs"]
mod cli_spec;

#[path = "docker/compose.rs"]
mod compose;

#[path = "docker/connection.rs"]
mod connection;

#[path = "docker/context.rs"]
mod context;

#[path = "docker/exec.rs"]
mod exec;

#[path = "docker/lifecycle.rs"]
mod lifecycle;

#[path = "docker/list.rs"]
mod list;

#[path = "docker/live.rs"]
mod live;

#[path = "docker/logs.rs"]
mod logs;

#[path = "docker/pull.rs"]
mod pull;

#[path = "docker/push.rs"]
mod push;

#[path = "docker/ssh.rs"]
mod ssh;

#[path = "docker/tcp.rs"]
mod tcp;

#[path = "docker/unix.rs"]
mod unix;

mod support;
