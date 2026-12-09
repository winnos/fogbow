use super::*;
use std::collections::HashSet;

fn ready() -> ActionContext {
    ActionContext {
        editor_focused: true,
        has_comment_token: true,
        selection_count: 2,
        has_active_tab: true,
        has_selection: true,
        document_writable: true,
        document_has_selection: true,
        find_open: true,
        replace_open: true,
        can_undo: true,
        can_redo: true,
        can_go_back: true,
        can_go_to_edit: true,
        can_go_forward: true,
        server_ready: true,
        server_connected: true,
        can_hover: true,
        can_signature: true,
        can_complete: true,
        can_type_definition: true,
        can_implementation: true,
        can_document_symbols: true,
        can_workspace_symbols: true,
        has_problems: true,
        server_restartable: true,
        typescript_serves_active_document: true,
        dirty_count: 2,
        tab_count: 2,
        project_visible: true,
        editor_region: true,
        ..Default::default()
    }
}

#[test]
fn show_hover_is_disabled_for_a_large_document_with_a_ready_server() {
    let mut context = ready();
    context.selection_count = 1;
    assert!(ActionId::ShowHover.spec().enabled(&context, true));
    context.large_file = true;
    assert!(!ActionId::ShowHover.spec().enabled(&context, true));
}
#[test]
fn language_fields_default_to_false_and_survive_the_line_input_override() {
    let flags = |c: ActionContext| {
        [
            c.can_hover,
            c.can_signature,
            c.can_type_definition,
            c.can_implementation,
            c.can_document_symbols,
            c.can_workspace_symbols,
            c.has_problems,
            c.server_restartable,
            c.typescript_serves_active_document,
        ]
    };
    assert_eq!(flags(ActionContext::default()), [false; 9]);
    let mut context = ready();
    super::super::find::line_action_context(&mut context, Some(&Default::default()));
    assert_eq!(flags(context), [true; 9]);
}

#[test]
fn restart_is_built_palette_only_and_uses_its_availability_field() {
    let spec = ActionId::RestartLanguageServer.spec();
    assert!(spec.is_built() && spec.palette_listable);
    assert!(spec.shortcut.is_none());
    let mut context = ready();
    assert!(spec.enabled(&context, true));
    context.server_restartable = false;
    assert!(!spec.enabled(&context, true));
    context.server_restartable = true;
    context.typescript_serves_active_document = false;
    assert!(!spec.enabled(&context, true));
    for context in [
        ActionContext {
            popup_open: true,
            ..ready()
        },
        ActionContext {
            dialog_open: true,
            ..ready()
        },
    ] {
        assert!(!spec.enabled(&context, true));
    }
    assert!(!spec.enabled(&ready(), false));
}

#[test]
fn document_writable_ignores_the_single_line_input_override() {
    for document_writable in [false, true] {
        let mut context = ActionContext {
            document_writable,
            read_only: !document_writable,
            ..Default::default()
        };
        super::super::find::line_action_context(&mut context, Some(&Default::default()));
        assert!(context.has_active_tab && !context.read_only);
        assert_eq!(context.document_writable, document_writable);
    }
}

#[test]
fn document_has_selection_ignores_the_single_line_input_override() {
    let mut input = super::super::line_input::LineInput::default();
    input.buffer = fogbow_text::Buffer::new("query");
    for document_has_selection in [false, true] {
        for selected in [false, true] {
            input.selections = fogbow_text::SelectionSet {
                selections: vec![fogbow_text::Selection {
                    anchor: 0,
                    head: if selected { 5 } else { 0 },
                }],
            };
            let mut context = ActionContext {
                document_has_selection,
                has_selection: document_has_selection,
                ..Default::default()
            };
            super::super::find::line_action_context(&mut context, Some(&input));
            assert_eq!(context.has_selection, selected);
            assert_eq!(context.document_has_selection, document_has_selection);
        }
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
        CollapseSelections,
        MoveLeft,
        SelectLeft,
        MoveRight,
        SelectRight,
        MoveUp,
        SelectUp,
        MoveDown,
        SelectDown,
        MoveWordLeft,
        SelectWordLeft,
        MoveWordRight,
        SelectWordRight,
        MoveToLineStart,
        SelectToLineStart,
        MoveToLineEnd,
        SelectToLineEnd,
        MoveToDocumentStart,
        SelectToDocumentStart,
        MoveToDocumentEnd,
        SelectToDocumentEnd,
        DeleteLeft,
        DeleteRight,
        DeleteWordLeft,
        DeleteToLineStart,
        InsertNewline,
        Indent,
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
        OpenRecent,
        CloseTerminalSession,
        ClearTerminal,
        TerminalCopy,
        TerminalPaste,
        TerminalSelectAll,
        NextDockTab,
        PreviousDockTab,
        ExtractVariable,
        ExtractConstant,
        ExtractFunction,
        ExtractTypeAlias,
        ExtractInterface,
        InlineSymbol,
        ConvertExport,
        ConvertParametersToObject,
        MoveFile,
        CopyFile,
        OpenInOtherSplit,
        MoveSymbol,
        TypeScriptServerMenu,
        IntroduceField,
        ChangeSignature,
        SafeDelete,
        ExtractComponent,
        ConvertToFunctionComponent,
        ConvertToClassComponent,
        WebLanguageServerMenu,
        JumpToBookmark0,
        JumpToBookmark1,
        JumpToBookmark2,
        JumpToBookmark3,
        JumpToBookmark4,
        JumpToBookmark5,
        JumpToBookmark6,
        JumpToBookmark7,
        JumpToBookmark8,
        JumpToBookmark9,
        CopyRustAnalyzerInstallCommand,
        CopyAgentInstallCommand,
    ]
    .into_iter()
    .collect();
    assert_eq!(
        ACTIONS
            .iter()
            .filter(|spec| !spec.palette_listable && !FRAMEWORK_PACKAGE_ACTIONS.contains(&spec.id))
            .map(|spec| spec.id)
            .collect::<HashSet<_>>(),
        excluded
    );
}

fn enabled_rule_cases() -> (HashSet<ActionId>, Vec<(ActionContext, HashSet<ActionId>)>) {
    use ActionId::*;
    let live: HashSet<_> = [
        TriggerCompletion,
        NextProblem,
        PreviousProblem,
        Replace,
        Find,
        FindNext,
        FindPrevious,
        ToggleFindCaseSensitive,
        ToggleFindWholeWord,
        ToggleFindRegex,
        ToggleFindInSelection,
        SelectAllMatches,
        ReplaceOne,
        ReplaceAll,
        LastEditLocation,
        ReindentLines,
        ToggleBlockComment,
        ToggleComment,
        Fold,
        Unfold,
        FoldAll,
        UnfoldAll,
        MoveToMatchingBracket,
        MoveToBlockStart,
        MoveToBlockEnd,
        ExpandSelection,
        ShrinkSelection,
        Outdent,
        MoveLineUp,
        MoveLineDown,
        DuplicateLine,
        DeleteLine,
        NewLineBelow,
        NewLineAbove,
        CopyReference,
        SelectNextOccurrence,
        SelectAllOccurrences,
        UnselectLastOccurrence,
        SkipOccurrence,
        CollapseSelections,
        AddCaretAbove,
        AddCaretBelow,
        AddCaretsToLineEnds,
        MoveLeft,
        SelectLeft,
        MoveRight,
        SelectRight,
        MoveUp,
        SelectUp,
        MoveDown,
        SelectDown,
        MoveWordLeft,
        SelectWordLeft,
        MoveWordRight,
        SelectWordRight,
        MoveToLineStart,
        SelectToLineStart,
        MoveToLineEnd,
        SelectToLineEnd,
        MoveToDocumentStart,
        SelectToDocumentStart,
        MoveToDocumentEnd,
        SelectToDocumentEnd,
        DeleteLeft,
        DeleteRight,
        DeleteWordLeft,
        DeleteToLineStart,
        InsertNewline,
        Indent,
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
        FileStructure,
        GoToSymbol,
        NextRecentTab,
        PreviousRecentTab,
        Back,
        Forward,
        GoToDefinition,
        GoToTypeDefinition,
        GoToImplementation,
        RestartLanguageServer,
        ProjectMenu,
        Open,
        Expand,
        Collapse,
        CopyPath,
        CopyRelativePath,
        RevealInFinder,
        NewFile,
        New,
        NewFolder,
        Rename,
        MoveToTrash,
        OpenFolder,
        OpenRecent,
        SelectTypeScriptVersion,
        CloseOthers,
        CloseAll,
        Terminal,
        Run,
        NewTerminalSession,
        NpmScripts,
        EditConfigurations,
        RunConfigurations,
        Services,
        CloneRepository,
        FindToolWindow,
        SearchEverywhere,
        Debug,
        Tests,
        Problems,
        CallHierarchyWindow,
        Structure,
        RecentLocations,
        ToggleInlayHints,
        QuickDefinition,
        PreviousMember,
        NextMember,
        SelectToPreviousMember,
        SelectToNextMember,
        SelectToBlockStart,
        SelectToBlockEnd,
        CompleteStatement,
        ColumnSelectionMode,
        PasteSimple,
        CyclicExpandWord,
        CyclicExpandWordBackward,
        PasteFromHistory,
        TypeScriptServerSettings,
        CodeStyleSettings,
        PostfixTemplateSettings,
        WebLanguageSettings,
        Coverage,
        Bookmarks,
        TodoWindow,
        ToggleNavigationBar,
        ToggleFullScreen,
        QuickSwitch,
        RustSettings,
        AgentChat,
        AgentsSettings,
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
        NewFile,
        New,
        NewFolder,
        Rename,
        MoveToTrash,
        OpenFolder,
        OpenRecent,
        SelectTypeScriptVersion,
        Terminal,
        Run,
        NewTerminalSession,
        NpmScripts,
        EditConfigurations,
        RunConfigurations,
        Services,
        CloneRepository,
        FindToolWindow,
        SearchEverywhere,
        Debug,
        Tests,
        Problems,
        CallHierarchyWindow,
        Structure,
        RecentLocations,
        TypeScriptServerSettings,
        CodeStyleSettings,
        PostfixTemplateSettings,
        WebLanguageSettings,
        Coverage,
        Bookmarks,
        TodoWindow,
        ToggleNavigationBar,
        ToggleFullScreen,
        QuickSwitch,
        RustSettings,
        AgentChat,
        AgentsSettings,
    ]
    .into_iter()
    .collect();
    let cases = vec![
        (ready(), live.clone()),
        (
            ActionContext {
                can_soft_wrap: true,
                ..ready()
            },
            live.iter().copied().chain([ToggleSoftWrap]).collect(),
        ),
        (
            ActionContext {
                can_split: true,
                editor_group_count: 2,
                editor_group_tab_count: Some(2),
                ..Default::default()
            },
            always
                .iter()
                .copied()
                .chain([
                    SplitRight,
                    SplitDown,
                    FocusNextSplit,
                    FocusPreviousSplit,
                    SplitAndMoveRight,
                    SplitAndMoveDown,
                    MoveTabToOtherSplit,
                    Unsplit,
                    UnsplitAll,
                ])
                .collect(),
        ),
        (
            ActionContext {
                editor_group_count: 2,
                composing: true,
                ..Default::default()
            },
            always.clone(),
        ),
        (
            ActionContext {
                can_complete: false,
                ..ready()
            },
            live.difference(&[TriggerCompletion].into_iter().collect())
                .copied()
                .collect(),
        ),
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
            live.difference(
                &[
                    TriggerCompletion,
                    ReindentLines,
                    ToggleBlockComment,
                    ToggleComment,
                    Outdent,
                    MoveLineUp,
                    MoveLineDown,
                    DuplicateLine,
                    DeleteLine,
                    NewLineBelow,
                    NewLineAbove,
                    Save,
                    Undo,
                    Redo,
                    Cut,
                    Paste,
                    DeleteLeft,
                    DeleteRight,
                    DeleteWordLeft,
                    DeleteToLineStart,
                    InsertNewline,
                    Indent,
                    CompleteStatement,
                    PasteSimple,
                    CyclicExpandWord,
                    CyclicExpandWordBackward,
                    PasteFromHistory,
                ]
                .into_iter()
                .collect(),
            )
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
                    TriggerCompletion,
                    ReindentLines,
                    ToggleBlockComment,
                    ToggleComment,
                    Fold,
                    Unfold,
                    FoldAll,
                    UnfoldAll,
                    MoveToMatchingBracket,
                    MoveToBlockStart,
                    MoveToBlockEnd,
                    ExpandSelection,
                    ShrinkSelection,
                    Outdent,
                    MoveLineUp,
                    MoveLineDown,
                    DuplicateLine,
                    DeleteLine,
                    NewLineBelow,
                    NewLineAbove,
                    CopyReference,
                    SelectNextOccurrence,
                    SelectAllOccurrences,
                    UnselectLastOccurrence,
                    SkipOccurrence,
                    CollapseSelections,
                    AddCaretAbove,
                    AddCaretBelow,
                    AddCaretsToLineEnds,
                    MoveLeft,
                    SelectLeft,
                    MoveRight,
                    SelectRight,
                    MoveUp,
                    SelectUp,
                    MoveDown,
                    SelectDown,
                    MoveWordLeft,
                    SelectWordLeft,
                    MoveWordRight,
                    SelectWordRight,
                    MoveToLineStart,
                    SelectToLineStart,
                    MoveToLineEnd,
                    SelectToLineEnd,
                    MoveToDocumentStart,
                    SelectToDocumentStart,
                    MoveToDocumentEnd,
                    SelectToDocumentEnd,
                    DeleteLeft,
                    DeleteRight,
                    DeleteWordLeft,
                    DeleteToLineStart,
                    InsertNewline,
                    Indent,
                    Replace,
                    Find,
                    FindNext,
                    FindPrevious,
                    ToggleFindCaseSensitive,
                    ToggleFindWholeWord,
                    ToggleFindRegex,
                    ToggleFindInSelection,
                    SelectAllMatches,
                    Save,
                    CloseTab,
                    Undo,
                    Redo,
                    Cut,
                    Copy,
                    Paste,
                    SelectAll,
                    NextProblem,
                    PreviousProblem,
                    GoToDefinition,
                    GoToTypeDefinition,
                    GoToImplementation,
                    GoToLine,
                    FileStructure,
                    ZoomIn,
                    ZoomOut,
                    ActualSize,
                    CloseOthers,
                    ToggleInlayHints,
                    QuickDefinition,
                    PreviousMember,
                    NextMember,
                    SelectToPreviousMember,
                    SelectToNextMember,
                    SelectToBlockStart,
                    SelectToBlockEnd,
                    CompleteStatement,
                    ColumnSelectionMode,
                    PasteSimple,
                    CyclicExpandWord,
                    CyclicExpandWordBackward,
                    PasteFromHistory,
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
            live.difference(
                &[
                    TriggerCompletion,
                    GoToDefinition,
                    GoToTypeDefinition,
                    GoToImplementation,
                    FileStructure,
                ]
                .into_iter()
                .collect(),
            )
            .copied()
            .collect(),
        ),
        (
            ActionContext {
                has_selection: false,
                ..ready()
            },
            live.clone(),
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
            live.difference(
                &[
                    TriggerCompletion,
                    GoToDefinition,
                    GoToTypeDefinition,
                    GoToImplementation,
                    FileStructure,
                ]
                .into_iter()
                .collect(),
            )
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
        (
            ActionContext {
                git_repo: true,
                git_change_at_caret: true,
                ..ready()
            },
            live.iter()
                .copied()
                .chain([
                    ShowChangeAtCaret,
                    RollbackHunk,
                    StageHunk,
                    Branches,
                    NewBranch,
                    UpdateProject,
                    Push,
                    Fetch,
                    Commit,
                    Git,
                    StashChanges,
                    Pull,
                    VcsOperations,
                ])
                .collect(),
        ),
        (
            ActionContext {
                git_repo: true,
                git_file: true,
                ..ready()
            },
            live.iter()
                .copied()
                .chain([
                    ShowDiff,
                    Branches,
                    NewBranch,
                    UpdateProject,
                    Push,
                    Fetch,
                    Commit,
                    Git,
                    StashChanges,
                    Annotate,
                    Pull,
                    VcsOperations,
                ])
                .collect(),
        ),
        (
            ActionContext {
                git_view: true,
                ..ready()
            },
            live.iter()
                .copied()
                .chain([ToggleDiffLayout, NextChange, PreviousChange])
                .collect(),
        ),
        (
            ActionContext {
                git_conflicts: true,
                git_merge_view: true,
                git_merge_chunk: true,
                ..ready()
            },
            live.iter()
                .copied()
                .chain([
                    NextChange,
                    PreviousChange,
                    ResolveConflicts,
                    AcceptLeft,
                    AcceptRight,
                    AcceptBoth,
                    MarkResolved,
                ])
                .collect(),
        ),
        (
            ActionContext {
                git_repo: true,
                git_busy: true,
                ..ready()
            },
            live.iter()
                .copied()
                .chain([Branches, NewBranch, CancelGitOperation, Commit])
                .chain([Git])
                .chain([VcsOperations])
                .collect(),
        ),
        (
            ActionContext {
                commit_focus: true,
                ..ready()
            },
            live.iter().copied().chain([StageSelection]).collect(),
        ),
        (
            ActionContext {
                has_project: true,
                ..ready()
            },
            live.iter()
                .copied()
                .chain([FindInFiles, ReplaceInFiles, ShowBreakpoints])
                .chain([DebugAttach])
                .chain([TogglePowerSave])
                .chain([TypeScriptServerMenu])
                .chain([JumpToNavigationBar])
                .chain([NewScratchFile])
                .chain([ToggleDistractionFree, ToggleZen, TogglePresentation])
                .collect(),
        ),
        (
            ActionContext {
                can_references: true,
                ..ready()
            },
            live.iter()
                .copied()
                .chain([FindUsages, ShowUsages])
                .collect(),
        ),
        (
            ActionContext {
                find_sessions: true,
                ..ready()
            },
            live.iter()
                .copied()
                .chain([
                    NextOccurrence,
                    PreviousOccurrence,
                    RerunFind,
                    CloseFindTab,
                    PinFindTab,
                ])
                .collect(),
        ),
        (
            ActionContext {
                find_results_focus: true,
                multiple_find_tabs: true,
                ..ready()
            },
            live.iter()
                .copied()
                .chain([
                    NextOccurrence,
                    PreviousOccurrence,
                    ExpandAllResults,
                    CollapseAllResults,
                    RerunFind,
                    CloseFindTab,
                    NextFindTab,
                    PreviousFindTab,
                ])
                .collect(),
        ),
        (
            ActionContext {
                find_replace_ready: true,
                find_replace_selected: true,
                ..ready()
            },
            live.iter()
                .copied()
                .chain([ReplaceSelectedInFiles, ReplaceAllInFiles])
                .collect(),
        ),
        (
            ActionContext {
                can_toggle_breakpoint: true,
                ..ready()
            },
            live.iter().copied().chain([ToggleLineBreakpoint]).collect(),
        ),
        (
            ActionContext {
                can_toggle_breakpoint: true,
                breakpoint_at_caret: true,
                ..ready()
            },
            live.iter()
                .copied()
                .chain([
                    ToggleLineBreakpoint,
                    ToggleBreakpointEnabled,
                    EditBreakpoint,
                ])
                .collect(),
        ),
        (
            ActionContext {
                can_debug_selected: true,
                ..ready()
            },
            live.iter().copied().chain([DebugSelected]).collect(),
        ),
        (
            ActionContext {
                debug_live: true,
                debug_stopped: true,
                ..ready()
            },
            live.iter()
                .copied()
                .chain([
                    DebugResume,
                    DebugStepOver,
                    DebugStepInto,
                    DebugStepOut,
                    DebugRestart,
                    DebugStop,
                    EvaluateExpression,
                ])
                .collect(),
        ),
        (
            ActionContext {
                debug_live: true,
                debug_running: true,
                ..ready()
            },
            live.iter()
                .copied()
                .chain([DebugPause, DebugRestart, DebugStop])
                .collect(),
        ),
        (
            ActionContext {
                can_quick_evaluate: true,
                ..ready()
            },
            live.iter().copied().chain([QuickEvaluate]).collect(),
        ),
        (
            ActionContext {
                can_run_tests_in_file: true,
                ..ready()
            },
            live.iter().copied().chain([RunTestsInFile]).collect(),
        ),
        (
            ActionContext {
                tests_can_rerun: true,
                tests_can_rerun_with_coverage: true,
                ..ready()
            },
            live.iter()
                .copied()
                .chain([RerunTests, RunTestsWithCoverage])
                .collect(),
        ),
        (
            ActionContext {
                tests_can_rerun: true,
                tests_can_rerun_with_coverage: true,
                tests_have_failures: true,
                ..ready()
            },
            live.iter()
                .copied()
                .chain([RerunTests, RerunFailedTests, RunTestsWithCoverage])
                .collect(),
        ),
        (
            ActionContext {
                can_go_to_test_or_subject: true,
                ..ready()
            },
            live.iter().copied().chain([GoToTestOrSubject]).collect(),
        ),
        (
            ActionContext {
                bottom_dock_visible: true,
                ..ready()
            },
            live.iter().copied().chain([MaximizeToolWindow]).collect(),
        ),
        (
            ActionContext {
                side_dock_focused: true,
                can_toggle_tool_windows: true,
                can_jump_to_tool_window: true,
                ..ready()
            },
            live.iter()
                .copied()
                .chain([
                    HideAllToolWindows,
                    JumpToLastToolWindow,
                    ResizeToolWindowLeft,
                    ResizeToolWindowRight,
                ])
                .collect(),
        ),
        (
            ActionContext {
                bottom_dock_focused: true,
                ..ready()
            },
            live.iter()
                .copied()
                .chain([ResizeToolWindowUp, ResizeToolWindowDown])
                .collect(),
        ),
        (
            ActionContext {
                can_close_project: true,
                ..ready()
            },
            live.iter().copied().chain([CloseProject]).collect(),
        ),
        (
            ActionContext {
                refactor_preview_open: true,
                ..ready()
            },
            live.iter().copied().chain([RefactorPreview]).collect(),
        ),
        (
            ActionContext {
                can_code_action: true,
                ..ready()
            },
            live.iter()
                .copied()
                .chain([
                    ShowContextActions,
                    RefactorThis,
                    ExtractVariable,
                    ExtractConstant,
                    ExtractFunction,
                    ExtractTypeAlias,
                    ExtractInterface,
                    InlineSymbol,
                    ConvertExport,
                    ConvertParametersToObject,
                    OptimizeImports,
                    MoveSymbol,
                ])
                .collect(),
        ),
        (
            ActionContext {
                can_rename_symbol: true,
                ..ready()
            },
            live.iter().copied().chain([RenameSymbol]).collect(),
        ),
        (
            ActionContext {
                tree_item_selected: true,
                ..ready()
            },
            live.iter()
                .copied()
                .chain([MoveFile, CopyFile, OpenInOtherSplit])
                .chain([SafeDelete])
                .collect(),
        ),
        (
            ActionContext {
                eslint_active: true,
                ..ready()
            },
            live.iter().copied().chain([FixAllEslintProblems]).collect(),
        ),
        (
            ActionContext {
                can_reformat: true,
                ..ready()
            },
            live.iter().copied().chain([ReformatCode]).collect(),
        ),
        (
            ActionContext {
                selection_count: 1,
                save_actions_running: true,
                ..ready()
            },
            live.iter()
                .copied()
                .filter(|id| !matches!(id, CollapseSelections | UnselectLastOccurrence))
                .chain([ShowHover, SignatureHelp, CancelActionsOnSave])
                .chain([TypeInfo])
                .collect(),
        ),
        (
            ActionContext {
                debug_live: true,
                debug_attached: true,
                ..ready()
            },
            live.iter()
                .copied()
                .chain([DebugRestart, DebugStop, DebugDetach])
                .collect(),
        ),
        (
            ActionContext {
                can_call_hierarchy: true,
                ..ready()
            },
            live.iter().copied().chain([ShowCallHierarchy]).collect(),
        ),
        (
            ActionContext {
                highlight_covered: true,
                ..ready()
            },
            live.iter()
                .copied()
                .chain([HighlightAllProblems, HighlightSyntaxOnly, HighlightNone])
                .chain([HighlightingLevel])
                .collect(),
        ),
        (
            ActionContext {
                has_project: true,
                project_errors_available: true,
                ..ready()
            },
            live.iter()
                .copied()
                .chain([FindInFiles, ReplaceInFiles, ShowBreakpoints])
                .chain([DebugAttach, TogglePowerSave, RefreshProjectErrors])
                .chain([TypeScriptServerMenu])
                .chain([JumpToNavigationBar])
                .chain([NewScratchFile])
                .chain([ToggleDistractionFree, ToggleZen, TogglePresentation])
                .collect(),
        ),
        (
            ActionContext {
                server_out_of_memory: true,
                ..ready()
            },
            live.iter()
                .copied()
                .chain([RestartServerWithMoreMemory])
                .collect(),
        ),
        (
            ActionContext {
                script_document: true,
                ..ready()
            },
            live.iter()
                .copied()
                .chain([SurroundWith, Generate])
                .chain([ImplementMembers])
                .chain([OverrideMethods])
                .chain([SafeDelete])
                .collect(),
        ),
        (
            ActionContext {
                stylelint_active: true,
                ..ready()
            },
            live.iter()
                .copied()
                .chain([ShowContextActions, StylelintFixAll])
                .collect(),
        ),
        (
            ActionContext {
                emmet_document: true,
                ..ready()
            },
            live.iter()
                .copied()
                .chain([ExpandEmmetAbbreviation])
                .collect(),
        ),
        (
            ActionContext {
                can_run_tests_in_file: true,
                can_run_all_cargo_tests: true,
                ..ready()
            },
            live.iter()
                .copied()
                .chain([RunTestsInFile, RunAllTests])
                .collect(),
        ),
        (
            ActionContext {
                agent_install_available: true,
                ..ready()
            },
            live.iter()
                .copied()
                .chain([CopyAgentInstallCommand])
                .collect(),
        ),
        (
            ActionContext {
                agent_chat_available: true,
                document_has_selection: true,
                ..ready()
            },
            live.iter()
                .copied()
                .chain([AskAgentAboutSelection])
                .collect(),
        ),
    ];
    (live, cases)
}

#[test]
fn enabled_rule_table() {
    use ActionId::*;
    let (live, cases) = enabled_rule_cases();
    assert_eq!(
        ACTIONS
            .iter()
            .filter(|spec| spec.is_built() && !FRAMEWORK_PACKAGE_ACTIONS.contains(&spec.id))
            .map(|spec| spec.id)
            .collect::<HashSet<_>>(),
        live.union(&HashSet::from([
            ShowHover,
            SignatureHelp,
            RevealInProjectTree,
            HideToolWindow,
            CloseTerminalSession,
            ClearTerminal,
            TerminalCopy,
            TerminalPaste,
            TerminalSelectAll,
            NextDockTab,
            PreviousDockTab,
            Stop,
            Rerun,
            RunSelected,
            SaveConfiguration,
            OpenInBrowser,
            ShowChangeAtCaret,
            RollbackHunk,
            StageHunk,
            ShowDiff,
            ToggleDiffLayout,
            NextChange,
            PreviousChange,
            ResolveConflicts,
            AcceptLeft,
            AcceptRight,
            AcceptBoth,
            MarkResolved,
            Branches,
            NewBranch,
            UpdateProject,
            Push,
            Fetch,
            CancelGitOperation,
            Commit,
            StageSelection,
            FindInFiles,
            NextOccurrence,
            PreviousOccurrence,
            ExpandAllResults,
            CollapseAllResults,
            RerunFind,
            CloseFindTab,
            PinFindTab,
            ReplaceInFiles,
            ReplaceSelectedInFiles,
            ReplaceAllInFiles,
            FindUsages,
            ShowUsages,
            NextFindTab,
            PreviousFindTab,
            ToggleLineBreakpoint,
            ToggleBreakpointEnabled,
            DebugSelected,
            DebugResume,
            DebugPause,
            DebugStepOver,
            DebugStepInto,
            DebugStepOut,
            DebugRestart,
            DebugStop,
            EvaluateExpression,
            QuickEvaluate,
            RunTestsInFile,
            RerunTests,
            RerunFailedTests,
            GoToTestOrSubject,
            MaximizeToolWindow,
            HideAllToolWindows,
            JumpToLastToolWindow,
            ResizeToolWindowLeft,
            ResizeToolWindowRight,
            ResizeToolWindowUp,
            ResizeToolWindowDown,
            CloseProject,
            RefactorPreview,
            ShowContextActions,
            RenameSymbol,
            RefactorThis,
            ExtractVariable,
            ExtractConstant,
            ExtractFunction,
            ExtractTypeAlias,
            ExtractInterface,
            InlineSymbol,
            ConvertExport,
            ConvertParametersToObject,
            MoveFile,
            CopyFile,
            FixAllEslintProblems,
            ReformatCode,
            OptimizeImports,
            CancelActionsOnSave,
            EditBreakpoint,
            ShowBreakpoints,
            DebugDetach,
            DebugAttach,
            ShowCallHierarchy,
            RecentLocations,
            ToggleInlayHints,
            TypeInfo,
            QuickDefinition,
            PreviousMember,
            NextMember,
            SelectToPreviousMember,
            SelectToNextMember,
            SelectToBlockStart,
            SelectToBlockEnd,
            CompleteStatement,
            SplitRight,
            SplitDown,
            FocusNextSplit,
            FocusPreviousSplit,
            SplitAndMoveRight,
            SplitAndMoveDown,
            MoveTabToOtherSplit,
            Unsplit,
            UnsplitAll,
            OpenInOtherSplit,
            ColumnSelectionMode,
            ToggleSoftWrap,
            ShowHistory,
            RevertToRevision,
            ShowHistoryForSelection,
            PutLabel,
            RecentChanges,
            FilterHistory,
            RunFile,
            CompileTypeScript,
            RunInstall,
            DismissInstallNotice,
            MoveSymbol,
            TogglePowerSave,
            HighlightAllProblems,
            HighlightSyntaxOnly,
            HighlightNone,
            RefreshProjectErrors,
            HighlightingLevel,
            TypeScriptServerMenu,
            RestartServerWithMoreMemory,
            Git,
            // Git History
            GitShowHistory,
            GitShowHistoryForSelection,
            StashChanges,
            Annotate,
            Pull,
            VcsOperations,
            SurroundWith,
            Generate,
            ImplementMembers,
            OverrideMethods,
            IntroduceField,
            ChangeSignature,
            SafeDelete,
            ExtractComponent,
            ConvertToFunctionComponent,
            ConvertToClassComponent,
            WebLanguageServerMenu,
            RestartWebLanguageServers,
            StylelintFixAll,
            ExpandEmmetAbbreviation,
            DebugInBrowser,
            RunTestsWithCoverage,
            Coverage,
            ToggleBookmark,
            ToggleBookmarkWithMnemonic,
            ShowBookmarks,
            JumpToBookmark0,
            JumpToBookmark1,
            JumpToBookmark2,
            JumpToBookmark3,
            JumpToBookmark4,
            JumpToBookmark5,
            JumpToBookmark6,
            JumpToBookmark7,
            JumpToBookmark8,
            JumpToBookmark9,
            JumpToNavigationBar,
            NewScratchFile,
            ToggleDistractionFree,
            ToggleZen,
            TogglePresentation,
            PythonInterpreterMenu,
            PythonSettings,
            CopyRustAnalyzerInstallCommand,
            RunAllTests,
            CopyAgentInstallCommand,
            AskAgentAboutSelection,
        ]))
        .copied()
        .collect()
    );
    for (context, expected) in cases {
        let mut expected = expected;
        if context.has_project && !context.dialog_open && !context.popup_open {
            expected.insert(PythonInterpreterMenu);
        }
        if !context.dialog_open && !context.popup_open {
            expected.insert(PythonSettings);
        }
        for spec in ACTIONS
            .iter()
            .filter(|spec| !FRAMEWORK_PACKAGE_ACTIONS.contains(&spec.id))
        {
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
    assert_eq!(ActionId::Debug.spec().tooltip_lines(), ["Debug (⌘5)"]);
    assert_eq!(ActionId::Git.spec().tooltip_lines(), ["Git (⌘9)"]);
    let future = ActionSpec {
        enabled_rule: None,
        ..*ActionId::Git.spec()
    };
    assert_eq!(
        future.tooltip_lines(),
        ["Git (⌘9)", "Coming in milestone 4"]
    );
    assert_eq!(
        ActionId::Settings.spec().tooltip_lines(),
        ["Settings… (⌘,)"]
    );
    assert_eq!(
        ActionId::RunConfigurations.spec().tooltip_lines(),
        ["Run configurations (⌃⌥R)"]
    );
    assert_eq!(ActionId::About.spec().tooltip_lines(), ["About Fogbow"]);
}

#[test]
fn open_folder_is_built_and_listed_and_open_recent_is_built_but_not_listed() {
    let folder = ActionId::OpenFolder.spec();
    let recent = ActionId::OpenRecent.spec();
    assert!(folder.is_built() && folder.palette_listable);
    assert!(recent.is_built() && !recent.palette_listable);
}

#[test]
fn every_id_named_by_a_menu_toolbar_or_stripe_spec_is_in_the_table() {
    use ActionId::*;
    let expected = [
        LastEditLocation,
        ReindentLines,
        ToggleBlockComment,
        MoveToMatchingBracket,
        MoveToBlockStart,
        MoveToBlockEnd,
        ExpandSelection,
        ShrinkSelection,
        Outdent,
        MoveLineUp,
        MoveLineDown,
        DuplicateLine,
        DeleteLine,
        NewLineBelow,
        NewLineAbove,
        CopyReference,
        SelectNextOccurrence,
        SelectAllOccurrences,
        UnselectLastOccurrence,
        SkipOccurrence,
        CollapseSelections,
        AddCaretAbove,
        AddCaretBelow,
        AddCaretsToLineEnds,
        MoveLeft,
        SelectLeft,
        MoveRight,
        SelectRight,
        MoveUp,
        SelectUp,
        MoveDown,
        SelectDown,
        MoveWordLeft,
        SelectWordLeft,
        MoveWordRight,
        SelectWordRight,
        MoveToLineStart,
        SelectToLineStart,
        MoveToLineEnd,
        SelectToLineEnd,
        MoveToDocumentStart,
        SelectToDocumentStart,
        MoveToDocumentEnd,
        SelectToDocumentEnd,
        DeleteLeft,
        DeleteRight,
        DeleteWordLeft,
        DeleteToLineStart,
        InsertNewline,
        Indent,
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
        FindPrevious,
        ToggleFindCaseSensitive,
        ToggleFindWholeWord,
        ToggleFindRegex,
        ToggleFindInSelection,
        SelectAllMatches,
        ReplaceOne,
        ReplaceAll,
        Replace,
        ToggleComment,
        Fold,
        Unfold,
        FoldAll,
        UnfoldAll,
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
        GoToTypeDefinition,
        GoToImplementation,
        RestartLanguageServer,
        ShowHover,
        SignatureHelp,
        TriggerCompletion,
        GoToFile,
        GoToLine,
        FileStructure,
        GoToSymbol,
        RecentFiles,
        NextRecentTab,
        PreviousRecentTab,
        NextProblem,
        PreviousProblem,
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
        SelectTypeScriptVersion,
        RevealInProjectTree,
        CloseOthers,
        CloseAll,
        HideToolWindow,
        RunSelected,
        NewTerminalSession,
        CloseTerminalSession,
        ClearTerminal,
        TerminalCopy,
        TerminalPaste,
        TerminalSelectAll,
        NextDockTab,
        PreviousDockTab,
        Stop,
        Rerun,
        NpmScripts,
        EditConfigurations,
        SaveConfiguration,
        OpenInBrowser,
        Services,
        ShowChangeAtCaret,
        RollbackHunk,
        StageHunk,
        ShowDiff,
        ToggleDiffLayout,
        NextChange,
        PreviousChange,
        ResolveConflicts,
        AcceptLeft,
        AcceptRight,
        AcceptBoth,
        MarkResolved,
        Branches,
        NewBranch,
        UpdateProject,
        Push,
        Fetch,
        CancelGitOperation,
        CloneRepository,
        Commit,
        StageSelection,
        FindInFiles,
        FindToolWindow,
        NextOccurrence,
        PreviousOccurrence,
        ExpandAllResults,
        CollapseAllResults,
        RerunFind,
        CloseFindTab,
        PinFindTab,
        ReplaceInFiles,
        ReplaceSelectedInFiles,
        ReplaceAllInFiles,
        FindUsages,
        ShowUsages,
        SearchEverywhere,
        NextFindTab,
        PreviousFindTab,
        ToggleLineBreakpoint,
        ToggleBreakpointEnabled,
        DebugSelected,
        DebugResume,
        DebugPause,
        DebugStepOver,
        DebugStepInto,
        DebugStepOut,
        DebugRestart,
        DebugStop,
        EvaluateExpression,
        QuickEvaluate,
        RunTestsInFile,
        Tests,
        RerunTests,
        RerunFailedTests,
        GoToTestOrSubject,
        MaximizeToolWindow,
        HideAllToolWindows,
        JumpToLastToolWindow,
        ResizeToolWindowLeft,
        ResizeToolWindowRight,
        ResizeToolWindowUp,
        ResizeToolWindowDown,
        CloseProject,
        RefactorPreview,
        ShowContextActions,
        RenameSymbol,
        RefactorThis,
        ExtractVariable,
        ExtractConstant,
        ExtractFunction,
        ExtractTypeAlias,
        ExtractInterface,
        InlineSymbol,
        ConvertExport,
        ConvertParametersToObject,
        MoveFile,
        CopyFile,
        FixAllEslintProblems,
        ReformatCode,
        OptimizeImports,
        CancelActionsOnSave,
        EditBreakpoint,
        ShowBreakpoints,
        DebugDetach,
        DebugAttach,
        CallHierarchyWindow,
        ShowCallHierarchy,
        RecentLocations,
        ToggleInlayHints,
        TypeInfo,
        QuickDefinition,
        PreviousMember,
        NextMember,
        SelectToPreviousMember,
        SelectToNextMember,
        SelectToBlockStart,
        SelectToBlockEnd,
        CompleteStatement,
        SplitRight,
        SplitDown,
        FocusNextSplit,
        FocusPreviousSplit,
        SplitAndMoveRight,
        SplitAndMoveDown,
        MoveTabToOtherSplit,
        Unsplit,
        UnsplitAll,
        OpenInOtherSplit,
        ColumnSelectionMode,
        ToggleSoftWrap,
        ShowHistory,
        RevertToRevision,
        ShowHistoryForSelection,
        PutLabel,
        RecentChanges,
        FilterHistory,
        RunFile,
        CompileTypeScript,
        RunInstall,
        DismissInstallNotice,
        PasteSimple,
        CyclicExpandWord,
        CyclicExpandWordBackward,
        PasteFromHistory,
        MoveSymbol,
        TogglePowerSave,
        HighlightAllProblems,
        HighlightSyntaxOnly,
        HighlightNone,
        RefreshProjectErrors,
        HighlightingLevel,
        TypeScriptServerMenu,
        RestartServerWithMoreMemory,
        TypeScriptServerSettings,
        CodeStyleSettings,
        // Git History
        GitShowHistory,
        GitShowHistoryForSelection,
        StashChanges,
        Annotate,
        Pull,
        VcsOperations,
        SurroundWith,
        PostfixTemplateSettings,
        Generate,
        ImplementMembers,
        OverrideMethods,
        IntroduceField,
        ChangeSignature,
        SafeDelete,
        ExtractComponent,
        ConvertToFunctionComponent,
        ConvertToClassComponent,
        WebLanguageServerMenu,
        RestartWebLanguageServers,
        WebLanguageSettings,
        StylelintFixAll,
        ExpandEmmetAbbreviation,
        DebugInBrowser,
        RunTestsWithCoverage,
        Coverage,
        ToggleBookmark,
        ToggleBookmarkWithMnemonic,
        ShowBookmarks,
        JumpToBookmark0,
        JumpToBookmark1,
        JumpToBookmark2,
        JumpToBookmark3,
        JumpToBookmark4,
        JumpToBookmark5,
        JumpToBookmark6,
        JumpToBookmark7,
        JumpToBookmark8,
        JumpToBookmark9,
        Bookmarks,
        TodoWindow,
        ToggleNavigationBar,
        JumpToNavigationBar,
        NewScratchFile,
        ToggleFullScreen,
        ToggleDistractionFree,
        ToggleZen,
        TogglePresentation,
        QuickSwitch,
        PythonInterpreterMenu,
        PythonSettings,
        CopyRustAnalyzerInstallCommand,
        RustSettings,
        RunAllTests,
        AgentChat,
        CopyAgentInstallCommand,
        AskAgentAboutSelection,
        AgentsSettings,
    ];
    assert_eq!(
        ACTIONS
            .iter()
            .map(|spec| spec.id)
            .filter(|id| !FRAMEWORK_PACKAGE_ACTIONS.contains(id))
            .collect::<HashSet<_>>(),
        expected.into_iter().collect()
    );
    let actual: Vec<_> = ACTIONS
        .iter()
        .map(|spec| spec.id)
        .filter(|id| !FRAMEWORK_PACKAGE_ACTIONS.contains(id))
        .collect();
    let append_start = expected
        .iter()
        .position(|&id| id == DebugInBrowser)
        .unwrap();
    assert!(actual.ends_with(&expected[append_start..]));
    assert_eq!(CloseTab.spec().context_title, Some("Close"));
    assert_eq!(NewFile.spec().context_title, Some("File…"));
    assert_eq!(NewFolder.spec().context_title, Some("Folder…"));
    assert_eq!(Find.spec().context_title, Some("Find"));
}

#[test]
fn reveal_is_built_listed_and_bound_to_option_f1() {
    let spec = ActionId::RevealInProjectTree.spec();
    assert!(spec.is_built() && spec.palette_listable);
    assert_eq!(spec.shortcut.unwrap().text(), "⌥F1");
    assert!(!spec.enabled(&ActionContext::default(), true));
    assert!(spec.enabled(
        &ActionContext {
            can_reveal: true,
            ..Default::default()
        },
        true
    ));
}

#[test]
fn every_default_with_shift_names_a_letter_or_a_named_key() {
    for shortcut in ACTIONS
        .iter()
        .filter_map(|s| s.shortcut)
        .chain(crate::state::keymap::EXTRA_DEFAULTS.iter().map(|(_, s)| *s))
    {
        if shortcut.modifiers & SHIFT != 0 {
            assert!(
                shortcut.key.len() > 1 || shortcut.key.chars().all(char::is_alphabetic),
                "{shortcut:?}"
            );
        }
    }
}
#[test]
fn no_extra_default_repeats_a_table_shortcut() {
    let mut keys = HashSet::new();
    for spec in ACTIONS {
        if let Some(shortcut) = spec.shortcut {
            assert!(keys.insert(shortcut), "{:?}: {shortcut:?}", spec.id);
        }
    }
    for (_, shortcut) in crate::state::keymap::EXTRA_DEFAULTS {
        assert!(keys.insert(*shortcut), "{shortcut:?}");
    }
}
#[test]
fn shortcut_text_uses_glyphs_for_named_keys() {
    for (key, glyph) in [
        ("left", "←"),
        ("right", "→"),
        ("up", "↑"),
        ("down", "↓"),
        ("enter", "⏎"),
        ("backspace", "⌫"),
        ("delete", "⌦"),
        ("escape", "⎋"),
        ("home", "↖"),
        ("end", "↘"),
        ("tab", "⇥"),
    ] {
        assert_eq!(
            Shortcut {
                key,
                modifiers: ALT | CMD
            }
            .text(),
            format!("⌥⌘{glyph}")
        );
    }
}
#[test]
fn editor_rule_families_follow_the_action_during_composition() {
    for (context, plain, command, text) in [
        (ready(), true, true, true),
        (
            ActionContext {
                composing: true,
                ..ready()
            },
            false,
            true,
            true,
        ),
        (
            ActionContext {
                editor_focused: false,
                ..ready()
            },
            false,
            false,
            false,
        ),
        (
            ActionContext {
                read_only: true,
                ..ready()
            },
            true,
            true,
            false,
        ),
    ] {
        assert_eq!(ActionId::MoveLeft.spec().enabled(&context, true), plain);
        assert_eq!(
            ActionId::MoveToLineStart.spec().enabled(&context, true),
            command
        );
        assert_eq!(
            ActionId::DeleteLeft.spec().enabled(&context, true),
            plain && text
        );
        assert_eq!(
            ActionId::DeleteToLineStart.spec().enabled(&context, true),
            command && text
        );
        assert_eq!(
            ActionId::QuickDefinition.spec().enabled(&context, true),
            plain
        );
    }
}

#[test]
fn maximise_is_disabled_while_the_bottom_dock_is_hidden() {
    let context = ActionContext {
        dock_visible: true,
        ..ActionContext::default()
    };
    assert!(!ActionId::MaximizeToolWindow.spec().enabled(&context, true));
}

#[test]
fn f12_and_cmd_shift_f12_still_navigate() {
    for (id, key) in [
        (ActionId::GoToDefinition, "f12"),
        (ActionId::GoToTypeDefinition, "shift-cmd-f12"),
        (ActionId::ActualSize, "cmd-0"),
        (ActionId::Commit, "cmd-k"),
    ] {
        assert_eq!(id.spec().shortcut.unwrap().keystroke(), key);
    }
}

#[test]
fn close_project_is_an_unbound_palette_action_requiring_an_idle_project() {
    let spec = ActionId::CloseProject.spec();
    assert!(spec.palette_listable);
    assert!(spec.shortcut.is_none());
    let mut context = ActionContext::default();
    assert!(!spec.enabled(&context, true));
    context.can_close_project = true;
    assert!(spec.enabled(&context, true));
    assert!(!spec.enabled(&context, false));
    context.dialog_open = true;
    assert!(!spec.enabled(&context, true));
}
#[test]
fn edit_breakpoint_needs_a_breakpoint_at_the_caret() {
    let id = ActionId::from_identifier("EditBreakpoint").expect("edit breakpoint action");
    let mut context = ActionContext {
        can_toggle_breakpoint: true,
        ..Default::default()
    };
    assert!(!id.spec().enabled(&context, true));
    context.breakpoint_at_caret = true;
    assert!(id.spec().enabled(&context, true));
    context.dock_focused = true;
    assert!(!id.spec().enabled(&context, true));
}

#[test]
fn show_breakpoints_requires_an_open_project() {
    let id = ActionId::from_identifier("ShowBreakpoints").expect("view breakpoints action");
    assert!(!id.spec().enabled(&ActionContext::default(), true));
    assert!(id.spec().enabled(
        &ActionContext {
            has_project: true,
            dock_focused: true,
            ..Default::default()
        },
        true
    ));
}

#[test]
fn detach_requires_a_live_attach_session() {
    let id = ActionId::from_identifier("DebugDetach").expect("detach debugger action");
    assert_eq!(id, ActionId::DebugDetach);
    assert_eq!(id.spec().title, "Detach Debugger");
    assert!(id.spec().is_built() && id.spec().palette_listable);
    assert!(id.spec().shortcut.is_none());
    for debug_live in [false, true] {
        for debug_attached in [false, true] {
            let context = ActionContext {
                debug_live,
                debug_attached,
                ..Default::default()
            };
            assert_eq!(
                id.spec().enabled(&context, true),
                debug_live && debug_attached
            );
        }
    }
}

#[test]
fn attach_requires_a_project_and_no_live_session() {
    let id = ActionId::from_identifier("DebugAttach").expect("attach debugger action");
    assert_eq!(id, ActionId::DebugAttach);
    assert_eq!(id.spec().title, "Attach to Node.js/Chrome…");
    assert!(id.spec().is_built() && id.spec().palette_listable);
    assert!(id.spec().shortcut.is_none());
    for has_project in [false, true] {
        for debug_live in [false, true] {
            let context = ActionContext {
                has_project,
                debug_live,
                ..Default::default()
            };
            assert_eq!(
                id.spec().enabled(&context, true),
                has_project && !debug_live
            );
        }
    }
}

#[test]
fn show_history_requires_a_history_target() {
    let id = ActionId::from_identifier("ShowHistory").expect("show history action");
    let mut context = ActionContext::default();
    assert!(!id.spec().enabled(&context, true));
    context.history_target = true;
    assert!(id.spec().enabled(&context, true));
    assert!(!id.spec().enabled(&context, false));
}

#[test]
fn reverting_a_revision_uses_its_target_instead_of_the_tabs_read_only_flag() {
    let id = ActionId::from_identifier("RevertToRevision").unwrap();
    let mut context = ActionContext {
        read_only: true,
        ..Default::default()
    };
    assert!(!id.spec().enabled(&context, true));
    context.history_revision = true;
    assert!(id.spec().enabled(&context, true));
    assert!(!id.spec().enabled(&context, false));
}

#[test]
fn show_history_for_selection_requires_a_selection_target() {
    let spec = ActionId::ShowHistoryForSelection.spec();
    let mut context = ActionContext::default();
    assert!(!spec.enabled(&context, true));
    context.history_selection = true;
    assert!(spec.enabled(&context, true));
    assert!(!spec.enabled(&context, false));
    assert!(spec.shortcut.is_none());
    assert!(spec.palette_listable);
}

#[test]
fn put_label_requires_a_history_recorder() {
    let spec = ActionId::PutLabel.spec();
    let mut context = ActionContext::default();
    assert!(!spec.enabled(&context, true));
    context.history_ready = true;
    assert!(spec.enabled(&context, true));
    assert!(!spec.enabled(&context, false));
    assert!(spec.shortcut.is_none());
    assert!(spec.palette_listable);
}

#[test]
fn recent_changes_requires_history_and_a_free_query() {
    let spec = ActionId::RecentChanges.spec();
    let context = ActionContext::default();
    assert!(!spec.enabled(&context, true));
    let context = ActionContext {
        history_ready: true,
        ..context
    };
    assert!(spec.enabled(&context, true));
    assert!(!spec.enabled(&context, false));
    for blocked in [
        ActionContext {
            popup_open: true,
            ..context
        },
        ActionContext {
            dialog_open: true,
            ..context
        },
        ActionContext {
            composing: true,
            ..context
        },
    ] {
        assert!(!spec.enabled(&blocked, true));
    }
    assert_eq!(spec.shortcut.unwrap().keystroke(), "alt-shift-c");
    assert!(spec.palette_listable);
}

#[test]
fn filter_revisions_is_listed_for_the_history_view() {
    let spec = ActionId::FilterHistory.spec();
    assert!(spec.is_built() && spec.palette_listable);
    assert!(spec.shortcut.is_none());
    assert!(!spec.enabled(&ActionContext::default(), true));
    assert!(spec.enabled(
        &ActionContext {
            history_view: true,
            ..Default::default()
        },
        true
    ));
}

#[test]
fn run_file_has_a_shortcut_and_yields_to_composition_and_overlays() {
    let spec = ActionId::RunFile.spec();
    assert_eq!(spec.shortcut.unwrap().keystroke(), "ctrl-shift-r");
    assert!(spec.is_built() && spec.palette_listable);
    assert!(!spec.enabled(&ActionContext::default(), true));
    let context = ActionContext {
        run_file: true,
        run_file_available: true,
        ..Default::default()
    };
    assert!(spec.enabled(&context, true));
    assert!(!spec.enabled(&context, false));
    for blocked in [
        ActionContext {
            composing: true,
            ..context
        },
        ActionContext {
            dialog_open: true,
            ..context
        },
        ActionContext {
            popup_open: true,
            ..context
        },
        ActionContext {
            run_file_available: false,
            ..context
        },
    ] {
        assert!(!spec.enabled(&blocked, true));
    }
}

#[test]
fn compile_typescript_uses_the_trusted_project_context() {
    let spec = ActionId::CompileTypeScript.spec();
    assert!(!spec.enabled(&ActionContext::default(), true));
    assert!(spec.enabled(
        &ActionContext {
            compile_typescript: true,
            ..ActionContext::default()
        },
        true
    ));
    assert!(spec.palette_listable);
}

#[test]
fn run_install_uses_install_availability_without_a_shortcut() {
    let spec = ActionId::RunInstall.spec();
    assert!(spec.is_built() && spec.palette_listable);
    assert!(spec.shortcut.is_none());
    assert!(!spec.enabled(&ActionContext::default(), true));
    assert!(spec.enabled(
        &ActionContext {
            install_available: true,
            ..Default::default()
        },
        true,
    ));
}

#[test]
fn dismiss_install_notice_requires_an_offer_without_a_shortcut() {
    let spec = ActionId::DismissInstallNotice.spec();
    assert!(spec.is_built() && spec.palette_listable);
    assert!(spec.shortcut.is_none());
    assert!(!spec.enabled(&ActionContext::default(), true));
    assert!(spec.enabled(
        &ActionContext {
            install_notice: true,
            ..Default::default()
        },
        true,
    ));
}

#[test]
fn paste_simple_stays_enabled_for_text_fields_in_dialogs_and_popups() {
    let spec = ActionId::PasteSimple.spec();
    let text = ActionContext {
        has_active_tab: true,
        text_field_target: true,
        ..Default::default()
    };
    for context in [
        ActionContext {
            dialog_open: true,
            run_dialog_text: true,
            ..text
        },
        ActionContext {
            dialog_open: true,
            clone_dialog_text: true,
            ..text
        },
        ActionContext {
            dialog_open: true,
            rename_dialog_text: true,
            ..text
        },
        ActionContext {
            dialog_open: true,
            move_dialog_text: true,
            ..text
        },
        ActionContext {
            popup_open: true,
            ..text
        },
    ] {
        assert!(spec.enabled(&context, true));
        assert!(!spec.enabled(
            &ActionContext {
                text_field_target: false,
                ..context
            },
            true
        ));
    }
    let editor = ActionContext {
        text_field_target: false,
        editor_region: true,
        ..text
    };
    assert!(spec.enabled(&editor, true));
    assert!(!spec.enabled(
        &ActionContext {
            read_only: true,
            ..editor
        },
        true
    ));
}

#[test]
fn a_more_memory_restart_is_unbound_and_requires_an_available_limit() {
    let spec = ActionId::RestartServerWithMoreMemory.spec();
    assert!(spec.is_built() && spec.palette_listable);
    assert!(spec.shortcut.is_none());
    let mut context = ready();
    assert!(!spec.enabled(&context, true));
    context.server_out_of_memory = true;
    assert!(spec.enabled(&context, true));
    context.typescript_serves_active_document = false;
    assert!(spec.enabled(&context, true));
    context.dialog_open = true;
    assert!(!spec.enabled(&context, true));
    context.dialog_open = false;
    context.server_restartable = false;
    assert!(!spec.enabled(&context, true));
}

#[test]
fn surround_with_is_registered_for_writable_script_editors() {
    let spec = ActionId::SurroundWith.spec();
    assert!(spec.is_built() && spec.palette_listable);
    assert_eq!(spec.shortcut, key("t", ALT | CMD));
    let mut context = ready();
    assert!(!spec.enabled(&context, true));
    context.script_document = true;
    assert!(spec.enabled(&context, true));
    context.read_only = true;
    assert!(!spec.enabled(&context, true));
}

#[test]
fn postfix_template_settings_is_an_unbound_palette_action() {
    let spec = ActionId::PostfixTemplateSettings.spec();
    assert!(spec.is_built() && spec.palette_listable);
    assert!(spec.shortcut.is_none());
    assert!(spec.enabled(&ActionContext::default(), true));
}

#[test]
fn generate_requires_a_writable_script_editor_without_a_popup() {
    let spec = ActionId::Generate.spec();
    let mut context = ActionContext {
        script_document: true,
        ..ready()
    };
    assert!(spec.enabled(&context, true));
    context.editor_region = false;
    assert!(!spec.enabled(&context, true));
    context.editor_region = true;
    context.popup_open = true;
    assert!(!spec.enabled(&context, true));
    context.popup_open = false;
    context.read_only = true;
    assert!(!spec.enabled(&context, true));
}

#[test]
fn introduce_field_uses_a_separate_shortcut_from_replace() {
    let spec = ActionId::IntroduceField.spec();
    assert_eq!(spec.shortcut, key("f", ALT | CTRL));
    assert_eq!(ActionId::Replace.spec().shortcut, key("f", ALT | CMD));
    let mut context = ActionContext {
        can_code_action: true,
        server_ready: true,
        ..ready()
    };
    assert!(!spec.enabled(&context, true));
    context.script_document = true;
    assert!(spec.enabled(&context, true));
    context.symbol_rename_active = true;
    assert!(!spec.enabled(&context, true));
}

#[test]
fn change_signature_is_available_on_scripts_and_uses_command_f6() {
    let spec = ActionId::ChangeSignature.spec();
    assert_eq!(spec.shortcut, key("f6", CMD));
    let mut context = ActionContext {
        can_code_action: true,
        server_ready: true,
        ..ready()
    };
    assert!(!spec.enabled(&context, true));
    context.script_document = true;
    assert!(spec.enabled(&context, true));
    context.symbol_rename_active = true;
    assert!(!spec.enabled(&context, true));
}

#[test]
fn safe_delete_uses_command_forward_delete_and_allows_an_unavailable_server() {
    let spec = ActionId::SafeDelete.spec();
    assert_eq!(spec.shortcut, key("delete", CMD));
    assert_eq!(ActionId::DeleteRight.spec().shortcut, key("delete", 0));
    assert_eq!(
        ActionId::DeleteToLineStart.spec().shortcut,
        key("backspace", CMD)
    );
    let mut context = ActionContext {
        server_ready: false,
        ..ready()
    };
    assert!(!spec.enabled(&context, true));
    context.script_document = true;
    assert!(spec.enabled(&context, true));
    context.symbol_rename_active = true;
    assert!(!spec.enabled(&context, true));
}

#[test]
fn the_web_language_actions_are_unbound_and_registered_in_order() {
    use ActionId::*;
    let ids = [
        WebLanguageServerMenu,
        RestartWebLanguageServers,
        WebLanguageSettings,
    ];
    assert!(
        ACTIONS
            .windows(ids.len())
            .any(|specs| specs.iter().map(|spec| spec.id).eq(ids))
    );
    let [menu, restart, settings] = ids.map(|id| id.spec());
    assert!(
        ids.into_iter()
            .all(|id| id.spec().is_built() && id.spec().shortcut.is_none())
    );
    assert!(!menu.palette_listable);
    assert!(restart.palette_listable && settings.palette_listable);
    let mut context = ActionContext::default();
    assert!(!menu.enabled(&context, true));
    assert!(!restart.enabled(&context, true));
    assert!(settings.enabled(&context, true));
    context.web_language_document = true;
    context.web_servers_restartable = true;
    assert!(menu.enabled(&context, true));
    assert!(restart.enabled(&context, true));
}

#[test]
fn debug_in_browser_needs_a_url_and_an_idle_debugger() {
    let spec = ActionId::DebugInBrowser.spec();
    assert!(spec.is_built() && spec.palette_listable);
    for (url, can_debug, enabled) in [
        (false, true, false),
        (true, false, false),
        (true, true, true),
    ] {
        assert_eq!(
            spec.enabled(
                &ActionContext {
                    run_has_url: url,
                    run_can_debug_url: can_debug,
                    ..Default::default()
                },
                true
            ),
            enabled
        );
    }
}

#[test]
fn bookmark_actions_follow_workbench_focus() {
    let editor = ActionContext {
        bookmark_target: true,
        bookmarks_available: true,
        editor_region: true,
        ..ActionContext::default()
    };
    assert!(
        ActionId::ToggleBookmarkWithMnemonic
            .spec()
            .enabled(&editor, true)
    );
    assert!(ActionId::ShowBookmarks.spec().enabled(&editor, true));
    let terminal = ActionContext {
        dock_focused: true,
        terminal_focused: true,
        ..editor
    };
    assert!(
        !ActionId::ToggleBookmarkWithMnemonic
            .spec()
            .enabled(&terminal, true)
    );
    assert!(!ActionId::ShowBookmarks.spec().enabled(&terminal, true));
    for digit in '0'..='9' {
        let id = ActionId::from_identifier(&format!("JumpToBookmark{digit}")).unwrap();
        assert!(id.spec().enabled(&editor, true));
        assert!(!id.spec().enabled(&terminal, true));
        assert!(!id.spec().palette_listable);
    }
}

#[test]
fn new_scratch_file_requires_an_open_project() {
    let action = ActionId::NewScratchFile.spec();
    assert!(!action.enabled(&ActionContext::default(), true));
    assert!(action.enabled(
        &ActionContext {
            has_project: true,
            ..ActionContext::default()
        },
        true,
    ));
    assert_eq!(action.shortcut.unwrap().text(), "⇧⌘N");
}

#[test]
fn frameworks_settings_is_an_unbound_palette_action() {
    let spec = ActionId::FrameworksSettings.spec();
    assert!(spec.is_built() && spec.palette_listable && spec.shortcut.is_none());
    assert!(spec.enabled(&ActionContext::default(), true));
}

#[test]
fn file_watchers_settings_is_an_unbound_palette_action() {
    let spec = ActionId::FileWatchersSettings.spec();
    assert!(spec.is_built() && spec.palette_listable && spec.shortcut.is_none());
    assert!(spec.enabled(&ActionContext::default(), true));
}

#[test]
fn file_watchers_status_requires_an_issue_and_stays_out_of_the_palette() {
    let spec = ActionId::FileWatchersStatusMenu.spec();
    let mut context = ActionContext::default();
    assert!(spec.is_built() && !spec.palette_listable && spec.shortcut.is_none());
    assert!(!spec.enabled(&context, true));
    context.file_watchers_status = true;
    assert!(spec.enabled(&context, true));
    context.dialog_open = true;
    assert!(!spec.enabled(&context, true));
}

#[test]
fn dependency_check_is_an_unbound_palette_action() {
    let spec = ActionId::CheckDependencyVulnerabilities.spec();
    assert!(spec.is_built() && spec.palette_listable && spec.shortcut.is_none());
    let mut context = ActionContext::default();
    assert!(!spec.enabled(&context, true));
    context.can_check_dependency_vulnerabilities = true;
    assert!(spec.enabled(&context, true));
    context.dialog_open = true;
    assert!(!spec.enabled(&context, true));
}

const FRAMEWORK_PACKAGE_ACTIONS: [ActionId; 4] = [
    ActionId::FrameworksSettings,
    ActionId::FileWatchersSettings,
    ActionId::FileWatchersStatusMenu,
    ActionId::CheckDependencyVulnerabilities,
];

#[test]
fn framework_and_package_actions_are_registered_with_their_palette_visibility() {
    for id in FRAMEWORK_PACKAGE_ACTIONS {
        let mut registered = ACTIONS.iter().filter(|spec| spec.id == id);
        let spec = registered.next().expect("action is registered");
        assert!(registered.next().is_none(), "{id:?}");
        assert!(spec.is_built(), "{id:?}");
        assert_eq!(
            spec.palette_listable,
            id != ActionId::FileWatchersStatusMenu
        );
    }
}

#[test]
fn framework_and_package_actions_follow_the_enabled_rule_table() {
    use ActionId::*;
    let (_, cases) = enabled_rule_cases();
    for (context, expected) in cases {
        for (id, enabled) in [
            (FrameworksSettings, expected.contains(&WebLanguageSettings)),
            (
                FileWatchersSettings,
                expected.contains(&WebLanguageSettings),
            ),
            (FileWatchersStatusMenu, false),
            (CheckDependencyVulnerabilities, false),
        ] {
            assert_eq!(
                id.spec().enabled(&context, true),
                enabled,
                "{id:?}: {context:?}"
            );
            assert!(!id.spec().enabled(&context, false), "{id:?}: {context:?}");
        }
    }
}

#[test]
fn python_interpreter_action_is_unbound_and_requires_a_project() {
    let spec = ActionId::PythonInterpreterMenu.spec();
    let mut context = ActionContext::default();
    assert!(spec.is_built() && spec.palette_listable && spec.shortcut.is_none());
    assert!(!spec.enabled(&context, true));
    context.has_project = true;
    assert!(spec.enabled(&context, true));
}

#[test]
fn python_settings_is_an_unbound_palette_action() {
    let spec = ActionId::PythonSettings.spec();
    assert!(spec.is_built() && spec.palette_listable && spec.shortcut.is_none());
    assert!(spec.enabled(&ActionContext::default(), true));
}
