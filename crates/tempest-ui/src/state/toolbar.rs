//! Toolbar content and left truncation, independent of the window toolkit.
use super::{
    actions::{ActionContext, ActionId},
    menu::Row,
};
use std::path::Path;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Title {
    pub directory: String,
    pub name: String,
}
impl Title {
    pub fn for_path(root: &Path, path: Option<&Path>) -> Self {
        let Some(path) = path else {
            return Self::default();
        };
        let relative = path.strip_prefix(root).unwrap_or(path);
        let name = relative
            .file_name()
            .unwrap_or(relative.as_os_str())
            .to_string_lossy()
            .into_owned();
        let directory = relative
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .map_or(String::new(), |p| format!("{}/", p.to_string_lossy()));
        Self { directory, name }
    }
    pub fn fit(&self, budget: f32, measure: impl Fn(&str, bool) -> f32) -> Self {
        if budget <= 0. {
            return Self::default();
        }
        if measure(&self.directory, false) + measure(&self.name, true) <= budget {
            return self.clone();
        }
        let ellipsis = "…";
        if measure(ellipsis, false) > budget {
            return Self::default();
        }
        let suffix = |text: &str, strong: bool, space: f32| {
            text.char_indices()
                .map(|(i, _)| &text[i..])
                .chain(std::iter::once(""))
                .find(|s| measure(s, strong) <= space)
                .unwrap()
                .to_owned()
        };
        let space = budget - measure(ellipsis, false) - measure(&self.name, true);
        if space >= 0. {
            Self {
                directory: format!("{ellipsis}{}", suffix(&self.directory, false, space)),
                name: self.name.clone(),
            }
        } else {
            Self {
                directory: ellipsis.into(),
                name: suffix(&self.name, true, budget - measure(ellipsis, false)),
            }
        }
    }
}
pub fn title_budget(window: f32, left_end: f32, right_width: f32, gap: f32) -> f32 {
    (window - 2. * (left_end.max(right_width) + gap)).max(0.)
}
pub fn project_rows() -> Vec<Row> {
    use ActionId::*;
    let a = |id| Row::action(id, &ActionContext::default(), true);
    vec![
        a(RevealInFinder),
        a(CopyPath),
        Row::separator(),
        a(OpenFolder),
        a(OpenRecent),
    ]
}
#[derive(Clone, Copy)]
pub struct FutureControl {
    pub action: ActionId,
    pub target: &'static str,
    pub icon: Option<&'static str>,
}
pub const FUTURE: &[FutureControl] = &[
    FutureControl {
        action: ActionId::RunConfigurations,
        target: "toolbar-configurations",
        icon: None,
    },
    FutureControl {
        action: ActionId::RunSelected,
        target: "toolbar-run",
        icon: Some("icons/play.svg"),
    },
    FutureControl {
        action: ActionId::Debug,
        target: "toolbar-debug",
        icon: Some("icons/bug.svg"),
    },
    FutureControl {
        action: ActionId::Settings,
        target: "toolbar-settings",
        icon: Some("icons/settings.svg"),
    },
];
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn title_shows_the_relative_path_with_a_muted_directory() {
        assert_eq!(
            Title::for_path(
                Path::new("/tmp/Dự án thử"),
                Some(Path::new("/tmp/Dự án thử/src/session/store.ts"))
            ),
            Title {
                directory: "src/session/".into(),
                name: "store.ts".into()
            }
        );
    }
    #[test]
    fn title_is_empty_without_a_tab() {
        assert_eq!(
            Title::for_path(Path::new("/project"), None),
            Title::default()
        );
    }
    #[test]
    fn title_is_cut_from_the_left_before_it_touches_a_widget() {
        let title = Title {
            directory: "src/session/".into(),
            name: "store.ts".into(),
        };
        let measure = |s: &str, _| s.chars().count() as f32;
        assert_eq!(
            title.fit(15., measure),
            Title {
                directory: "…ssion/".into(),
                name: "store.ts".into()
            }
        );
        assert_eq!(
            title.fit(6., measure),
            Title {
                directory: "…".into(),
                name: "re.ts".into()
            }
        );
        assert_eq!(title.fit(0., measure), Title::default());
        for window in [400., 800., 1440.] {
            let budget = title_budget(window, 250., 300., 24.);
            let fit = title.fit(budget, measure);
            assert!(measure(&fit.directory, false) + measure(&fit.name, true) <= budget);
            if budget > 0. {
                assert!((window - budget) / 2. >= 324.);
            }
        }
    }
    #[test]
    fn project_widget_menu_rows_match_the_action_table() {
        let rows = project_rows();
        assert_eq!(
            rows.iter().map(|r| r.action).collect::<Vec<_>>(),
            [
                Some(ActionId::RevealInFinder),
                Some(ActionId::CopyPath),
                None,
                Some(ActionId::OpenFolder),
                Some(ActionId::OpenRecent)
            ]
        );
        assert_eq!(rows.iter().filter(|r| r.enabled).count(), 4);
        assert!(rows[4].has_submenu());
    }
    #[test]
    fn future_toolbar_controls_have_no_handler() {
        assert_eq!(
            FUTURE.iter().map(|c| c.action).collect::<Vec<_>>(),
            [
                ActionId::RunConfigurations,
                ActionId::RunSelected,
                ActionId::Debug,
                ActionId::Settings
            ]
        );
        for control in FUTURE {
            if control.action == ActionId::Settings {
                assert!(
                    control
                        .action
                        .spec()
                        .enabled(&ActionContext::default(), true)
                );
                assert!(control.action.spec().is_built());
                continue;
            }
            assert!(
                !control
                    .action
                    .spec()
                    .enabled(&ActionContext::default(), true)
            );
            assert!(!control.action.spec().is_built());
        }
    }
}
