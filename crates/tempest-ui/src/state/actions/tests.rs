use super::*;
use std::collections::HashSet;

fn ready() -> ActionContext {
    ActionContext {
        has_active_tab: true,
        has_selection: true,
        can_undo: true,
        can_redo: true,
        can_go_back: true,
        can_go_forward: true,
        server_ready: true,
        dirty_count: 2,
        tab_count: 2,
        project_visible: true,
        ..Default::default()
    }
}

#[test]
fn every_action_has_a_unique_id_and_title() {
    let mut ids = HashSet::new();
    let mut titles = HashSet::new();
    for spec in ACTIONS {
        assert!(ids.insert(spec.id));
        assert!(!spec.title.is_empty() && titles.insert(spec.title));
        assert!(std::ptr::eq(spec, spec.id.spec()));
    }
}

#[test]
fn no_two_actions_share_a_shortcut() {
    let mut shortcuts = HashSet::new();
    for spec in ACTIONS {
        if let Some(shortcut) = spec.shortcut {
            assert!(shortcuts.insert(shortcut), "{:?}", spec.id);
        }
    }
}

#[test]
fn unbuilt_actions_have_a_future_milestone() {
    for spec in ACTIONS {
        if !spec.is_built() {
            assert!((2..=5).contains(&spec.milestone));
            assert!(!spec.enabled(&ready(), true));
        }
    }
}

#[test]
fn action_with_rule_and_handler_is_enabled_whatever_its_milestone() {
    for milestone in 1..=5 {
        let spec = ActionSpec {
            milestone,
            ..*ActionId::Save.spec()
        };
        assert!(spec.is_built());
        assert!(spec.enabled(&ready(), true));
        assert!(!spec.enabled(&ready(), false));
    }
}

#[test]
fn built_action_tooltip_has_no_milestone_line() {
    for milestone in 1..=5 {
        let spec = ActionSpec {
            milestone,
            ..*ActionId::Save.spec()
        };
        assert_eq!(spec.tooltip_lines(), ["Save (⌘S)"]);
    }
}

#[test]
fn palette_excludes_actions_that_need_a_menu_target() {
    use ActionId::*;
    let excluded: HashSet<_> = [
        ProjectMenu,
        RunConfigurations,
        Open,
        Expand,
        Collapse,
        New,
        NewFolder,
        CopyPath,
        CopyRelativePath,
        RevealInFinder,
        Rename,
        MoveToTrash,
    ]
    .into_iter()
    .collect();
    assert_eq!(
        ACTIONS
            .iter()
            .filter(|spec| !spec.palette_listable)
            .map(|spec| spec.id)
            .collect::<HashSet<_>>(),
        excluded
    );
}

#[test]
fn enabled_rule_table() {
    use ActionId::*;
    let live: HashSet<_> = [
        About,
        Settings,
        KeyboardShortcuts,
        Quit,
        Save,
        SaveAll,
        CloseTab,
        CloseWindow,
        Undo,
        Redo,
        Cut,
        Copy,
        Paste,
        SelectAll,
        Project,
        CommandPalette,
        ZoomIn,
        ZoomOut,
        ActualSize,
        GoToFile,
        RecentFiles,
        GoToLine,
        NextRecentTab,
        PreviousRecentTab,
        Back,
        Forward,
        GoToDefinition,
        ProjectMenu,
        Open,
        Expand,
        Collapse,
        CopyPath,
        CopyRelativePath,
        RevealInFinder,
        CloseOthers,
        CloseAll,
    ]
    .into_iter()
    .collect();
    let always: HashSet<_> = [
        About,
        Settings,
        KeyboardShortcuts,
        Quit,
        CloseWindow,
        Project,
        CommandPalette,
        GoToFile,
        RecentFiles,
        ProjectMenu,
        Open,
        Expand,
        Collapse,
        CopyPath,
        CopyRelativePath,
        RevealInFinder,
    ]
    .into_iter()
    .collect();
    let cases: Vec<(ActionContext, HashSet<ActionId>)> = vec![
        (ready(), live.clone()),
        (ActionContext::default(), always),
        (
            ActionContext {
                dialog_open: true,
                ..ready()
            },
            HashSet::new(),
        ),
        (
            ActionContext {
                read_only: true,
                ..ready()
            },
            live.difference(&[Save, Undo, Redo, Cut, Paste].into_iter().collect())
                .copied()
                .collect(),
        ),
        (
            ActionContext {
                has_active_tab: false,
                ..ready()
            },
            live.difference(
                &[
                    Save,
                    CloseTab,
                    Undo,
                    Redo,
                    Cut,
                    Copy,
                    Paste,
                    SelectAll,
                    GoToDefinition,
                    GoToLine,
                    ZoomIn,
                    ZoomOut,
                    ActualSize,
                    CloseOthers,
                ]
                .into_iter()
                .collect(),
            )
            .copied()
            .collect(),
        ),
        (
            ActionContext {
                large_file: true,
                ..ready()
            },
            live.difference(&[GoToDefinition].into_iter().collect())
                .copied()
                .collect(),
        ),
        (
            ActionContext {
                has_selection: false,
                ..ready()
            },
            live.difference(&[Cut, Copy].into_iter().collect())
                .copied()
                .collect(),
        ),
        (
            ActionContext {
                can_undo: false,
                ..ready()
            },
            live.difference(&[Undo].into_iter().collect())
                .copied()
                .collect(),
        ),
        (
            ActionContext {
                can_redo: false,
                ..ready()
            },
            live.difference(&[Redo].into_iter().collect())
                .copied()
                .collect(),
        ),
        (
            ActionContext {
                can_go_back: false,
                ..ready()
            },
            live.difference(&[Back].into_iter().collect())
                .copied()
                .collect(),
        ),
        (
            ActionContext {
                can_go_forward: false,
                ..ready()
            },
            live.difference(&[Forward].into_iter().collect())
                .copied()
                .collect(),
        ),
        (
            ActionContext {
                server_ready: false,
                ..ready()
            },
            live.difference(&[GoToDefinition].into_iter().collect())
                .copied()
                .collect(),
        ),
        (
            ActionContext {
                dirty_count: 0,
                ..ready()
            },
            live.difference(&[SaveAll].into_iter().collect())
                .copied()
                .collect(),
        ),
        (
            ActionContext {
                tab_count: 0,
                ..ready()
            },
            live.difference(
                &[CloseOthers, CloseAll, NextRecentTab, PreviousRecentTab]
                    .into_iter()
                    .collect(),
            )
            .copied()
            .collect(),
        ),
        (
            ActionContext {
                tab_count: 1,
                ..ready()
            },
            live.difference(&[CloseOthers].into_iter().collect())
                .copied()
                .collect(),
        ),
        (
            ActionContext {
                project_visible: false,
                ..ready()
            },
            live.clone(),
        ),
    ];
    assert_eq!(
        ACTIONS
            .iter()
            .filter(|spec| spec.is_built())
            .map(|spec| spec.id)
            .collect::<HashSet<_>>(),
        live
    );
    for (context, expected) in cases {
        for spec in ACTIONS {
            assert_eq!(
                spec.enabled(&context, true),
                expected.contains(&spec.id),
                "{:?}: {context:?}",
                spec.id
            );
            assert!(
                !spec.enabled(&context, false),
                "handler missing: {:?}",
                spec.id
            );
        }
    }
}

#[test]
fn shortcut_text_uses_glyphs_in_modifier_order() {
    assert_eq!(
        Shortcut {
            key: "k",
            modifiers: CMD | SHIFT | ALT | CTRL
        }
        .text(),
        "⌃⌥⇧⌘K"
    );
    assert_eq!(ActionId::SaveAll.spec().shortcut.unwrap().text(), "⌥⌘S");
    assert_eq!(ActionId::Redo.spec().shortcut.unwrap().text(), "⇧⌘Z");
    assert_eq!(ActionId::Back.spec().shortcut.unwrap().text(), "⌘[");
    assert_eq!(ActionId::Terminal.spec().shortcut.unwrap().text(), "⌥F12");
    assert_eq!(
        ActionId::GoToDefinition.spec().shortcut.unwrap().text(),
        "F12"
    );
    assert_eq!(
        ActionId::Settings.spec().shortcut.unwrap().keystroke(),
        "cmd-,"
    );
    assert_eq!(
        Shortcut {
            key: "k",
            modifiers: CMD | SHIFT | ALT | CTRL
        }
        .keystroke(),
        "ctrl-alt-shift-cmd-k"
    );
}

#[test]
fn tooltip_lines_for_live_and_future_actions() {
    assert_eq!(ActionId::Back.spec().tooltip_lines(), ["Back (⌘[)"]);
    assert_eq!(
        ActionId::Run.spec().tooltip_lines(),
        ["Run (⌘4)", "Coming in milestone 4"]
    );
    assert_eq!(
        ActionId::Settings.spec().tooltip_lines(),
        ["Settings… (⌘,)"]
    );
    assert_eq!(
        ActionId::RunConfigurations.spec().tooltip_lines(),
        ["Run configurations", "Coming in milestone 4"]
    );
    assert_eq!(ActionId::About.spec().tooltip_lines(), ["About Tempest"]);
}

#[test]
fn every_id_named_by_a_menu_toolbar_or_stripe_spec_is_in_the_table() {
    use ActionId::*;
    let expected: HashSet<_> = [
        About,
        Settings,
        Quit,
        NewFile,
        OpenFolder,
        OpenRecent,
        Save,
        SaveAll,
        CloseTab,
        CloseWindow,
        Undo,
        Redo,
        Cut,
        Copy,
        Paste,
        SelectAll,
        Find,
        FindNext,
        Replace,
        ToggleComment,
        Project,
        Structure,
        Git,
        Problems,
        Terminal,
        Run,
        Debug,
        CommandPalette,
        ZoomIn,
        ZoomOut,
        ActualSize,
        Back,
        Forward,
        GoToDefinition,
        GoToFile,
        GoToLine,
        RecentFiles,
        NextRecentTab,
        PreviousRecentTab,
        NextProblem,
        KeyboardShortcuts,
        ProjectMenu,
        RunConfigurations,
        Open,
        Expand,
        Collapse,
        New,
        NewFolder,
        CopyPath,
        CopyRelativePath,
        RevealInFinder,
        Rename,
        MoveToTrash,
        CloseOthers,
        CloseAll,
    ]
    .into_iter()
    .collect();
    assert_eq!(
        ACTIONS.iter().map(|spec| spec.id).collect::<HashSet<_>>(),
        expected
    );
    assert_eq!(CloseTab.spec().context_title, Some("Close"));
    assert_eq!(NewFile.spec().context_title, Some("File…"));
    assert_eq!(NewFolder.spec().context_title, Some("Folder…"));
    assert_eq!(Find.spec().context_title, Some("Find"));
}
