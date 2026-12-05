use std::path::Path;

use tempest_lsp::{lifecycle::State, progress::Progress};

use super::{label::single_line, runs::RunId};

pub(crate) enum Task<'a> {
    Index(&'a Path),
    Starting(&'a str),
    Progress(&'a str, &'a Progress),
    Watcher {
        rule: &'a str,
        console: RunId,
        file: Option<&'a Path>,
    },
}

#[derive(Clone, Copy)]
pub(crate) struct Server<'a> {
    pub(crate) name: &'static str,
    pub(crate) state: Option<&'a State>,
    pub(crate) progress: &'a [Progress],
}

pub(crate) fn tasks<'a>(
    indexes: impl Iterator<Item = &'a Path>,
    servers: impl Iterator<Item = Server<'a>> + Clone,
    watchers: impl Iterator<Item = (&'a str, RunId, Option<&'a Path>)>,
) -> impl Iterator<Item = Task<'a>> {
    let starting = servers.clone().filter_map(|server| {
        matches!(server.state, Some(State::Starting)).then_some(Task::Starting(server.name))
    });
    let progress = servers.flat_map(|server| {
        server
            .progress
            .iter()
            .map(move |progress| Task::Progress(server.name, progress))
    });
    let watchers = watchers.map(|(rule, console, file)| Task::Watcher {
        rule,
        console,
        file,
    });
    indexes
        .map(Task::Index)
        .chain(starting)
        .chain(progress)
        .chain(watchers)
}

impl Task<'_> {
    pub(crate) fn title(&self) -> String {
        match self {
            Self::Index(root) => {
                let name = root.file_name().unwrap_or(root.as_os_str());
                format!("Indexing files — {}", single_line(&name.to_string_lossy()))
            }
            Self::Starting(name) => format!("{name} server starting"),
            Self::Progress(name, progress) => {
                let mut title = format!("{name}: {}", single_line(&progress.title));
                if let Some(percentage) = progress.percentage {
                    title.push_str(&format!(" {percentage}%"));
                }
                title
            }
            Self::Watcher { rule, .. } => format!("Watcher: {}", single_line(rule)),
        }
    }
}
