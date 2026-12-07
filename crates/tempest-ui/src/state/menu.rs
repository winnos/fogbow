//! Context-menu decisions and geometry shared by every in-window menu.
use super::{
    actions::{ActionContext, ActionId},
    dock::{Side, ToolWindowId},
    tooltip::Rect,
};
use std::path::{Path, PathBuf};

#[derive(Clone, Debug)]
pub struct Row {
    pub action: Option<ActionId>,
    pub enabled: bool,
    pub children: Vec<Row>,
    pub label: Option<String>,
    pub project_path: Option<PathBuf>,
    pub parent_label: Option<String>,
    pub choice: Option<usize>,
    pub configuration: Option<usize>,
    pub annotation: Option<&'static str>,
    pub checked: bool,
    pub disabled_reason: Option<&'static str>,
    pub disabled_reason_detail: Option<String>,
    stripe: Option<StripeCommand>,
}
impl Row {
    pub fn action(action: ActionId, context: &ActionContext, handler: bool) -> Self {
        Self {
            action: Some(action),
            enabled: action.spec().enabled(context, handler),
            children: vec![],
            label: None,
            project_path: None,
            parent_label: None,
            choice: None,
            configuration: None,
            annotation: None,
            checked: false,
            disabled_reason: None,
            disabled_reason_detail: None,
            stripe: None,
        }
    }
    pub fn separator() -> Self {
        Self {
            action: None,
            enabled: false,
            children: vec![],
            label: None,
            project_path: None,
            parent_label: None,
            choice: None,
            configuration: None,
            annotation: None,
            checked: false,
            disabled_reason: None,
            disabled_reason_detail: None,
            stripe: None,
        }
    }
    pub fn recent_project(path: &Path) -> Self {
        let (name, parent_label) =
            super::recent_projects::parts(path, std::env::home_dir().as_deref());
        Self {
            enabled: true,
            label: Some(name),
            project_path: Some(path.to_owned()),
            parent_label,
            ..Self::separator()
        }
    }
    pub fn choice(label: String, value: usize) -> Self {
        Self {
            enabled: true,
            label: Some(label),
            choice: Some(value),
            ..Self::separator()
        }
    }
    pub fn configuration(
        label: String,
        index: usize,
        temporary: bool,
        disabled_reason: Option<&'static str>,
    ) -> Self {
        Self {
            label: Some(label),
            configuration: Some(index),
            annotation: temporary.then_some("Temporary"),
            enabled: disabled_reason.is_none(),
            disabled_reason,
            ..Self::separator()
        }
    }

    pub fn is_separator(&self) -> bool {
        self.action.is_none()
            && self.project_path.is_none()
            && self.choice.is_none()
            && self.configuration.is_none()
            && self.stripe.is_none()
            && self.children.is_empty()
    }

    pub fn title(&self) -> &str {
        self.label.as_deref().unwrap_or_else(|| {
            self.action
                .map_or("", |id| id.spec().context_title.unwrap_or(id.spec().title))
        })
    }
    pub fn has_submenu(&self) -> bool {
        !self.children.is_empty() || self.action == Some(ActionId::OpenRecent)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StripeCommand {
    Hide(Side),
    Move(ToolWindowId, Side),
}

pub fn stripe_rows(id: ToolWindowId, side: Side, showing: bool) -> Vec<Row> {
    let mut rows = Vec::new();
    if showing {
        rows.push(Row {
            label: Some("Hide".into()),
            enabled: true,
            stripe: Some(StripeCommand::Hide(side)),
            ..Row::separator()
        });
    }
    rows.push(Row {
        label: Some("Move to".into()),
        enabled: true,
        children: Side::ALL
            .into_iter()
            .zip(["Left", "Right", "Bottom"])
            .map(|(target, title)| Row {
                label: Some(title.into()),
                enabled: target != side,
                stripe: Some(StripeCommand::Move(id, target)),
                ..Row::separator()
            })
            .collect(),
        ..Row::separator()
    });
    rows
}
pub fn tree_rows(folder: bool, expanded: bool) -> Vec<Row> {
    use ActionId::*;
    let c = ActionContext {
        tree_item_selected: true,
        ..ActionContext::default()
    };
    let a = |id| Row::action(id, &c, true);
    let mut new = a(New);
    new.children = vec![a(NewFile), a(NewFolder)];
    let mut rows = vec![
        a(if folder {
            if expanded { Collapse } else { Expand }
        } else {
            Open
        }),
        Row::separator(),
        new,
        Row::separator(),
        a(CopyPath),
        a(CopyRelativePath),
        a(RevealInFinder),
        Row::separator(),
        a(Rename),
        a(MoveFile),
        a(CopyFile),
        a(MoveToTrash),
    ];
    if !folder {
        rows.push(a(SafeDelete));
        rows.push(a(ToggleBookmark));
    }
    rows
}
pub fn relative_path(root: &Path, path: &Path) -> Option<PathBuf> {
    path.strip_prefix(root).ok().map(Path::to_owned)
}
pub fn editor_rows(context: &ActionContext) -> Vec<Row> {
    use ActionId::*;
    vec![
        Row::action(GoToDefinition, context, true),
        Row::separator(),
        Row::action(Cut, context, true),
        Row::action(Copy, context, true),
        Row::action(Paste, context, true),
        Row::action(PasteFromHistory, context, true),
        Row::action(FindUsages, context, true),
        Row::action(SurroundWith, context, true),
        Row::action(ToggleBookmark, context, true),
        Row::action(ToggleBookmarkWithMnemonic, context, true),
        Row::action(AskAgentAboutSelection, context, true),
    ]
}
pub fn tab_rows(context: &ActionContext) -> Vec<Row> {
    use ActionId::*;
    let mut rows = vec![
        Row::action(CloseTab, context, true),
        Row::action(CloseOthers, context, true),
        Row::action(CloseAll, context, true),
        Row::separator(),
        Row::action(CopyPath, context, true),
        Row::separator(),
        Row::action(SplitRight, context, true),
        Row::action(SplitDown, context, true),
        Row::action(SplitAndMoveRight, context, true),
        Row::action(SplitAndMoveDown, context, true),
    ];
    if context.editor_group_count > 1 {
        rows.extend(
            [MoveTabToOtherSplit, Unsplit, UnsplitAll].map(|id| Row::action(id, context, true)),
        );
    }
    rows
}

pub fn editor_context_selection(
    selection: tempest_text::Selection,
    byte: usize,
) -> tempest_text::Selection {
    if selection.range().contains(&byte) {
        selection
    } else {
        tempest_text::Selection {
            anchor: byte,
            head: byte,
        }
    }
}
#[derive(Clone, Debug)]
pub struct Level {
    pub rows: Vec<Row>,
    pub highlighted: Option<usize>,
}
#[derive(Clone, Debug)]
pub struct MenuState {
    pub levels: Vec<Level>,
    hover: Option<(usize, usize, u64)>,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Effect {
    None,
    Run(ActionId),
    OpenRecent(PathBuf),
    Close,
    Pick(usize),
    SelectConfiguration(usize),
    Stripe(StripeCommand),
}
impl MenuState {
    pub fn new(rows: Vec<Row>) -> Self {
        Self {
            levels: vec![Level {
                rows,
                highlighted: None,
            }],
            hover: None,
        }
    }
    pub fn hover(&mut self, depth: usize, row: Option<usize>, now: u64) {
        let Some(level) = self.levels.get_mut(depth) else {
            return;
        };
        let enabled = row.filter(|i| level.rows.get(*i).is_some_and(|r| r.enabled));
        if level.highlighted != enabled {
            self.levels.truncate(depth + 1);
        }
        self.levels[depth].highlighted = enabled;
        if self.hover.map(|(d, i, _)| (d, i)) != enabled.map(|i| (depth, i)) {
            self.hover = enabled.map(|i| (depth, i, now));
        }
    }
    pub fn tick(&mut self, now: u64, delay: u64) {
        if let Some((depth, row, since)) = self.hover
            && now.saturating_sub(since) >= delay
            && self
                .levels
                .get(depth)
                .is_some_and(|l| l.highlighted == Some(row))
        {
            self.open_submenu(depth, row);
        }
    }
    fn open_submenu(&mut self, depth: usize, row: usize) {
        let item = &self.levels[depth].rows[row];
        if item.enabled && item.has_submenu() && self.levels.len() == depth + 1 {
            let rows = item.children.clone();
            let highlighted = rows.iter().position(|r| r.enabled);
            self.levels.push(Level { rows, highlighted });
        }
    }
    pub fn activate(&mut self, depth: usize, row: usize) -> Effect {
        let Some(item) = self.levels.get(depth).and_then(|l| l.rows.get(row)) else {
            return Effect::None;
        };
        if !item.enabled {
            return Effect::None;
        }
        if item.has_submenu() {
            self.hover(depth, Some(row), 0);
            self.open_submenu(depth, row);
            Effect::None
        } else if let Some(path) = &item.project_path {
            Effect::OpenRecent(path.clone())
        } else if let Some(choice) = item.choice {
            Effect::Pick(choice)
        } else if let Some(index) = item.configuration {
            Effect::SelectConfiguration(index)
        } else if let Some(command) = item.stripe {
            Effect::Stripe(command)
        } else {
            item.action.map_or(Effect::None, Effect::Run)
        }
    }
    pub fn key(&mut self, key: &str) -> Effect {
        let depth = self.levels.len() - 1;
        match key {
            "escape" => return Effect::Close,
            "left" if depth > 0 => {
                self.levels.pop();
                self.hover = None;
            }
            "up" | "down" => {
                let level = &mut self.levels[depth];
                let count = level.rows.len();
                for step in 1..=count {
                    let index = if key == "down" {
                        level.highlighted.map_or(step - 1, |i| (i + step) % count)
                    } else {
                        (level.highlighted.unwrap_or(0) + count - step) % count
                    };
                    if level.rows[index].enabled {
                        level.highlighted = Some(index);
                        self.hover = None;
                        break;
                    }
                }
            }
            "right" | "enter" => {
                if let Some(row) = self.levels[depth].highlighted {
                    if key == "enter" {
                        return self.activate(depth, row);
                    }
                    self.open_submenu(depth, row);
                }
            }
            _ => (),
        }
        Effect::None
    }
}

/// Flip about the pointer/parent, then avoid the protected tree label.
pub fn place(
    anchor: Rect,
    panel: [f32; 2],
    viewport: [f32; 2],
    margin: f32,
    protected: Option<Rect>,
    widget: bool,
) -> [f32; 2] {
    let [width, height] = panel;
    let mut x = anchor.x;
    let mut y = if widget {
        anchor.y + anchor.height
    } else {
        anchor.y
    };
    if x + width > viewport[0] - margin {
        x = if widget {
            anchor.x + anchor.width - width
        } else {
            anchor.x - anchor.width - width
        };
    }
    if y + height > viewport[1] - margin {
        y = anchor.y - height;
    }
    x = x.clamp(margin, (viewport[0] - margin - width).max(margin));
    y = y.clamp(margin, (viewport[1] - margin - height).max(margin));
    if let Some(label) = protected
        && x < label.x + label.width
        && x + width > label.x
        && y < label.y + label.height
        && y + height > label.y
    {
        let right = label.x + label.width + margin;
        if right + width <= viewport[0] - margin {
            x = right;
        } else if label.x - margin - width >= margin {
            x = label.x - margin - width;
        } else if label.y + label.height + margin + height <= viewport[1] - margin {
            y = label.y + label.height + margin;
        } else {
            y = (label.y - margin - height).max(margin);
        }
    }
    [x, y]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn constructors_leave_rows_unchecked() {
        let rows = [
            Row::action(ActionId::TogglePowerSave, &ActionContext::default(), true),
            Row::separator(),
            Row::recent_project(Path::new("/recent/project")),
            Row::choice("Choice".into(), 0),
            Row::configuration("Temporary configuration".into(), 0, true, None),
        ];
        assert!(rows.iter().all(|row| !row.checked));
    }
    #[test]
    fn editor_menu_rows_and_their_enabled_state() {
        let ready = ActionContext {
            editor_focused: true,
            editor_region: true,
            has_active_tab: true,
            has_selection: true,
            server_ready: true,
            can_references: true,
            script_document: true,
            ..Default::default()
        };
        for (context, enabled) in [
            (
                ready,
                [
                    true, false, true, true, true, true, true, true, false, false,
                ],
            ),
            (
                ActionContext {
                    read_only: true,
                    ..ready
                },
                [
                    true, false, false, true, false, false, true, false, false, false,
                ],
            ),
            (
                ActionContext {
                    has_selection: false,
                    ..ready
                },
                [
                    true, false, true, true, true, true, true, true, false, false,
                ],
            ),
            (
                ActionContext {
                    server_ready: false,
                    ..ready
                },
                [
                    false, false, true, true, true, true, false, true, false, false,
                ],
            ),
            (
                ActionContext {
                    large_file: true,
                    ..ready
                },
                [
                    false, false, true, true, true, true, false, true, false, false,
                ],
            ),
            (
                ActionContext {
                    can_references: false,
                    ..ready
                },
                [
                    true, false, true, true, true, true, false, true, false, false,
                ],
            ),
            (
                ActionContext {
                    script_document: false,
                    ..ready
                },
                [
                    true, false, true, true, true, true, true, false, false, false,
                ],
            ),
            (
                ActionContext {
                    bookmark_target: true,
                    ..ready
                },
                [true, false, true, true, true, true, true, true, true, true],
            ),
        ] {
            let rows = editor_rows(&context);
            assert_eq!(
                rows.iter().map(|row| row.action).collect::<Vec<_>>(),
                [
                    Some(ActionId::GoToDefinition),
                    None,
                    Some(ActionId::Cut),
                    Some(ActionId::Copy),
                    Some(ActionId::Paste),
                    Some(ActionId::PasteFromHistory),
                    Some(ActionId::FindUsages),
                    Some(ActionId::SurroundWith),
                    Some(ActionId::ToggleBookmark),
                    Some(ActionId::ToggleBookmarkWithMnemonic),
                    Some(ActionId::AskAgentAboutSelection),
                ]
            );
            assert_eq!(
                rows.iter().map(|row| row.enabled).collect::<Vec<_>>(),
                enabled.into_iter().chain([false]).collect::<Vec<_>>()
            );
            assert!(
                rows.iter()
                    .all(|row| row.action.is_none_or(|id| id.spec().is_built()))
            );
            let mut menu = MenuState::new(rows);
            for i in 0..enabled.len() {
                menu.hover(0, Some(i), 0);
                assert_eq!(menu.levels[0].highlighted, enabled[i].then_some(i));
            }
        }
    }
    #[test]
    fn context_click_preserves_direction_only_inside_the_selection() {
        use tempest_text::Selection;
        for selection in [
            Selection { anchor: 2, head: 5 },
            Selection { anchor: 5, head: 2 },
        ] {
            for byte in 0..8 {
                let expected = if (2..5).contains(&byte) {
                    selection
                } else {
                    Selection {
                        anchor: byte,
                        head: byte,
                    }
                };
                assert_eq!(editor_context_selection(selection, byte), expected);
            }
        }
    }
    #[test]
    fn menu_keys_skip_disabled_rows() {
        let mut m = MenuState::new(tree_rows(false, false));
        for expected in [
            ActionId::Open,
            ActionId::New,
            ActionId::CopyPath,
            ActionId::CopyRelativePath,
            ActionId::RevealInFinder,
            ActionId::Rename,
            ActionId::MoveFile,
            ActionId::CopyFile,
            ActionId::MoveToTrash,
            ActionId::SafeDelete,
            ActionId::Open,
        ] {
            m.key("down");
            let i = m.levels[0].highlighted.unwrap();
            assert_eq!(m.levels[0].rows[i].action, Some(expected));
        }
        m.key("up");
        assert_eq!(m.key("enter"), Effect::Run(ActionId::SafeDelete));
        m.key("up");
        assert_eq!(m.key("enter"), Effect::Run(ActionId::MoveToTrash));
    }
    #[test]
    fn a_disabled_row_is_never_highlighted() {
        let mut rows = tree_rows(false, false);
        let mut disabled = Row::action(ActionId::New, &ActionContext::default(), false);
        disabled.children = std::mem::take(&mut rows[2].children);
        rows[2] = disabled;
        let mut m = MenuState::new(rows);
        m.hover(0, Some(2), 0);
        assert_eq!(m.levels[0].highlighted, None);
        assert_eq!(m.activate(0, 2), Effect::None);
        m.tick(1000, 150);
        assert_eq!(m.levels.len(), 1);
    }
    #[test]
    fn a_labelled_choice_picks_its_value() {
        let mut menu = MenuState::new(vec![Row::separator(), Row::choice("web".into(), 7)]);
        menu.key("down");
        assert_eq!(menu.levels[0].highlighted, Some(1));
        assert_eq!(menu.levels[0].rows[1].title(), "web");
        assert_eq!(menu.key("enter"), Effect::Pick(7));
        assert_eq!(menu.activate(0, 1), Effect::Pick(7));
    }
    #[test]
    fn submenu_opens_after_the_delay_or_on_right_arrow_and_closes_on_left() {
        let mut row = Row::action(ActionId::Open, &ActionContext::default(), true);
        row.children = vec![Row::action(
            ActionId::CopyPath,
            &ActionContext::default(),
            true,
        )];
        let mut m = MenuState::new(vec![row]);
        m.hover(0, Some(0), 0);
        m.tick(149, 150);
        assert_eq!(m.levels.len(), 1);
        m.tick(150, 150);
        assert_eq!(m.levels.len(), 2);
        m.key("left");
        assert_eq!(m.levels.len(), 1);
        m.key("right");
        assert_eq!(m.levels.len(), 2);
        assert_eq!(m.key("enter"), Effect::Run(ActionId::CopyPath));
        assert_eq!(m.key("escape"), Effect::Close);
    }
    #[test]
    fn menu_flips_to_stay_inside_the_window() {
        let r = Rect {
            x: 990.,
            y: 790.,
            width: 0.,
            height: 0.,
        };
        assert_eq!(
            place(r, [220., 200.], [1000., 800.], 8., None, false),
            [770., 590.]
        );
        assert_eq!(
            place(
                Rect {
                    x: 900.,
                    y: 100.,
                    width: 200.,
                    height: 0.
                },
                [220., 200.],
                [1000., 800.],
                8.,
                None,
                false
            ),
            [480., 100.]
        );
        let label = Rect {
            x: 50.,
            y: 100.,
            width: 200.,
            height: 24.,
        };
        assert_eq!(
            place(
                Rect {
                    x: 100.,
                    y: 110.,
                    ..Rect::default()
                },
                [220., 200.],
                [1000., 800.],
                8.,
                Some(label),
                false
            ),
            [258., 110.]
        );
    }
    #[test]
    fn tree_menu_rows_for_a_file_and_for_a_folder() {
        for (dir, expanded, first) in [
            (false, false, ActionId::Open),
            (true, false, ActionId::Expand),
            (true, true, ActionId::Collapse),
        ] {
            let rows = tree_rows(dir, expanded);
            assert_eq!(
                rows.iter().map(|r| r.action).collect::<Vec<_>>(),
                [
                    Some(first),
                    None,
                    Some(ActionId::New),
                    None,
                    Some(ActionId::CopyPath),
                    Some(ActionId::CopyRelativePath),
                    Some(ActionId::RevealInFinder),
                    None,
                    Some(ActionId::Rename),
                    Some(ActionId::MoveFile),
                    Some(ActionId::CopyFile),
                    Some(ActionId::MoveToTrash)
                ]
                .into_iter()
                .chain((!dir).then_some(Some(ActionId::SafeDelete)))
                .chain((!dir).then_some(Some(ActionId::ToggleBookmark)))
                .collect::<Vec<_>>()
            );
            assert_eq!(
                rows.iter().filter(|r| r.enabled).count(),
                9 + usize::from(!dir)
            );
            assert_eq!(
                rows[2].children.iter().map(Row::title).collect::<Vec<_>>(),
                ["File…", "Folder…"]
            );
        }
    }
    #[test]
    fn relative_path_is_relative_to_the_project_root() {
        assert_eq!(
            relative_path(
                Path::new("/tmp/Dự án thử"),
                Path::new("/tmp/Dự án thử/src/kiểu.ts")
            ),
            Some(PathBuf::from("src/kiểu.ts"))
        );
        assert!(
            relative_path(Path::new("/tmp/project"), Path::new("/tmp/elsewhere/a.ts")).is_none()
        );
    }
}
