//! Toolbar content and left truncation, independent of the window toolkit.
use super::{
    actions::{ActionContext, ActionId},
    menu::Row,
};
use std::path::{Path, PathBuf};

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

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Widget {
    Project,
    Branch,
    Back,
    Forward,
    Selector,
    Run,
    Debug,
    Stop,
    Settings,
}

impl Widget {
    const ALL: [Self; 9] = [
        Self::Project,
        Self::Branch,
        Self::Back,
        Self::Forward,
        Self::Selector,
        Self::Run,
        Self::Debug,
        Self::Stop,
        Self::Settings,
    ];

    fn on_left(self) -> bool {
        matches!(
            self,
            Self::Project | Self::Branch | Self::Back | Self::Forward
        )
    }
}

#[derive(Clone, Copy, Debug, Default)]
pub struct WidgetWidth {
    natural: f32,
    minimum: f32,
}

impl WidgetWidth {
    pub fn new(natural: f32, minimum: f32) -> Self {
        Self {
            natural,
            minimum: minimum.min(natural),
        }
    }

    pub fn fixed(width: f32) -> Self {
        Self::new(width, width)
    }
}

#[derive(Clone, Debug, Default)]
pub struct HeaderWidths([WidgetWidth; Widget::ALL.len()]);

impl HeaderWidths {
    pub fn set(&mut self, widget: Widget, width: WidgetWidth) {
        self.0[widget as usize] = width;
    }

    pub fn plan(
        &self,
        window: f32,
        traffic_lights: f32,
        right_inset: f32,
        gap: f32,
        title_gap: f32,
        overflow_width: f32,
    ) -> HeaderPlan {
        use Widget::*;

        let mut plan = HeaderPlan {
            widths: self.0.map(|width| width.natural),
            overflow: Vec::new(),
            overflow_width: 0.,
            gap,
            title_budget: 0.,
        };
        let available = (window - traffic_lights - right_inset).max(0.);
        let needed = |plan: &HeaderPlan| {
            let left = plan.group_width(true);
            let right = plan.group_width(false);
            left + right
                + if left > 0. && right > 0. {
                    plan.gap
                } else {
                    0.
                }
        };
        for widgets in [
            &[Branch][..],
            &[Settings],
            &[Back, Forward],
            &[Debug],
            &[Selector],
            &[Project],
        ] {
            if needed(&plan) <= available {
                break;
            }
            for &widget in widgets {
                let excess = (needed(&plan) - available).max(0.);
                let width = &mut plan.widths[widget as usize];
                let minimum = self.0[widget as usize].minimum;
                *width = (*width - excess).max(minimum);
            }
            if needed(&plan) > available && widgets != [Project] {
                for &widget in widgets {
                    if plan.width(widget) > 0. {
                        plan.overflow.push(widget);
                        plan.widths[widget as usize] = 0.;
                    }
                }
                if !plan.overflow.is_empty() {
                    plan.overflow_width = overflow_width;
                }
            }
        }
        plan.overflow.sort_by_key(|widget| *widget as usize);
        let total = needed(&plan);
        if total > available {
            // Beneath the controls' combined minimum, keep them on one row.
            let scale = available / total;
            plan.widths = plan.widths.map(|width| width * scale);
            plan.gap *= scale;
            plan.overflow_width *= scale;
        }
        plan.title_budget = title_budget(
            window,
            traffic_lights + plan.group_width(true),
            right_inset + plan.group_width(false),
            title_gap,
        );
        plan
    }
}

#[derive(Debug)]
pub struct HeaderPlan {
    widths: [f32; Widget::ALL.len()],
    pub overflow: Vec<Widget>,
    pub overflow_width: f32,
    pub gap: f32,
    pub title_budget: f32,
}

impl HeaderPlan {
    pub fn width(&self, widget: Widget) -> f32 {
        self.widths[widget as usize]
    }

    pub fn group_width(&self, left: bool) -> f32 {
        let widths = Widget::ALL
            .into_iter()
            .filter(|widget| widget.on_left() == left)
            .map(|widget| self.width(widget))
            .chain((!left).then_some(self.overflow_width))
            .filter(|width| *width > 0.);
        let (width, count) = widths.fold((0., 0), |(sum, count), width| (sum + width, count + 1));
        width + self.gap * (count as f32 - 1.).max(0.)
    }
}
pub fn overflow_rows(
    widgets: &[Widget],
    context: &ActionContext,
    branch: Option<&str>,
    branch_clickable: bool,
    config: &str,
    can_edit_configurations: bool,
    debug_disabled_reason: Option<&'static str>,
) -> Vec<Row> {
    widgets
        .iter()
        .filter_map(|widget| {
            let (action, label, handler) = match widget {
                Widget::Branch => (
                    ActionId::Branches,
                    branch.map(|branch| format!("Branch: {branch}…")),
                    branch_clickable,
                ),
                Widget::Back => (ActionId::Back, None, true),
                Widget::Forward => (ActionId::Forward, None, true),
                Widget::Selector => (
                    ActionId::RunConfigurations,
                    Some("Run Configurations…".into()),
                    can_edit_configurations,
                ),
                Widget::Debug => (
                    ActionId::DebugSelected,
                    Some(format!("Debug {config}")),
                    true,
                ),
                Widget::Settings => (ActionId::Settings, None, true),
                Widget::Project | Widget::Run | Widget::Stop => return None,
            };
            let mut row = Row::action(action, context, handler);
            if *widget == Widget::Branch {
                row.enabled = branch_clickable;
            }
            if *widget == Widget::Debug {
                row.disabled_reason = debug_disabled_reason;
            }
            row.label = label;
            Some(row)
        })
        .collect()
}

pub fn project_rows(
    recent: &[PathBuf],
    current: Option<&Path>,
    context: &ActionContext,
    can_switch: bool,
) -> Vec<Row> {
    use ActionId::*;
    let mut rows: Vec<_> = super::recent_projects::menu_paths(recent)
        .iter()
        .map(|path| {
            let mut row = Row::recent_project(path);
            row.annotation = (Some(path.as_path()) == current).then_some("Current");
            row.enabled = can_switch;
            row
        })
        .collect();
    if !rows.is_empty() {
        rows.push(Row::separator());
    }
    rows.extend([
        Row::action(OpenFolder, context, can_switch),
        Row::action(CloneRepository, context, true),
        Row::action(CloseProject, context, can_switch),
        Row::separator(),
        Row::action(RevealInFinder, context, true),
        Row::action(CopyPath, context, true),
    ]);
    rows
}
pub const ADD_CONFIGURATION: &str = "Add Configuration…";

#[derive(Clone, Copy)]
pub struct ToolbarControl {
    pub action: ActionId,
    pub target: &'static str,
    pub icon: Option<&'static str>,
}
pub const CONTROLS: &[ToolbarControl] = &[
    ToolbarControl {
        action: ActionId::RunConfigurations,
        target: "toolbar-configurations",
        icon: None,
    },
    ToolbarControl {
        action: ActionId::RunSelected,
        target: "toolbar-run",
        icon: Some("icons/play.svg"),
    },
    ToolbarControl {
        action: ActionId::Settings,
        target: "toolbar-settings",
        icon: Some("icons/settings.svg"),
    },
    ToolbarControl {
        action: ActionId::DebugSelected,
        target: "toolbar-debug",
        icon: Some("icons/bug.svg"),
    },
    ToolbarControl {
        action: ActionId::Stop,
        target: "toolbar-stop",
        icon: Some("icons/square.svg"),
    },
];
#[cfg(test)]
mod tests {
    use super::*;

    fn widths() -> HeaderWidths {
        use Widget::*;
        let mut widths = HeaderWidths::default();
        for (widget, natural, minimum) in [
            (Project, 220., 72.),
            (Branch, 200., 64.),
            (Selector, 240., 56.),
        ] {
            widths.set(widget, WidgetWidth::new(natural, minimum));
        }
        for widget in [Back, Forward, Run, Debug, Stop, Settings] {
            widths.set(widget, WidgetWidth::fixed(26.));
        }
        widths
    }

    fn plan(window: f32) -> HeaderPlan {
        widths().plan(window, 73., 12., 2., 24., 26.)
    }

    #[test]
    fn everything_fits_at_full_width() {
        let plan = plan(1440.);
        assert!(plan.overflow.is_empty());
        assert!(plan.title_budget > 0.);
        assert_eq!(plan.width(Widget::Branch), 200.);
        assert_eq!(plan.width(Widget::Selector), 240.);
    }

    #[test]
    fn widgets_collapse_in_priority_order_as_the_window_narrows() {
        use Widget::*;
        let mut collapsed = Vec::new();
        let mut truncated_branch = false;
        let mut truncated_selector = false;
        for width in (320..=1440).rev().step_by(20) {
            let plan = plan(width as f32);
            if plan.width(Branch) < 200. {
                assert_eq!(plan.title_budget, 0.);
            }
            truncated_branch |= (64. ..200.).contains(&plan.width(Branch));
            truncated_selector |= (56. ..240.).contains(&plan.width(Selector));
            for widget in &plan.overflow {
                if !collapsed.contains(widget) {
                    collapsed.push(*widget);
                }
            }
        }
        assert!(truncated_branch && truncated_selector);
        assert_eq!(
            collapsed,
            [Branch, Settings, Back, Forward, Debug, Selector]
        );
    }

    #[test]
    fn the_project_chip_truncates_but_never_collapses() {
        let plan = plan(320.);
        assert!((72. ..220.).contains(&plan.width(Widget::Project)));
        assert!(!plan.overflow.contains(&Widget::Project));
    }

    #[test]
    fn run_and_stop_never_collapse() {
        for window in (100..=1440).step_by(20) {
            let plan = plan(window as f32);
            for widget in [Widget::Run, Widget::Stop] {
                assert!(plan.width(widget) > 0.);
                assert!(!plan.overflow.contains(&widget));
            }
        }
    }

    #[test]
    fn planned_widths_never_exceed_the_window_or_cross_the_inset() {
        for window in (100..=1440).step_by(20).map(|width| width as f32) {
            let plan = plan(window);
            let left_end = 73. + plan.group_width(true);
            let right_start = window - 12. - plan.group_width(false);
            assert!(left_end <= right_start + f32::EPSILON * window);
            if plan.title_budget > 0. {
                let title_start = (window - plan.title_budget) / 2.;
                assert!(left_end <= title_start);
                assert!(title_start + plan.title_budget <= right_start);
            }
        }
    }

    #[test]
    fn overflow_lists_collapsed_widgets_in_header_order() {
        use Widget::*;
        assert_eq!(
            plan(320.).overflow,
            [Branch, Back, Forward, Selector, Debug, Settings]
        );
    }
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
        let rows = project_rows(&[], None, &ActionContext::default(), true);
        assert_eq!(
            rows.iter().map(|r| r.action).collect::<Vec<_>>(),
            [
                Some(ActionId::OpenFolder),
                Some(ActionId::CloneRepository),
                Some(ActionId::CloseProject),
                None,
                Some(ActionId::RevealInFinder),
                Some(ActionId::CopyPath)
            ]
        );
        assert_eq!(rows.iter().filter(|r| r.enabled).count(), 4);
        assert!(rows.iter().all(|row| !row.has_submenu()));
    }
    #[test]
    fn run_debug_and_settings_toolbar_controls_are_built() {
        assert_eq!(
            CONTROLS.iter().map(|c| c.action).collect::<Vec<_>>(),
            [
                ActionId::RunConfigurations,
                ActionId::RunSelected,
                ActionId::Settings,
                ActionId::DebugSelected,
                ActionId::Stop
            ]
        );
        for control in CONTROLS {
            assert!(control.action.spec().is_built());
        }
    }
}
