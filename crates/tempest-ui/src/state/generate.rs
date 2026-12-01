//! Generate commands and applicability.
use super::popup::Item;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Command {
    Constructor,
    Getter,
    Setter,
    Accessors,
    Implement,
    Override,
    TestFile,
}

impl Command {
    pub const ALL: [Self; 7] = [
        Self::Constructor,
        Self::Getter,
        Self::Setter,
        Self::Accessors,
        Self::Implement,
        Self::Override,
        Self::TestFile,
    ];

    pub fn title(self) -> &'static str {
        match self {
            Self::Constructor => "Constructor",
            Self::Getter => "Getter",
            Self::Setter => "Setter",
            Self::Accessors => "Getter and Setter",
            Self::Implement => "Implement Members",
            Self::Override => "Override Methods",
            Self::TestFile => "Test File…",
        }
    }
}

pub fn rows(in_class: bool, test_file: bool) -> Vec<Item> {
    let mut rows = Command::ALL
        .into_iter()
        .filter(|command| match command {
            Command::TestFile => !test_file,
            _ => in_class,
        })
        .map(|command| Item {
            text: format!("{} · Coming in a later update", command.title()),
            enabled: false,
        })
        .collect::<Vec<_>>();
    if rows.is_empty() {
        rows.push(Item {
            text: "Nothing to generate here".into(),
            enabled: false,
        });
    }
    rows
}
