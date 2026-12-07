use super::{keep_awake::Held, menu::Row, settings::Settings};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Item {
    KeepAwake,
    Terminals,
    Ports,
    BackgroundTasks,
    AgentChat,
}

impl Item {
    pub(crate) const ALL: [Self; 5] = [
        Self::KeepAwake,
        Self::Terminals,
        Self::Ports,
        Self::BackgroundTasks,
        Self::AgentChat,
    ];

    pub(crate) fn title(self) -> &'static str {
        match self {
            Self::KeepAwake => "Keep Awake",
            Self::Terminals => "Terminals",
            Self::Ports => "Ports",
            Self::BackgroundTasks => "Background Tasks",
            Self::AgentChat => "Agent Chat",
        }
    }

    pub(crate) fn key(self) -> &'static str {
        match self {
            Self::KeepAwake => "statusBar.items.keepAwake",
            Self::Terminals => "statusBar.items.terminals",
            Self::Ports => "statusBar.items.ports",
            Self::BackgroundTasks => "statusBar.items.backgroundTasks",
            Self::AgentChat => "statusBar.items.agentChat",
        }
    }

    pub(crate) fn is_enabled(self, settings: &Settings) -> bool {
        match self {
            Self::KeepAwake => settings.status_bar_items_keep_awake,
            Self::Terminals => settings.status_bar_items_terminals,
            Self::Ports => settings.status_bar_items_ports,
            Self::BackgroundTasks => settings.status_bar_items_background_tasks,
            Self::AgentChat => settings.status_bar_items_agent_chat,
        }
    }
}

pub(crate) fn enabled(settings: &Settings) -> Vec<Item> {
    Item::ALL
        .into_iter()
        .filter(|item| item.is_enabled(settings))
        .collect()
}

pub(crate) fn visibility_rows(settings: &Settings, held: Held) -> Vec<Row> {
    Item::ALL
        .into_iter()
        .enumerate()
        .map(|(index, item)| {
            let mut row = Row::choice(item.title().into(), index);
            row.checked = item.is_enabled(settings);
            if item == Item::KeepAwake && !row.checked {
                row.annotation = match held {
                    Held::On => Some("On"),
                    Held::Active => Some("Active"),
                    _ => None,
                };
            }
            row
        })
        .collect()
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Fit {
    pub(crate) visible: Vec<Item>,
    pub(crate) hidden: Vec<Item>,
}

#[derive(Clone, Copy)]
pub(crate) struct Slots {
    pub(crate) icon: f32,
    pub(crate) count: f32,
}

impl Slots {
    pub(crate) fn item(self, item: Item) -> f32 {
        match item {
            Item::KeepAwake => self.icon,
            _ => self.count,
        }
    }
}

pub(crate) fn fit(available: f32, enabled: &[Item], slots: Slots) -> Fit {
    let mut visible = enabled.to_vec();
    let mut width: f32 = enabled.iter().map(|&item| slots.item(item)).sum();
    if width <= available {
        return Fit {
            visible,
            hidden: Vec::new(),
        };
    }

    width += slots.icon;
    for item in [
        Item::Terminals,
        Item::BackgroundTasks,
        Item::Ports,
        Item::KeepAwake,
        Item::AgentChat,
    ] {
        if let Some(index) = visible.iter().position(|&visible| visible == item) {
            visible.remove(index);
            width -= slots.item(item);
            if width <= available {
                let hidden = enabled
                    .iter()
                    .copied()
                    .filter(|item| !visible.contains(item))
                    .collect();
                return Fit { visible, hidden };
            }
        }
    }
    Fit {
        visible: Vec::new(),
        hidden: Vec::new(),
    }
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
