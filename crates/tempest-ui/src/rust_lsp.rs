use crate::{
    run_environment::Lookup,
    state::lsp::{Environment, Event, Session},
};
use std::path::PathBuf;
use tokio::sync::mpsc;

pub(crate) fn start(
    root: PathBuf,
    trusted: bool,
    environment: Environment,
    login_path: Option<Lookup>,
) -> (Session, mpsc::UnboundedReceiver<Event>) {
    Session::start_rust(root, trusted, environment, login_path, Default::default())
}
