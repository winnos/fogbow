//! Group the Run registry for Services and retain its independent selection.
use super::runs::{Kind, Run, RunId, Runs};

pub(crate) enum Row<'a> {
    Group(Kind),
    Run(&'a Run),
}

pub(crate) fn rows(runs: &Runs) -> impl Iterator<Item = Row<'_>> {
    [Kind::Script, Kind::Command].into_iter().flat_map(|kind| {
        let mut entries = runs
            .entries()
            .iter()
            .filter(|run| !run.console_only)
            .filter(move |run| run.kind == kind)
            .peekable();
        entries
            .peek()
            .is_some()
            .then_some(Row::Group(kind))
            .into_iter()
            .chain(entries.map(Row::Run))
    })
}

#[derive(Default)]
pub(crate) struct Selection(Option<RunId>);

impl Selection {
    pub(crate) fn current<'a>(&self, runs: &'a Runs) -> Option<&'a Run> {
        self.0
            .and_then(|id| runs.get(id))
            .filter(|run| !run.console_only)
            .or_else(|| {
                rows(runs).find_map(|row| match row {
                    Row::Run(run) => Some(run),
                    Row::Group(_) => None,
                })
            })
    }

    pub(crate) fn select(&mut self, id: RunId) {
        self.0 = Some(id);
    }

    pub(crate) fn step(&mut self, runs: &Runs, next: bool) -> Option<usize> {
        let (index, id) = neighbour(runs, self.current(runs)?.id, next)?;
        self.select(id);
        Some(index)
    }

    pub(crate) fn removing(&mut self, runs: &Runs, id: RunId) {
        if self.current(runs).is_some_and(|run| run.id == id) {
            self.0 = neighbour(runs, id, true)
                .or_else(|| neighbour(runs, id, false))
                .map(|(_, id)| id);
        }
    }
}

fn neighbour(runs: &Runs, id: RunId, next: bool) -> Option<(usize, RunId)> {
    let entries = rows(runs).enumerate().filter_map(|(index, row)| match row {
        Row::Run(run) => Some((index, run.id)),
        Row::Group(_) => None,
    });
    if next {
        entries.skip_while(|&(_, run)| run != id).nth(1)
    } else {
        entries.take_while(|&(_, run)| run != id).last()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::runs::{Identity, State};
    use std::time::Instant;
    use tempest_process::ExitStatus;
    use tempest_run::Target;

    #[test]
    fn a_javascript_debug_target_cannot_create_a_services_row() {
        let mut runs = Runs::default();
        let target = crate::state::runs::browser_target();
        assert_eq!(
            runs.start(Identity::from(&target), "Web", target, Instant::now()),
            Err(crate::state::runs::NotRunnable)
        );
        assert_eq!(rows(&runs).count(), 0);
    }

    fn start(runs: &mut Runs, label: &str, kind: Kind) -> RunId {
        let target = match kind {
            Kind::Script => Target::Script {
                package_dir: "/project".into(),
                script: label.into(),
            },
            Kind::Command => Target::Command {
                cwd: "/project".into(),
                line: label.into(),
            },
        };
        runs.start(Identity::from(&target), label, target, Instant::now())
            .unwrap()
    }

    #[test]
    fn runs_are_grouped_by_kind_in_start_order() {
        let mut runs = Runs::default();
        start(&mut runs, "Type check", Kind::Command);
        start(&mut runs, "dev", Kind::Script);
        start(&mut runs, "build", Kind::Script);
        start(&mut runs, "Lint", Kind::Command);
        let labels: Vec<_> = rows(&runs)
            .map(|row| match row {
                Row::Group(Kind::Script) => "npm scripts",
                Row::Group(Kind::Command) => "Commands",
                Row::Run(run) => run.label.as_str(),
            })
            .collect();
        assert_eq!(
            labels,
            [
                "npm scripts",
                "dev",
                "build",
                "Commands",
                "Type check",
                "Lint"
            ]
        );
    }

    #[test]
    fn an_exited_run_stays_listed_with_its_status() {
        let mut runs = Runs::default();
        let id = start(&mut runs, "build", Kind::Script);
        runs.set_state(id, State::Exited(ExitStatus::Code(7)));
        let rows: Vec<_> = rows(&runs).collect();
        assert!(
            matches!(&rows[..], [Row::Group(Kind::Script), Row::Run(run)]
            if run.id == id && run.state == State::Exited(ExitStatus::Code(7)))
        );
    }

    #[test]
    fn the_selection_follows_a_removed_run_to_its_neighbour() {
        let mut runs = Runs::default();
        let command = start(&mut runs, "Type check", Kind::Command);
        let dev = start(&mut runs, "dev", Kind::Script);
        let build = start(&mut runs, "build", Kind::Script);
        let mut selection = Selection::default();
        assert_eq!(selection.current(&runs).unwrap().id, dev);
        assert_eq!(selection.step(&runs, true), Some(2));
        assert_eq!(selection.current(&runs).unwrap().id, build);
        selection.removing(&runs, build);
        runs.remove(build);
        assert_eq!(selection.current(&runs).unwrap().id, command);
        selection.removing(&runs, command);
        runs.remove(command);
        assert_eq!(selection.current(&runs).unwrap().id, dev);
        selection.removing(&runs, dev);
        runs.remove(dev);
        assert!(selection.current(&runs).is_none());
    }
}
