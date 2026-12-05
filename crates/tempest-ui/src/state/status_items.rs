use super::{keep_awake::Held, settings::Settings};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Item {
    KeepAwake,
    Terminals,
    Ports,
    BackgroundTasks,
}

pub(crate) fn enabled(settings: &Settings) -> Vec<Item> {
    [
        (Item::KeepAwake, settings.status_bar_items_keep_awake),
        (Item::Terminals, settings.status_bar_items_terminals),
        (Item::Ports, settings.status_bar_items_ports),
        (
            Item::BackgroundTasks,
            settings.status_bar_items_background_tasks,
        ),
    ]
    .into_iter()
    .filter_map(|(item, enabled)| enabled.then_some(item))
    .collect()
}

pub(crate) fn count_label(count: usize) -> String {
    if count > 99 {
        "99+".into()
    } else {
        count.to_string()
    }
}

pub(crate) struct TerminalCounts {
    pub(crate) shells: usize,
    pub(crate) runs: usize,
}

impl TerminalCounts {
    pub(crate) fn total(&self) -> usize {
        self.shells + self.runs
    }

    pub(crate) fn labels(&self) -> [String; 2] {
        [
            format!("Terminal — {} live", self.shells),
            format!("Run — {} running", self.runs),
        ]
    }

    pub(crate) fn tooltip(&self) -> String {
        self.labels().join(" · ")
    }
}

pub(crate) fn keep_awake_tooltip(held: Held) -> String {
    let state = match held {
        Held::Off => "Keep Awake is off.",
        Held::Idle => "Keep Awake is waiting for a run, test, or debug session.",
        Held::Active => "Keep Awake is on while a run, test, or debug session is active.",
        Held::On => "Keep Awake is on while Tempest is open.",
        Held::Failed => {
            "macOS could not prevent idle sleep. Switch Keep Awake off and back on to retry."
        }
    };
    format!("{state} The display can still sleep, and closing the lid still sleeps the Mac.")
}
