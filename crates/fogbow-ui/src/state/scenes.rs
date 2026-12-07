//! Only scenes whose real application entry points exist are registered here.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Step {
    HoverDoc,
    Signature,
    Usages,
    FileStructure,
    FileStructureQuery,
    WorkspaceSymbols,
    Targets,
    Problems,
    Deprecated,
    Completion,
    ShowSpecimen,
    ShowShell,
    SettingsError,
    Palette,
    QuickOpen,
    RecentFiles,
    GoToLine,
    Switcher,
    MultiCaret,
    Occurrences,
    Fold(FoldScene),
    FindBar,
    Replace,
    FindNoResults,
    FindInvalidRegex,
    FindInSelection,
    LargeFile,
    HoverBack,
    MainTree,
    StressTree,
    LongNameTree,
    FocusEditor,
    ToggleProject,
    MainDocuments,
    DirtyClose,
    SaveConflict,
    Quit,
    TreeMenu,
    EditorMenu,
    TabMenu,
    ProjectMenu,
    HoverRun,
    SyntaxTsx,
    NotFoundDocument,
    TreeNewFile,
    TreeRename,
    TreeRenameTelex,
    TreeRenameError,
    TrashPrompt,
    RevealFile,
    StatusFile,
    StatusFileReadOnly,
    TypeScriptPicker,
    TypeScriptPickerUntrusted,
    OpenRecentMenu,
    DockEmpty,
    DockTerminal,
    DockTerminalUntrusted,
    DockTerminalTelex,
    DockTerminalSelection,
    RunRunning,
    RunFailed,
    NpmScripts,
    NpmScriptsUntrusted,
    RunDialogScript,
    RunDialogCommandInvalid,
    RunDialogTelex,
    RunSelectorMenu,
    RunDevServer,
    Services,
    Git(GitScene),
    Search(SearchScene),
    Debug(DebugScene),
    Tests(TestScene),
    Chrome(ChromeScene),
    Refactor(super::refactor_scenes::RefactorScene),
    Quality(super::quality_scenes::QualityScene),
    PrettierLive,
    Breakpoints(BreakpointScene),
    Json(JsonScene),
    DockTerminalDebuggerOffer,
    Nav(NavScene),
    Insight(InsightScene),
    View(ViewScene),
    HistoryRun(super::history_run_scenes::HistoryRunScene),
    About,
    Assist(AssistScene),
    UntrackedStatusNote,
    Analysis(AnalysisScene),
    RefactorGen(super::refactor_gen_scenes::RefactorGenScene),
    Web(super::web_scenes::WebScene),
    TestDebug(super::test_debug_scenes::TestDebugScene),
    NavWorkbench(NavWorkbenchScene),
    Frameworks(super::frameworks_scenes::FrameworksScene),
    Scopes(ScopesScene),
    StatusItems(StatusItemsScene),
    Python(super::python_scenes::PythonScene),
    Rust(super::rust_scenes::RustScene),
    AgentChat(super::agent_chat_scenes::AgentChatScene),
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ScopesScene {
    Settings,
    SettingsInvalid,
    FindPicker,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StatusItemsScene {
    Live,
    Idle,
    Narrow,
    KeepAwakeMenu,
    TerminalsMenu,
    PortsPopover,
    PortsEmpty,
    TasksPopover,
    ContextMenu,
    OverflowMenu,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FoldScene {
    Collapsed,
    CloserOnBodyRow,
    ChevronsHover,
    Nested,
    JsxImportsComment,
    Diagnostic,
    Selection,
    Telex,
    CaretPlaceholder,
    Zoom,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GitScene {
    WorktreeTrust,
    GutterMarkers,
    HunkPopup,
    DiffSideBySide,
    DiffUnified,
    MergeView,
    MergeResolved,
    BranchesPopup,
    BranchActions,
    BranchNew,
    WidgetOff,
    SyncProgress,
    SyncError,
    CloneDialog,
    CloneProgress,
    CloneInvalid,
    CommitWindow,
    CommitComposing,
    CommitAmend,
    Log,
    RevisionDiff,
    LogFiltered,
    LogFilterTelex,
    LogEmpty,
    HistoryFile,
    HistorySelection,
    EditorMenuGit,
    TreeMenuGit,
    StashList,
    StashDialog,
    StashDropConfirm,
    Annotate,
    AnnotateHover,
    InlineAuthor,
    VersionControlSettings,
    VcsOperations,
    VcsOperationsFiltered,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SearchScene {
    Results,
    Empty,
    Searching,
    Telex,
    PinnedTabs,
    Preview,
    ReplacePreview,
    ReplaceOutcome,
    UsagesResults,
    UsagesEmpty,
    UsagesPopup,
    UsagesPopupAnalysing,
    EverywhereAll,
    EverywhereClasses,
    EverywhereText,
    EverywhereTelex,
}

impl SearchScene {
    pub fn is_everywhere(self) -> bool {
        matches!(
            self,
            Self::EverywhereAll
                | Self::EverywhereClasses
                | Self::EverywhereText
                | Self::EverywhereTelex
        )
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DebugScene {
    GutterBreakpoints,
    WindowPaused,
    Console,
    WindowEmpty,
    PausedLine,
    Variables,
    Watches,
    WatchTelex,
    Evaluate,
    EvaluateTelex,
    QuickEvaluate,
    HoverValue,
    TestPaused,
    ConsoleRepl,
    ConsoleMultiline,
    ConsoleTelex,
    ConsoleCompletion,
    ConsoleRunning,
    AttachPicker,
    AttachPickerTelex,
    AttachPickerEmpty,
    Attached,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TestScene {
    GutterIcons,
    GutterMenu,
    WindowResults,
    WindowFailedOutput,
    WindowEmpty,
    WindowSearchTelex,
    SubjectChooser,
    GutterMenuDebug,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ChromeScene {
    NpmScriptsManagers,
    RunConfigManager,
    HeaderWidgets,
    HeaderNarrow,
    HeaderOverflowMenu,
    HeaderProjectMenu,
    HeaderRunning,
    Welcome,
    WelcomeSearch,
    WelcomeEmpty,
    DocksThreeSides,
    StripeMoveMenu,
    DockMaximized,
}

impl ChromeScene {
    pub fn is_welcome(self) -> bool {
        matches!(
            self,
            Self::Welcome | Self::WelcomeSearch | Self::WelcomeEmpty
        )
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BreakpointScene {
    GutterKinds,
    Popover,
    PopoverLogpoint,
    PopoverTelex,
    PopoverUnsupported,
    List,
    ListEmpty,
    ListExceptions,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum JsonScene {
    Diagnostics,
    StrictComment,
    JsoncComments,
    Json5Highlight,
    Offline,
    SchemaMapped,
    SettingsSchema,
    CompletionKeys,
    CompletionValues,
    Hover,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NavScene {
    Structure,
    StructureEmpty,
    StructureNoServer,
    StructureFilter,
    StructureFilterTelex,
    StructureSorted,
    BreadcrumbsBottom,
    BreadcrumbsTop,
    BreadcrumbsSiblings,
    CallHierarchyCallers,
    CallHierarchyCallees,
    CallHierarchyRecursive,
    CallHierarchyEmpty,
    CallHierarchyError,
    RecentLocations,
    RecentLocationsFiltered,
    RecentLocationsTelex,
    RecentLocationsEmpty,
    RecentLocationsChanged,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum InsightScene {
    Hints,
    HintsDefaults,
    HintsTelex,
    TypeInfo,
    TypeInfoSelection,
    TypeInfoEmpty,
    QuickDefinition,
    QuickDefinitionMulti,
    QuickDefinitionEmpty,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ViewScene {
    RegionsFolded,
    RegionsUnfolded,
    IndentGuides,
    SplitRight,
    SplitDown,
    ColumnBlock,
    ColumnBlockTelex,
    SoftWrap,
    SoftWrapMarkdown,
    StickyLines,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AssistScene {
    WordExpansion,
    History,
    HistoryMulti,
    HistoryTelex,
    HistoryEmpty,
    HistoryNoMatch,
    Chooser,
    ChooserTelex,
    ChooserConflict,
    ChooserNewFile,
}

#[derive(Debug)]
pub struct Scene {
    pub name: &'static str,
    pub tree_required: bool,
    pub tooltip_required: bool,
    pub steps: &'static [Step],
}
pub const SCENES: &[Scene] = &[
    Scene {
        name: "hover-doc",
        tree_required: true,
        tooltip_required: false,
        steps: &[
            Step::ShowShell,
            Step::MainTree,
            Step::MainDocuments,
            Step::FocusEditor,
            Step::HoverDoc,
        ],
    },
    Scene {
        name: "signature",
        tree_required: true,
        tooltip_required: false,
        steps: &[
            Step::ShowShell,
            Step::MainTree,
            Step::MainDocuments,
            Step::FocusEditor,
            Step::Signature,
        ],
    },
    Scene {
        name: "usages",
        tree_required: true,
        tooltip_required: false,
        steps: &[
            Step::ShowShell,
            Step::MainTree,
            Step::MainDocuments,
            Step::FocusEditor,
            Step::Usages,
        ],
    },
    Scene {
        name: "file-structure",
        tree_required: true,
        tooltip_required: false,
        steps: &[
            Step::ShowShell,
            Step::MainTree,
            Step::MainDocuments,
            Step::FocusEditor,
            Step::FileStructure,
        ],
    },
    Scene {
        name: "file-structure-query",
        tree_required: true,
        tooltip_required: false,
        steps: &[
            Step::ShowShell,
            Step::MainTree,
            Step::MainDocuments,
            Step::FocusEditor,
            Step::FileStructureQuery,
        ],
    },
    Scene {
        name: "workspace-symbols",
        tree_required: true,
        tooltip_required: false,
        steps: &[
            Step::ShowShell,
            Step::MainTree,
            Step::MainDocuments,
            Step::FocusEditor,
            Step::WorkspaceSymbols,
        ],
    },
    Scene {
        name: "targets",
        tree_required: true,
        tooltip_required: false,
        steps: &[
            Step::ShowShell,
            Step::MainTree,
            Step::MainDocuments,
            Step::FocusEditor,
            Step::Targets,
        ],
    },
    Scene {
        name: "problems",
        tree_required: true,
        tooltip_required: false,
        steps: &[
            Step::ShowShell,
            Step::MainTree,
            Step::MainDocuments,
            Step::FocusEditor,
            Step::Problems,
        ],
    },
    Scene {
        name: "deprecated",
        tree_required: true,
        tooltip_required: false,
        steps: &[
            Step::ShowShell,
            Step::MainTree,
            Step::MainDocuments,
            Step::FocusEditor,
            Step::Deprecated,
        ],
    },
    Scene {
        name: "find-bar",
        tree_required: true,
        tooltip_required: false,
        steps: &[
            Step::ShowShell,
            Step::MainTree,
            Step::MainDocuments,
            Step::FocusEditor,
            Step::FindBar,
        ],
    },
    Scene {
        name: "replace",
        tree_required: true,
        tooltip_required: false,
        steps: &[
            Step::ShowShell,
            Step::MainTree,
            Step::MainDocuments,
            Step::FocusEditor,
            Step::Replace,
        ],
    },
    Scene {
        name: "find-no-results",
        tree_required: true,
        tooltip_required: false,
        steps: &[
            Step::ShowShell,
            Step::MainTree,
            Step::MainDocuments,
            Step::FocusEditor,
            Step::FindNoResults,
        ],
    },
    Scene {
        name: "find-invalid-regex",
        tree_required: true,
        tooltip_required: false,
        steps: &[
            Step::ShowShell,
            Step::MainTree,
            Step::MainDocuments,
            Step::FocusEditor,
            Step::FindInvalidRegex,
        ],
    },
    Scene {
        name: "find-in-selection",
        tree_required: true,
        tooltip_required: false,
        steps: &[
            Step::ShowShell,
            Step::MainTree,
            Step::MainDocuments,
            Step::FocusEditor,
            Step::FindInSelection,
        ],
    },
    Scene {
        name: "multi-caret",
        tree_required: true,
        tooltip_required: false,
        steps: &[
            Step::ShowShell,
            Step::MainTree,
            Step::MainDocuments,
            Step::FocusEditor,
            Step::MultiCaret,
        ],
    },
    Scene {
        name: "fold-collapsed",
        tree_required: true,
        tooltip_required: false,
        steps: &[
            Step::ShowShell,
            Step::MainTree,
            Step::FocusEditor,
            Step::Fold(FoldScene::Collapsed),
        ],
    },
    Scene {
        name: "fold-closer-on-body-row",
        tree_required: true,
        tooltip_required: false,
        steps: &[
            Step::ShowShell,
            Step::MainTree,
            Step::FocusEditor,
            Step::Fold(FoldScene::CloserOnBodyRow),
        ],
    },
    Scene {
        name: "fold-chevrons-hover",
        tree_required: true,
        tooltip_required: false,
        steps: &[
            Step::ShowShell,
            Step::MainTree,
            Step::FocusEditor,
            Step::Fold(FoldScene::ChevronsHover),
        ],
    },
    Scene {
        name: "fold-nested",
        tree_required: true,
        tooltip_required: false,
        steps: &[
            Step::ShowShell,
            Step::MainTree,
            Step::FocusEditor,
            Step::Fold(FoldScene::Nested),
        ],
    },
    Scene {
        name: "fold-jsx-imports-comment",
        tree_required: true,
        tooltip_required: false,
        steps: &[
            Step::ShowShell,
            Step::MainTree,
            Step::FocusEditor,
            Step::Fold(FoldScene::JsxImportsComment),
        ],
    },
    Scene {
        name: "fold-diagnostic",
        tree_required: true,
        tooltip_required: false,
        steps: &[
            Step::ShowShell,
            Step::MainTree,
            Step::FocusEditor,
            Step::Fold(FoldScene::Diagnostic),
        ],
    },
    Scene {
        name: "fold-selection",
        tree_required: true,
        tooltip_required: false,
        steps: &[
            Step::ShowShell,
            Step::MainTree,
            Step::FocusEditor,
            Step::Fold(FoldScene::Selection),
        ],
    },
    Scene {
        name: "fold-telex",
        tree_required: true,
        tooltip_required: false,
        steps: &[
            Step::ShowShell,
            Step::MainTree,
            Step::FocusEditor,
            Step::Fold(FoldScene::Telex),
        ],
    },
    Scene {
        name: "fold-caret-placeholder",
        tree_required: true,
        tooltip_required: false,
        steps: &[
            Step::ShowShell,
            Step::MainTree,
            Step::FocusEditor,
            Step::Fold(FoldScene::CaretPlaceholder),
        ],
    },
    Scene {
        name: "fold-zoom",
        tree_required: true,
        tooltip_required: false,
        steps: &[
            Step::ShowShell,
            Step::MainTree,
            Step::FocusEditor,
            Step::Fold(FoldScene::Zoom),
        ],
    },
    Scene {
        name: "perf-fold",
        tree_required: false,
        tooltip_required: false,
        steps: &[Step::ShowShell],
    },
    Scene {
        name: "occurrences",
        tree_required: true,
        tooltip_required: false,
        steps: &[
            Step::ShowShell,
            Step::MainTree,
            Step::MainDocuments,
            Step::FocusEditor,
            Step::Occurrences,
        ],
    },
    Scene {
        name: "settings-error",
        tree_required: true,
        tooltip_required: false,
        steps: &[
            Step::ShowShell,
            Step::MainTree,
            Step::SettingsError,
            Step::FocusEditor,
        ],
    },
    Scene {
        name: "palette",
        tree_required: true,
        tooltip_required: false,
        steps: &[
            Step::ShowShell,
            Step::MainTree,
            Step::MainDocuments,
            Step::FocusEditor,
            Step::Palette,
        ],
    },
    Scene {
        name: "quick-open",
        tree_required: true,
        tooltip_required: false,
        steps: &[
            Step::ShowShell,
            Step::MainTree,
            Step::MainDocuments,
            Step::FocusEditor,
            Step::QuickOpen,
        ],
    },
    Scene {
        name: "recent-files",
        tree_required: true,
        tooltip_required: false,
        steps: &[
            Step::ShowShell,
            Step::MainTree,
            Step::MainDocuments,
            Step::FocusEditor,
            Step::RecentFiles,
        ],
    },
    Scene {
        name: "go-to-line",
        tree_required: true,
        tooltip_required: false,
        steps: &[
            Step::ShowShell,
            Step::MainTree,
            Step::MainDocuments,
            Step::FocusEditor,
            Step::GoToLine,
        ],
    },
    Scene {
        name: "switcher",
        tree_required: true,
        tooltip_required: false,
        steps: &[
            Step::ShowShell,
            Step::MainTree,
            Step::MainDocuments,
            Step::FocusEditor,
            Step::Switcher,
        ],
    },
    Scene {
        name: "completion-member",
        tree_required: true,
        tooltip_required: false,
        steps: &[
            Step::ShowShell,
            Step::MainTree,
            Step::MainDocuments,
            Step::FocusEditor,
            Step::Completion,
        ],
    },
    Scene {
        name: "completion-doc",
        tree_required: true,
        tooltip_required: false,
        steps: &[
            Step::ShowShell,
            Step::MainTree,
            Step::MainDocuments,
            Step::FocusEditor,
            Step::Completion,
        ],
    },
    Scene {
        name: "completion-doc-narrow",
        tree_required: true,
        tooltip_required: false,
        steps: &[
            Step::ShowShell,
            Step::MainTree,
            Step::MainDocuments,
            Step::FocusEditor,
            Step::Completion,
        ],
    },
    Scene {
        name: "completion-flip",
        tree_required: true,
        tooltip_required: false,
        steps: &[
            Step::ShowShell,
            Step::MainTree,
            Step::MainDocuments,
            Step::FocusEditor,
            Step::Completion,
        ],
    },
    Scene {
        name: "completion-with-signature",
        tree_required: true,
        tooltip_required: false,
        steps: &[
            Step::ShowShell,
            Step::MainTree,
            Step::MainDocuments,
            Step::FocusEditor,
            Step::Completion,
        ],
    },
    Scene {
        name: "completion-auto-import",
        tree_required: true,
        tooltip_required: false,
        steps: &[
            Step::ShowShell,
            Step::MainTree,
            Step::MainDocuments,
            Step::FocusEditor,
            Step::Completion,
        ],
    },
    Scene {
        name: "completion-deprecated",
        tree_required: true,
        tooltip_required: false,
        steps: &[
            Step::ShowShell,
            Step::MainTree,
            Step::MainDocuments,
            Step::FocusEditor,
            Step::Completion,
        ],
    },
    Scene {
        name: "completion-long",
        tree_required: true,
        tooltip_required: false,
        steps: &[
            Step::ShowShell,
            Step::MainTree,
            Step::MainDocuments,
            Step::FocusEditor,
            Step::Completion,
        ],
    },
    Scene {
        name: "completion-telex",
        tree_required: true,
        tooltip_required: false,
        steps: &[
            Step::ShowShell,
            Step::MainTree,
            Step::MainDocuments,
            Step::FocusEditor,
            Step::Completion,
        ],
    },
    Scene {
        name: "completion-multi-caret",
        tree_required: true,
        tooltip_required: false,
        steps: &[
            Step::ShowShell,
            Step::MainTree,
            Step::MainDocuments,
            Step::FocusEditor,
            Step::Completion,
        ],
    },
    Scene {
        name: "snippet-session",
        tree_required: true,
        tooltip_required: false,
        steps: &[
            Step::ShowShell,
            Step::MainTree,
            Step::MainDocuments,
            Step::FocusEditor,
            Step::Completion,
        ],
    },
    Scene {
        name: "completion-tsx",
        tree_required: true,
        tooltip_required: false,
        steps: &[
            Step::ShowShell,
            Step::MainTree,
            Step::MainDocuments,
            Step::FocusEditor,
            Step::Completion,
        ],
    },
    Scene {
        name: "completion-empty",
        tree_required: true,
        tooltip_required: false,
        steps: &[
            Step::ShowShell,
            Step::MainTree,
            Step::MainDocuments,
            Step::FocusEditor,
            Step::Completion,
        ],
    },
    Scene {
        name: "perf-lsp",
        tree_required: false,
        tooltip_required: false,
        steps: &[Step::ShowShell],
    },
    Scene {
        name: "perf-completion",
        tree_required: false,
        tooltip_required: false,
        steps: &[Step::ShowShell],
    },
    Scene {
        name: "perf-find",
        tree_required: false,
        tooltip_required: false,
        steps: &[Step::ShowShell],
    },
    Scene {
        name: "perf-carets",
        tree_required: false,
        tooltip_required: false,
        steps: &[Step::ShowShell],
    },
    Scene {
        name: "perf-palette",
        tree_required: false,
        tooltip_required: false,
        steps: &[Step::ShowShell],
    },
    Scene {
        name: "status-not-found",
        tree_required: false,
        tooltip_required: false,
        steps: &[Step::ShowShell, Step::NotFoundDocument, Step::FocusEditor],
    },
    Scene {
        name: "perf-busy",
        tree_required: false,
        tooltip_required: false,
        steps: &[Step::ShowShell],
    },
    Scene {
        name: "dialog-trust",
        tree_required: true,
        tooltip_required: false,
        steps: &[
            Step::ShowShell,
            Step::MainTree,
            Step::MainDocuments,
            Step::FocusEditor,
        ],
    },
    Scene {
        name: "syntax-tsx",
        tree_required: false,
        tooltip_required: false,
        steps: &[Step::ShowShell, Step::SyntaxTsx, Step::FocusEditor],
    },
    Scene {
        name: "large-file",
        tree_required: false,
        tooltip_required: false,
        steps: &[Step::ShowShell, Step::LargeFile, Step::FocusEditor],
    },
    Scene {
        name: "perf-memory",
        tree_required: false,
        tooltip_required: false,
        steps: &[Step::ShowShell],
    },
    Scene {
        name: "perf-file",
        tree_required: false,
        tooltip_required: false,
        steps: &[Step::ShowShell],
    },
    Scene {
        name: "menu-project",
        tree_required: true,
        tooltip_required: false,
        steps: &[
            Step::ShowShell,
            Step::MainTree,
            Step::MainDocuments,
            Step::FocusEditor,
            Step::ProjectMenu,
        ],
    },
    Scene {
        name: "tooltip-disabled",
        tree_required: true,
        tooltip_required: true,
        steps: &[
            Step::ShowShell,
            Step::MainTree,
            Step::MainDocuments,
            Step::FocusEditor,
            Step::HoverRun,
        ],
    },
    Scene {
        name: "menu-context-tab",
        tree_required: true,
        tooltip_required: false,
        steps: &[
            Step::ShowShell,
            Step::MainTree,
            Step::MainDocuments,
            Step::FocusEditor,
            Step::TabMenu,
        ],
    },
    Scene {
        name: "menu-context-editor",
        tree_required: true,
        tooltip_required: false,
        steps: &[
            Step::ShowShell,
            Step::MainTree,
            Step::MainDocuments,
            Step::FocusEditor,
            Step::EditorMenu,
        ],
    },
    Scene {
        name: "menu-context-tree",
        tree_required: true,
        tooltip_required: false,
        steps: &[
            Step::ShowShell,
            Step::MainTree,
            Step::MainDocuments,
            Step::FocusEditor,
            Step::TreeMenu,
        ],
    },
    Scene {
        name: "dialog-quit",
        tree_required: true,
        tooltip_required: false,
        steps: &[
            Step::ShowShell,
            Step::MainTree,
            Step::MainDocuments,
            Step::FocusEditor,
            Step::Quit,
        ],
    },
    Scene {
        name: "dialog-conflict",
        tree_required: true,
        tooltip_required: false,
        steps: &[
            Step::ShowShell,
            Step::MainTree,
            Step::MainDocuments,
            Step::FocusEditor,
            Step::SaveConflict,
        ],
    },
    Scene {
        name: "dialog-dirty-close",
        tree_required: true,
        tooltip_required: false,
        steps: &[
            Step::ShowShell,
            Step::MainTree,
            Step::MainDocuments,
            Step::DirtyClose,
            Step::FocusEditor,
        ],
    },
    Scene {
        name: "project-hidden",
        tree_required: true,
        tooltip_required: false,
        steps: &[
            Step::ShowShell,
            Step::MainTree,
            Step::MainDocuments,
            Step::FocusEditor,
            Step::ToggleProject,
        ],
    },
    Scene {
        name: "perf-open",
        tree_required: false,
        tooltip_required: false,
        steps: &[Step::ShowShell],
    },
    Scene {
        name: "perf-tree",
        tree_required: false,
        tooltip_required: false,
        steps: &[Step::ShowShell],
    },
    Scene {
        name: "specimen",
        tree_required: false,
        tooltip_required: false,
        steps: &[Step::ShowSpecimen],
    },
    Scene {
        name: "shell",
        tree_required: false,
        tooltip_required: false,
        steps: &[Step::ShowShell],
    },
    Scene {
        name: "tooltip-live",
        tree_required: false,
        tooltip_required: true,
        steps: &[Step::ShowShell, Step::HoverBack],
    },
    Scene {
        name: "main",
        tree_required: true,
        tooltip_required: false,
        steps: &[
            Step::ShowShell,
            Step::MainTree,
            Step::MainDocuments,
            Step::FocusEditor,
        ],
    },
    Scene {
        name: "tree-stress",
        tree_required: true,
        tooltip_required: false,
        steps: &[Step::ShowShell, Step::StressTree],
    },
    Scene {
        name: "tree-long-name",
        tree_required: true,
        tooltip_required: false,
        steps: &[Step::ShowShell, Step::LongNameTree],
    },
    Scene {
        name: "tree-new-file",
        tree_required: true,
        tooltip_required: false,
        steps: &[Step::ShowShell, Step::MainTree, Step::TreeNewFile],
    },
    Scene {
        name: "tree-rename",
        tree_required: true,
        tooltip_required: false,
        steps: &[Step::ShowShell, Step::MainTree, Step::TreeRename],
    },
    Scene {
        name: "tree-rename-telex",
        tree_required: true,
        tooltip_required: false,
        steps: &[Step::ShowShell, Step::MainTree, Step::TreeRenameTelex],
    },
    Scene {
        name: "tree-rename-error",
        tree_required: true,
        tooltip_required: false,
        steps: &[Step::ShowShell, Step::MainTree, Step::TreeRenameError],
    },
    Scene {
        name: "status-file",
        tree_required: false,
        tooltip_required: false,
        steps: &[Step::ShowShell, Step::StatusFile],
    },
    Scene {
        name: "status-file-readonly",
        tree_required: false,
        tooltip_required: false,
        steps: &[Step::ShowShell, Step::StatusFileReadOnly],
    },
    Scene {
        name: "typescript-picker",
        tree_required: true,
        tooltip_required: false,
        steps: &[Step::ShowShell, Step::MainTree, Step::TypeScriptPicker],
    },
    Scene {
        name: "typescript-picker-untrusted",
        tree_required: true,
        tooltip_required: false,
        steps: &[
            Step::ShowShell,
            Step::MainTree,
            Step::TypeScriptPickerUntrusted,
        ],
    },
    Scene {
        name: "menu-open-recent",
        tree_required: true,
        tooltip_required: false,
        steps: &[Step::ShowShell, Step::MainTree, Step::OpenRecentMenu],
    },
    Scene {
        name: "dialog-trash",
        tree_required: true,
        tooltip_required: false,
        steps: &[Step::ShowShell, Step::MainTree, Step::TrashPrompt],
    },
    Scene {
        name: "tree-reveal",
        tree_required: false,
        tooltip_required: false,
        steps: &[Step::ShowShell, Step::RevealFile],
    },
    Scene {
        name: "dock-empty",
        tree_required: true,
        tooltip_required: false,
        steps: &[Step::ShowShell, Step::MainTree, Step::DockEmpty],
    },
    Scene {
        name: "dock-terminal",
        tree_required: true,
        tooltip_required: false,
        steps: &[Step::ShowShell, Step::MainTree, Step::DockTerminal],
    },
    Scene {
        name: "dock-terminal-untrusted",
        tree_required: true,
        tooltip_required: false,
        steps: &[Step::ShowShell, Step::MainTree, Step::DockTerminalUntrusted],
    },
    Scene {
        name: "dock-terminal-telex",
        tree_required: true,
        tooltip_required: false,
        steps: &[Step::ShowShell, Step::MainTree, Step::DockTerminalTelex],
    },
    Scene {
        name: "dock-terminal-selection",
        tree_required: true,
        tooltip_required: false,
        steps: &[Step::ShowShell, Step::MainTree, Step::DockTerminalSelection],
    },
    Scene {
        name: "run-running",
        tree_required: true,
        tooltip_required: false,
        steps: &[Step::ShowShell, Step::MainTree, Step::RunRunning],
    },
    Scene {
        name: "run-failed",
        tree_required: true,
        tooltip_required: false,
        steps: &[Step::ShowShell, Step::MainTree, Step::RunFailed],
    },
    Scene {
        name: "npm-scripts",
        tree_required: true,
        tooltip_required: false,
        steps: &[Step::ShowShell, Step::MainTree, Step::NpmScripts],
    },
    Scene {
        name: "npm-scripts-untrusted",
        tree_required: true,
        tooltip_required: false,
        steps: &[Step::ShowShell, Step::MainTree, Step::NpmScriptsUntrusted],
    },
    Scene {
        name: "run-dialog-script",
        tree_required: true,
        tooltip_required: false,
        steps: &[Step::ShowShell, Step::MainTree, Step::RunDialogScript],
    },
    Scene {
        name: "run-dialog-command-invalid",
        tree_required: true,
        tooltip_required: false,
        steps: &[
            Step::ShowShell,
            Step::MainTree,
            Step::RunDialogCommandInvalid,
        ],
    },
    Scene {
        name: "run-dialog-telex",
        tree_required: true,
        tooltip_required: false,
        steps: &[Step::ShowShell, Step::MainTree, Step::RunDialogTelex],
    },
    Scene {
        name: "run-selector-menu",
        tree_required: true,
        tooltip_required: false,
        steps: &[Step::ShowShell, Step::MainTree, Step::RunSelectorMenu],
    },
    Scene {
        name: "run-dev-server",
        tree_required: true,
        tooltip_required: false,
        steps: &[Step::ShowShell, Step::MainTree, Step::RunDevServer],
    },
    Scene {
        name: "services",
        tree_required: true,
        tooltip_required: false,
        steps: &[Step::ShowShell, Step::MainTree, Step::Services],
    },
    Scene {
        name: "git-worktree-trust",
        tree_required: false,
        tooltip_required: false,
        steps: &[Step::ShowShell, Step::Git(GitScene::WorktreeTrust)],
    },
    Scene {
        name: "git-gutter-markers",
        tree_required: false,
        tooltip_required: false,
        steps: &[Step::ShowShell, Step::Git(GitScene::GutterMarkers)],
    },
    Scene {
        name: "git-hunk-popup",
        tree_required: false,
        tooltip_required: false,
        steps: &[Step::ShowShell, Step::Git(GitScene::HunkPopup)],
    },
    Scene {
        name: "perf-git",
        tree_required: false,
        tooltip_required: false,
        steps: &[Step::ShowShell],
    },
    Scene {
        name: "git-diff-side-by-side",
        tree_required: false,
        tooltip_required: false,
        steps: &[Step::ShowShell, Step::Git(GitScene::DiffSideBySide)],
    },
    Scene {
        name: "git-diff-unified",
        tree_required: false,
        tooltip_required: false,
        steps: &[Step::ShowShell, Step::Git(GitScene::DiffUnified)],
    },
    Scene {
        name: "git-merge-view",
        tree_required: false,
        tooltip_required: false,
        steps: &[Step::ShowShell, Step::Git(GitScene::MergeView)],
    },
    Scene {
        name: "git-merge-resolved",
        tree_required: false,
        tooltip_required: false,
        steps: &[Step::ShowShell, Step::Git(GitScene::MergeResolved)],
    },
    Scene {
        name: "git-branches-popup",
        tree_required: false,
        tooltip_required: false,
        steps: &[Step::ShowShell, Step::Git(GitScene::BranchesPopup)],
    },
    Scene {
        name: "git-branch-actions",
        tree_required: false,
        tooltip_required: false,
        steps: &[Step::ShowShell, Step::Git(GitScene::BranchActions)],
    },
    Scene {
        name: "git-branch-new",
        tree_required: false,
        tooltip_required: false,
        steps: &[Step::ShowShell, Step::Git(GitScene::BranchNew)],
    },
    Scene {
        name: "git-widget-off",
        tree_required: false,
        tooltip_required: false,
        steps: &[Step::ShowShell, Step::Git(GitScene::WidgetOff)],
    },
    Scene {
        name: "git-sync-progress",
        tree_required: false,
        tooltip_required: false,
        steps: &[Step::ShowShell, Step::Git(GitScene::SyncProgress)],
    },
    Scene {
        name: "git-sync-error",
        tree_required: false,
        tooltip_required: false,
        steps: &[Step::ShowShell, Step::Git(GitScene::SyncError)],
    },
    Scene {
        name: "git-clone-dialog",
        tree_required: false,
        tooltip_required: false,
        steps: &[Step::ShowShell, Step::Git(GitScene::CloneDialog)],
    },
    Scene {
        name: "git-clone-progress",
        tree_required: false,
        tooltip_required: false,
        steps: &[Step::ShowShell, Step::Git(GitScene::CloneProgress)],
    },
    Scene {
        name: "git-clone-invalid",
        tree_required: false,
        tooltip_required: false,
        steps: &[Step::ShowShell, Step::Git(GitScene::CloneInvalid)],
    },
    Scene {
        name: "git-commit-window",
        tree_required: false,
        tooltip_required: false,
        steps: &[Step::ShowShell, Step::Git(GitScene::CommitWindow)],
    },
    Scene {
        name: "git-commit-composing",
        tree_required: false,
        tooltip_required: false,
        steps: &[Step::ShowShell, Step::Git(GitScene::CommitComposing)],
    },
    Scene {
        name: "git-commit-amend",
        tree_required: false,
        tooltip_required: false,
        steps: &[Step::ShowShell, Step::Git(GitScene::CommitAmend)],
    },
    Scene {
        name: "find-in-files-results",
        tree_required: false,
        tooltip_required: false,
        steps: &[Step::ShowShell, Step::Search(SearchScene::Results)],
    },
    Scene {
        name: "find-in-files-empty",
        tree_required: false,
        tooltip_required: false,
        steps: &[Step::ShowShell, Step::Search(SearchScene::Empty)],
    },
    Scene {
        name: "find-in-files-searching",
        tree_required: false,
        tooltip_required: false,
        steps: &[Step::ShowShell, Step::Search(SearchScene::Searching)],
    },
    Scene {
        name: "find-in-files-telex",
        tree_required: false,
        tooltip_required: false,
        steps: &[Step::ShowShell, Step::Search(SearchScene::Telex)],
    },
    Scene {
        name: "perf-find-tree",
        tree_required: false,
        tooltip_required: false,
        steps: &[Step::ShowShell],
    },
    Scene {
        name: "find-window-pinned-tabs",
        tree_required: false,
        tooltip_required: false,
        steps: &[Step::ShowShell, Step::Search(SearchScene::PinnedTabs)],
    },
    Scene {
        name: "find-window-preview",
        tree_required: false,
        tooltip_required: false,
        steps: &[Step::ShowShell, Step::Search(SearchScene::Preview)],
    },
    Scene {
        name: "replace-in-files-preview",
        tree_required: false,
        tooltip_required: false,
        steps: &[Step::ShowShell, Step::Search(SearchScene::ReplacePreview)],
    },
    Scene {
        name: "replace-in-files-outcome",
        tree_required: false,
        tooltip_required: false,
        steps: &[Step::ShowShell, Step::Search(SearchScene::ReplaceOutcome)],
    },
    Scene {
        name: "perf-replace-preview",
        tree_required: false,
        tooltip_required: false,
        steps: &[Step::ShowShell],
    },
    Scene {
        name: "find-usages-results",
        tree_required: false,
        tooltip_required: false,
        steps: &[Step::ShowShell, Step::Search(SearchScene::UsagesResults)],
    },
    Scene {
        name: "find-usages-empty",
        tree_required: false,
        tooltip_required: false,
        steps: &[Step::ShowShell, Step::Search(SearchScene::UsagesEmpty)],
    },
    Scene {
        name: "perf-usages",
        tree_required: false,
        tooltip_required: false,
        steps: &[Step::ShowShell],
    },
    Scene {
        name: "usages-popup",
        tree_required: false,
        tooltip_required: false,
        steps: &[Step::ShowShell, Step::Search(SearchScene::UsagesPopup)],
    },
    Scene {
        name: "usages-popup-analysing",
        tree_required: false,
        tooltip_required: false,
        steps: &[
            Step::ShowShell,
            Step::Search(SearchScene::UsagesPopupAnalysing),
        ],
    },
    Scene {
        name: "search-everywhere-all",
        tree_required: false,
        tooltip_required: false,
        steps: &[Step::ShowShell, Step::Search(SearchScene::EverywhereAll)],
    },
    Scene {
        name: "search-everywhere-classes",
        tree_required: false,
        tooltip_required: false,
        steps: &[
            Step::ShowShell,
            Step::Search(SearchScene::EverywhereClasses),
        ],
    },
    Scene {
        name: "search-everywhere-text",
        tree_required: false,
        tooltip_required: false,
        steps: &[Step::ShowShell, Step::Search(SearchScene::EverywhereText)],
    },
    Scene {
        name: "search-everywhere-telex",
        tree_required: false,
        tooltip_required: false,
        steps: &[Step::ShowShell, Step::Search(SearchScene::EverywhereTelex)],
    },
    Scene {
        name: "perf-search-everywhere",
        tree_required: false,
        tooltip_required: false,
        steps: &[Step::ShowShell],
    },
    Scene {
        name: "gutter-breakpoints",
        tree_required: false,
        tooltip_required: false,
        steps: &[Step::ShowShell, Step::Debug(DebugScene::GutterBreakpoints)],
    },
    Scene {
        name: "debug-window-paused",
        tree_required: false,
        tooltip_required: false,
        steps: &[Step::ShowShell, Step::Debug(DebugScene::WindowPaused)],
    },
    Scene {
        name: "debug-console",
        tree_required: false,
        tooltip_required: false,
        steps: &[Step::ShowShell, Step::Debug(DebugScene::Console)],
    },
    Scene {
        name: "debug-window-empty",
        tree_required: false,
        tooltip_required: false,
        steps: &[Step::ShowShell, Step::Debug(DebugScene::WindowEmpty)],
    },
    Scene {
        name: "debug-paused-line",
        tree_required: false,
        tooltip_required: false,
        steps: &[Step::ShowShell, Step::Debug(DebugScene::PausedLine)],
    },
    Scene {
        name: "debug-variables",
        tree_required: false,
        tooltip_required: false,
        steps: &[Step::ShowShell, Step::Debug(DebugScene::Variables)],
    },
    Scene {
        name: "debug-watches",
        tree_required: false,
        tooltip_required: false,
        steps: &[Step::ShowShell, Step::Debug(DebugScene::Watches)],
    },
    Scene {
        name: "debug-watch-telex",
        tree_required: false,
        tooltip_required: false,
        steps: &[Step::ShowShell, Step::Debug(DebugScene::WatchTelex)],
    },
    Scene {
        name: "perf-debug-vars",
        tree_required: false,
        tooltip_required: false,
        steps: &[Step::ShowShell],
    },
    Scene {
        name: "debug-evaluate",
        tree_required: false,
        tooltip_required: false,
        steps: &[Step::ShowShell, Step::Debug(DebugScene::Evaluate)],
    },
    Scene {
        name: "debug-evaluate-telex",
        tree_required: false,
        tooltip_required: false,
        steps: &[Step::ShowShell, Step::Debug(DebugScene::EvaluateTelex)],
    },
    Scene {
        name: "debug-quick-evaluate",
        tree_required: false,
        tooltip_required: false,
        steps: &[Step::ShowShell, Step::Debug(DebugScene::QuickEvaluate)],
    },
    Scene {
        name: "debug-hover-value",
        tree_required: false,
        tooltip_required: false,
        steps: &[Step::ShowShell, Step::Debug(DebugScene::HoverValue)],
    },
    Scene {
        name: "tests-gutter-icons",
        tree_required: false,
        tooltip_required: false,
        steps: &[Step::ShowShell, Step::Tests(TestScene::GutterIcons)],
    },
    Scene {
        name: "tests-gutter-menu",
        tree_required: false,
        tooltip_required: false,
        steps: &[Step::ShowShell, Step::Tests(TestScene::GutterMenu)],
    },
    Scene {
        name: "tests-window-results",
        tree_required: false,
        tooltip_required: false,
        steps: &[Step::ShowShell, Step::Tests(TestScene::WindowResults)],
    },
    Scene {
        name: "tests-window-failed-output",
        tree_required: false,
        tooltip_required: false,
        steps: &[Step::ShowShell, Step::Tests(TestScene::WindowFailedOutput)],
    },
    Scene {
        name: "tests-window-empty",
        tree_required: false,
        tooltip_required: false,
        steps: &[Step::ShowShell, Step::Tests(TestScene::WindowEmpty)],
    },
    Scene {
        name: "tests-window-search-telex",
        tree_required: false,
        tooltip_required: false,
        steps: &[Step::ShowShell, Step::Tests(TestScene::WindowSearchTelex)],
    },
    Scene {
        name: "perf-test-tree",
        tree_required: false,
        tooltip_required: false,
        steps: &[Step::ShowShell],
    },
    Scene {
        name: "tests-subject-chooser",
        tree_required: false,
        tooltip_required: false,
        steps: &[Step::ShowShell, Step::Tests(TestScene::SubjectChooser)],
    },
    Scene {
        name: "tests-gutter-menu-debug",
        tree_required: false,
        tooltip_required: false,
        steps: &[Step::ShowShell, Step::Tests(TestScene::GutterMenuDebug)],
    },
    Scene {
        name: "debug-test-paused",
        tree_required: false,
        tooltip_required: false,
        steps: &[Step::ShowShell, Step::Debug(DebugScene::TestPaused)],
    },
    Scene {
        name: "npm-scripts-managers",
        tree_required: false,
        tooltip_required: false,
        steps: &[Step::Chrome(ChromeScene::NpmScriptsManagers)],
    },
    Scene {
        name: "run-config-manager",
        tree_required: false,
        tooltip_required: false,
        steps: &[Step::Chrome(ChromeScene::RunConfigManager)],
    },
    Scene {
        name: "header-widgets",
        tree_required: false,
        tooltip_required: false,
        steps: &[Step::Chrome(ChromeScene::HeaderWidgets)],
    },
    Scene {
        name: "header-narrow",
        tree_required: false,
        tooltip_required: false,
        steps: &[Step::Chrome(ChromeScene::HeaderNarrow)],
    },
    Scene {
        name: "header-overflow-menu",
        tree_required: false,
        tooltip_required: false,
        steps: &[Step::Chrome(ChromeScene::HeaderOverflowMenu)],
    },
    Scene {
        name: "header-project-menu",
        tree_required: false,
        tooltip_required: false,
        steps: &[Step::Chrome(ChromeScene::HeaderProjectMenu)],
    },
    Scene {
        name: "header-running",
        tree_required: false,
        tooltip_required: false,
        steps: &[Step::Chrome(ChromeScene::HeaderRunning)],
    },
    Scene {
        name: "welcome",
        tree_required: false,
        tooltip_required: false,
        steps: &[Step::Chrome(ChromeScene::Welcome)],
    },
    Scene {
        name: "welcome-search",
        tree_required: false,
        tooltip_required: false,
        steps: &[Step::Chrome(ChromeScene::WelcomeSearch)],
    },
    Scene {
        name: "welcome-empty",
        tree_required: false,
        tooltip_required: false,
        steps: &[Step::Chrome(ChromeScene::WelcomeEmpty)],
    },
    Scene {
        name: "docks-three-sides",
        tree_required: false,
        tooltip_required: false,
        steps: &[Step::Chrome(ChromeScene::DocksThreeSides)],
    },
    Scene {
        name: "stripe-move-menu",
        tree_required: false,
        tooltip_required: false,
        steps: &[Step::Chrome(ChromeScene::StripeMoveMenu)],
    },
    Scene {
        name: "dock-maximized",
        tree_required: false,
        tooltip_required: false,
        steps: &[Step::Chrome(ChromeScene::DockMaximized)],
    },
    Scene {
        name: "refactor-undo-conflict",
        tree_required: false,
        tooltip_required: false,
        steps: &[
            Step::ShowShell,
            Step::Refactor(super::refactor_scenes::RefactorScene::UndoConflict),
        ],
    },
    Scene {
        name: "refactor-preview",
        tree_required: true,
        tooltip_required: false,
        steps: &[
            Step::ShowShell,
            Step::MainTree,
            Step::Refactor(super::refactor_scenes::RefactorScene::Preview),
        ],
    },
    Scene {
        name: "refactor-preview-conflicts",
        tree_required: true,
        tooltip_required: false,
        steps: &[
            Step::ShowShell,
            Step::MainTree,
            Step::Refactor(super::refactor_scenes::RefactorScene::PreviewConflicts),
        ],
    },
    Scene {
        name: "refactor-preview-stale",
        tree_required: true,
        tooltip_required: false,
        steps: &[
            Step::ShowShell,
            Step::MainTree,
            Step::Refactor(super::refactor_scenes::RefactorScene::PreviewStale),
        ],
    },
    Scene {
        name: "intentions-popup",
        tree_required: false,
        tooltip_required: false,
        steps: &[
            Step::ShowShell,
            Step::Refactor(super::refactor_scenes::RefactorScene::Intentions),
        ],
    },
    Scene {
        name: "intentions-popup-filter-telex",
        tree_required: false,
        tooltip_required: false,
        steps: &[
            Step::ShowShell,
            Step::Refactor(super::refactor_scenes::RefactorScene::IntentionsTelex),
        ],
    },
    Scene {
        name: "intentions-popup-multi-file",
        tree_required: false,
        tooltip_required: false,
        steps: &[
            Step::ShowShell,
            Step::Refactor(super::refactor_scenes::RefactorScene::IntentionsMultiFile),
        ],
    },
    Scene {
        name: "intentions-popup-no-preview",
        tree_required: false,
        tooltip_required: false,
        steps: &[
            Step::ShowShell,
            Step::Refactor(super::refactor_scenes::RefactorScene::IntentionsUnavailable),
        ],
    },
    Scene {
        name: "intention-bulb",
        tree_required: false,
        tooltip_required: false,
        steps: &[
            Step::ShowShell,
            Step::Refactor(super::refactor_scenes::RefactorScene::IntentionBulb),
        ],
    },
    Scene {
        name: "intention-bulb-error",
        tree_required: false,
        tooltip_required: false,
        steps: &[
            Step::ShowShell,
            Step::Refactor(super::refactor_scenes::RefactorScene::IntentionBulbError),
        ],
    },
    Scene {
        name: "intention-bulb-clamped",
        tree_required: false,
        tooltip_required: false,
        steps: &[
            Step::ShowShell,
            Step::Refactor(super::refactor_scenes::RefactorScene::IntentionBulbClamped),
        ],
    },
    Scene {
        name: "rename-in-place",
        tree_required: false,
        tooltip_required: false,
        steps: &[
            Step::ShowShell,
            Step::Refactor(super::refactor_scenes::RefactorScene::RenameInPlace),
        ],
    },
    Scene {
        name: "rename-in-place-telex",
        tree_required: false,
        tooltip_required: false,
        steps: &[
            Step::ShowShell,
            Step::Refactor(super::refactor_scenes::RefactorScene::RenameInPlaceTelex),
        ],
    },
    Scene {
        name: "rename-dialog",
        tree_required: false,
        tooltip_required: false,
        steps: &[
            Step::ShowShell,
            Step::Refactor(super::refactor_scenes::RefactorScene::RenameDialog),
        ],
    },
    Scene {
        name: "rename-dialog-telex",
        tree_required: false,
        tooltip_required: false,
        steps: &[
            Step::ShowShell,
            Step::Refactor(super::refactor_scenes::RefactorScene::RenameDialogTelex),
        ],
    },
    Scene {
        name: "rename-unavailable",
        tree_required: false,
        tooltip_required: false,
        steps: &[
            Step::ShowShell,
            Step::Refactor(super::refactor_scenes::RefactorScene::RenameUnavailable),
        ],
    },
    Scene {
        name: "refactor-this",
        tree_required: false,
        tooltip_required: false,
        steps: &[
            Step::ShowShell,
            Step::Refactor(super::refactor_scenes::RefactorScene::RefactorThis),
        ],
    },
    Scene {
        name: "refactor-this-filter-telex",
        tree_required: false,
        tooltip_required: false,
        steps: &[
            Step::ShowShell,
            Step::Refactor(super::refactor_scenes::RefactorScene::RefactorThisTelex),
        ],
    },
    Scene {
        name: "refactor-scope-chooser",
        tree_required: false,
        tooltip_required: false,
        steps: &[
            Step::ShowShell,
            Step::Refactor(super::refactor_scenes::RefactorScene::RefactorScopeChooser),
        ],
    },
    Scene {
        name: "refactor-unavailable",
        tree_required: false,
        tooltip_required: false,
        steps: &[
            Step::ShowShell,
            Step::Refactor(super::refactor_scenes::RefactorScene::RefactorUnavailable),
        ],
    },
    Scene {
        name: "tree-move-dialog",
        tree_required: true,
        tooltip_required: false,
        steps: &[
            Step::ShowShell,
            Step::MainTree,
            Step::Refactor(super::refactor_scenes::RefactorScene::TreeMoveDialog),
        ],
    },
    Scene {
        name: "tree-move-dialog-telex",
        tree_required: true,
        tooltip_required: false,
        steps: &[
            Step::ShowShell,
            Step::MainTree,
            Step::Refactor(super::refactor_scenes::RefactorScene::TreeMoveDialogTelex),
        ],
    },
    Scene {
        name: "tree-move-error",
        tree_required: true,
        tooltip_required: false,
        steps: &[
            Step::ShowShell,
            Step::MainTree,
            Step::Refactor(super::refactor_scenes::RefactorScene::TreeMoveError),
        ],
    },
    Scene {
        name: "tree-copy-dialog",
        tree_required: true,
        tooltip_required: false,
        steps: &[
            Step::ShowShell,
            Step::MainTree,
            Step::Refactor(super::refactor_scenes::RefactorScene::TreeCopyDialog),
        ],
    },
    Scene {
        name: "intentions-popup-eslint",
        tree_required: true,
        tooltip_required: false,
        steps: &[
            Step::ShowShell,
            Step::MainTree,
            Step::Refactor(super::refactor_scenes::RefactorScene::IntentionsEslint),
        ],
    },
    Scene {
        name: "intentions-popup-eslint-loading",
        tree_required: true,
        tooltip_required: false,
        steps: &[
            Step::ShowShell,
            Step::MainTree,
            Step::Refactor(super::refactor_scenes::RefactorScene::IntentionsEslintLoading),
        ],
    },
    Scene {
        name: "perf-refactor",
        tree_required: true,
        tooltip_required: false,
        steps: &[Step::ShowShell],
    },
    Scene {
        name: "problems-window-file",
        tree_required: true,
        tooltip_required: false,
        steps: &[
            Step::ShowShell,
            Step::MainTree,
            Step::Quality(super::quality_scenes::QualityScene::File),
        ],
    },
    Scene {
        name: "problems-window-project",
        tree_required: true,
        tooltip_required: false,
        steps: &[
            Step::ShowShell,
            Step::MainTree,
            Step::Quality(super::quality_scenes::QualityScene::Project),
        ],
    },
    Scene {
        name: "problems-window-filtered",
        tree_required: true,
        tooltip_required: false,
        steps: &[
            Step::ShowShell,
            Step::MainTree,
            Step::Quality(super::quality_scenes::QualityScene::Filtered),
        ],
    },
    Scene {
        name: "problems-window-empty",
        tree_required: true,
        tooltip_required: false,
        steps: &[
            Step::ShowShell,
            Step::MainTree,
            Step::Quality(super::quality_scenes::QualityScene::Empty),
        ],
    },
    Scene {
        name: "perf-problems-tree",
        tree_required: true,
        tooltip_required: false,
        steps: &[Step::ShowShell, Step::MainTree],
    },
    Scene {
        name: "problems-window-project-errors",
        tree_required: true,
        tooltip_required: false,
        steps: &[
            Step::ShowShell,
            Step::MainTree,
            Step::Quality(super::quality_scenes::QualityScene::ProjectErrors),
        ],
    },
    Scene {
        name: "problems-window-untrusted",
        tree_required: true,
        tooltip_required: false,
        steps: &[
            Step::ShowShell,
            Step::MainTree,
            Step::Quality(super::quality_scenes::QualityScene::Untrusted),
        ],
    },
    Scene {
        name: "eslint-diagnostic-hover",
        tree_required: false,
        tooltip_required: false,
        steps: &[
            Step::ShowShell,
            Step::Quality(super::quality_scenes::QualityScene::EslintHover),
        ],
    },
    Scene {
        name: "problems-window-eslint",
        tree_required: true,
        tooltip_required: false,
        steps: &[
            Step::ShowShell,
            Step::MainTree,
            Step::Quality(super::quality_scenes::QualityScene::EslintProblems),
        ],
    },
    Scene {
        name: "quality-notice",
        tree_required: false,
        tooltip_required: false,
        steps: &[
            Step::ShowShell,
            Step::Quality(super::quality_scenes::QualityScene::Notice),
        ],
    },
    Scene {
        name: "quality-worker-live",
        tree_required: false,
        tooltip_required: false,
        steps: &[
            Step::ShowShell,
            Step::Quality(super::quality_scenes::QualityScene::WorkerLive),
        ],
    },
    Scene {
        name: "quality-prettier-notice",
        tree_required: false,
        tooltip_required: false,
        steps: &[
            Step::ShowShell,
            Step::Quality(super::quality_scenes::QualityScene::PrettierNotice),
        ],
    },
    Scene {
        name: "quality-prettier-live",
        tree_required: false,
        tooltip_required: false,
        steps: &[Step::ShowShell, Step::PrettierLive, Step::FocusEditor],
    },
    Scene {
        name: "save-actions-running",
        tree_required: false,
        tooltip_required: false,
        steps: &[
            Step::ShowShell,
            Step::Quality(super::quality_scenes::QualityScene::SaveActions(
                super::quality_scenes::SaveActionsScene::Running,
            )),
        ],
    },
    Scene {
        name: "save-actions-failed",
        tree_required: false,
        tooltip_required: false,
        steps: &[
            Step::ShowShell,
            Step::Quality(super::quality_scenes::QualityScene::SaveActions(
                super::quality_scenes::SaveActionsScene::Failed,
            )),
        ],
    },
    Scene {
        name: "save-actions-stopped",
        tree_required: false,
        tooltip_required: false,
        steps: &[
            Step::ShowShell,
            Step::Quality(super::quality_scenes::QualityScene::SaveActions(
                super::quality_scenes::SaveActionsScene::Stopped,
            )),
        ],
    },
    Scene {
        name: "save-actions-report",
        tree_required: false,
        tooltip_required: false,
        steps: &[
            Step::ShowShell,
            Step::Quality(super::quality_scenes::QualityScene::SaveActions(
                super::quality_scenes::SaveActionsScene::Report,
            )),
        ],
    },
    Scene {
        name: "gutter-breakpoint-kinds",
        tree_required: false,
        tooltip_required: false,
        steps: &[
            Step::ShowShell,
            Step::Breakpoints(BreakpointScene::GutterKinds),
        ],
    },
    Scene {
        name: "breakpoint-popover",
        tree_required: false,
        tooltip_required: false,
        steps: &[Step::ShowShell, Step::Breakpoints(BreakpointScene::Popover)],
    },
    Scene {
        name: "breakpoint-popover-logpoint",
        tree_required: false,
        tooltip_required: false,
        steps: &[
            Step::ShowShell,
            Step::Breakpoints(BreakpointScene::PopoverLogpoint),
        ],
    },
    Scene {
        name: "breakpoint-popover-telex",
        tree_required: false,
        tooltip_required: false,
        steps: &[
            Step::ShowShell,
            Step::Breakpoints(BreakpointScene::PopoverTelex),
        ],
    },
    Scene {
        name: "breakpoint-popover-unsupported",
        tree_required: false,
        tooltip_required: false,
        steps: &[
            Step::ShowShell,
            Step::Breakpoints(BreakpointScene::PopoverUnsupported),
        ],
    },
    Scene {
        name: "json-diagnostics",
        tree_required: false,
        tooltip_required: false,
        steps: &[Step::ShowShell, Step::Json(JsonScene::Diagnostics)],
    },
    Scene {
        name: "json-strict-comment",
        tree_required: false,
        tooltip_required: false,
        steps: &[Step::ShowShell, Step::Json(JsonScene::StrictComment)],
    },
    Scene {
        name: "jsonc-comments",
        tree_required: false,
        tooltip_required: false,
        steps: &[Step::ShowShell, Step::Json(JsonScene::JsoncComments)],
    },
    Scene {
        name: "json5-highlight",
        tree_required: false,
        tooltip_required: false,
        steps: &[Step::ShowShell, Step::Json(JsonScene::Json5Highlight)],
    },
    Scene {
        name: "json-schema-offline",
        tree_required: false,
        tooltip_required: false,
        steps: &[Step::ShowShell, Step::Json(JsonScene::Offline)],
    },
    Scene {
        name: "perf-json-validate",
        tree_required: false,
        tooltip_required: false,
        steps: &[Step::ShowShell],
    },
    Scene {
        name: "json-schema-mapped",
        tree_required: false,
        tooltip_required: false,
        steps: &[Step::ShowShell, Step::Json(JsonScene::SchemaMapped)],
    },
    Scene {
        name: "json-settings-schema",
        tree_required: false,
        tooltip_required: false,
        steps: &[Step::ShowShell, Step::Json(JsonScene::SettingsSchema)],
    },
    Scene {
        name: "json-completion-keys",
        tree_required: false,
        tooltip_required: false,
        steps: &[Step::ShowShell, Step::Json(JsonScene::CompletionKeys)],
    },
    Scene {
        name: "json-completion-values",
        tree_required: false,
        tooltip_required: false,
        steps: &[Step::ShowShell, Step::Json(JsonScene::CompletionValues)],
    },
    Scene {
        name: "json-hover",
        tree_required: false,
        tooltip_required: false,
        steps: &[Step::ShowShell, Step::Json(JsonScene::Hover)],
    },
    Scene {
        name: "debug-breakpoints-list",
        tree_required: false,
        tooltip_required: false,
        steps: &[Step::ShowShell, Step::Breakpoints(BreakpointScene::List)],
    },
    Scene {
        name: "debug-breakpoints-empty",
        tree_required: false,
        tooltip_required: false,
        steps: &[
            Step::ShowShell,
            Step::Breakpoints(BreakpointScene::ListEmpty),
        ],
    },
    Scene {
        name: "debug-breakpoints-exceptions",
        tree_required: false,
        tooltip_required: false,
        steps: &[
            Step::ShowShell,
            Step::Breakpoints(BreakpointScene::ListExceptions),
        ],
    },
    Scene {
        name: "perf-debug-breakpoints",
        tree_required: false,
        tooltip_required: false,
        steps: &[Step::ShowShell],
    },
    Scene {
        name: "debug-console-repl",
        tree_required: false,
        tooltip_required: false,
        steps: &[Step::ShowShell, Step::Debug(DebugScene::ConsoleRepl)],
    },
    Scene {
        name: "debug-console-multiline",
        tree_required: false,
        tooltip_required: false,
        steps: &[Step::ShowShell, Step::Debug(DebugScene::ConsoleMultiline)],
    },
    Scene {
        name: "debug-console-telex",
        tree_required: false,
        tooltip_required: false,
        steps: &[Step::ShowShell, Step::Debug(DebugScene::ConsoleTelex)],
    },
    Scene {
        name: "debug-console-completion",
        tree_required: false,
        tooltip_required: false,
        steps: &[Step::ShowShell, Step::Debug(DebugScene::ConsoleCompletion)],
    },
    Scene {
        name: "debug-console-running",
        tree_required: false,
        tooltip_required: false,
        steps: &[Step::ShowShell, Step::Debug(DebugScene::ConsoleRunning)],
    },
    Scene {
        name: "debug-attach-picker",
        tree_required: false,
        tooltip_required: false,
        steps: &[Step::ShowShell, Step::Debug(DebugScene::AttachPicker)],
    },
    Scene {
        name: "debug-attach-picker-telex",
        tree_required: false,
        tooltip_required: false,
        steps: &[Step::ShowShell, Step::Debug(DebugScene::AttachPickerTelex)],
    },
    Scene {
        name: "debug-attach-picker-empty",
        tree_required: false,
        tooltip_required: false,
        steps: &[Step::ShowShell, Step::Debug(DebugScene::AttachPickerEmpty)],
    },
    Scene {
        name: "debug-attached",
        tree_required: false,
        tooltip_required: false,
        steps: &[Step::ShowShell, Step::Debug(DebugScene::Attached)],
    },
    Scene {
        name: "terminal-debugger-offer",
        tree_required: true,
        tooltip_required: false,
        steps: &[
            Step::ShowShell,
            Step::MainTree,
            Step::DockTerminalDebuggerOffer,
        ],
    },
    Scene {
        name: "perf-debug-console",
        tree_required: false,
        tooltip_required: false,
        steps: &[Step::ShowShell],
    },
    Scene {
        name: "perf-debug-attach-picker",
        tree_required: false,
        tooltip_required: false,
        steps: &[Step::ShowShell],
    },
    Scene {
        name: "structure-window",
        tree_required: true,
        tooltip_required: false,
        steps: &[
            Step::ShowShell,
            Step::MainTree,
            Step::MainDocuments,
            Step::FocusEditor,
            Step::Nav(NavScene::Structure),
        ],
    },
    Scene {
        name: "structure-empty",
        tree_required: true,
        tooltip_required: false,
        steps: &[
            Step::ShowShell,
            Step::MainTree,
            Step::MainDocuments,
            Step::FocusEditor,
            Step::Nav(NavScene::StructureEmpty),
        ],
    },
    Scene {
        name: "structure-no-server",
        tree_required: true,
        tooltip_required: false,
        steps: &[
            Step::ShowShell,
            Step::MainTree,
            Step::MainDocuments,
            Step::FocusEditor,
            Step::Nav(NavScene::StructureNoServer),
        ],
    },
    Scene {
        name: "structure-filter",
        tree_required: true,
        tooltip_required: false,
        steps: &[
            Step::ShowShell,
            Step::MainTree,
            Step::MainDocuments,
            Step::FocusEditor,
            Step::Nav(NavScene::StructureFilter),
        ],
    },
    Scene {
        name: "structure-filter-telex",
        tree_required: true,
        tooltip_required: false,
        steps: &[
            Step::ShowShell,
            Step::MainTree,
            Step::MainDocuments,
            Step::FocusEditor,
            Step::Nav(NavScene::StructureFilterTelex),
        ],
    },
    Scene {
        name: "structure-sorted",
        tree_required: true,
        tooltip_required: false,
        steps: &[
            Step::ShowShell,
            Step::MainTree,
            Step::MainDocuments,
            Step::FocusEditor,
            Step::Nav(NavScene::StructureSorted),
        ],
    },
    Scene {
        name: "breadcrumbs-bottom",
        tree_required: true,
        tooltip_required: false,
        steps: &[
            Step::ShowShell,
            Step::MainTree,
            Step::MainDocuments,
            Step::FocusEditor,
            Step::Nav(NavScene::BreadcrumbsBottom),
        ],
    },
    Scene {
        name: "breadcrumbs-top",
        tree_required: true,
        tooltip_required: false,
        steps: &[
            Step::ShowShell,
            Step::MainTree,
            Step::MainDocuments,
            Step::FocusEditor,
            Step::Nav(NavScene::BreadcrumbsTop),
        ],
    },
    Scene {
        name: "breadcrumbs-siblings",
        tree_required: true,
        tooltip_required: false,
        steps: &[
            Step::ShowShell,
            Step::MainTree,
            Step::MainDocuments,
            Step::FocusEditor,
            Step::Nav(NavScene::BreadcrumbsSiblings),
        ],
    },
    Scene {
        name: "perf-structure-nav",
        tree_required: false,
        tooltip_required: false,
        steps: &[Step::ShowShell],
    },
    Scene {
        name: "call-hierarchy-callers",
        tree_required: true,
        tooltip_required: false,
        steps: &[
            Step::ShowShell,
            Step::MainTree,
            Step::MainDocuments,
            Step::FocusEditor,
            Step::Nav(NavScene::CallHierarchyCallers),
        ],
    },
    Scene {
        name: "call-hierarchy-callees",
        tree_required: true,
        tooltip_required: false,
        steps: &[
            Step::ShowShell,
            Step::MainTree,
            Step::MainDocuments,
            Step::FocusEditor,
            Step::Nav(NavScene::CallHierarchyCallees),
        ],
    },
    Scene {
        name: "call-hierarchy-recursive",
        tree_required: true,
        tooltip_required: false,
        steps: &[
            Step::ShowShell,
            Step::MainTree,
            Step::MainDocuments,
            Step::FocusEditor,
            Step::Nav(NavScene::CallHierarchyRecursive),
        ],
    },
    Scene {
        name: "call-hierarchy-empty",
        tree_required: true,
        tooltip_required: false,
        steps: &[
            Step::ShowShell,
            Step::MainTree,
            Step::MainDocuments,
            Step::FocusEditor,
            Step::Nav(NavScene::CallHierarchyEmpty),
        ],
    },
    Scene {
        name: "call-hierarchy-error",
        tree_required: true,
        tooltip_required: false,
        steps: &[
            Step::ShowShell,
            Step::MainTree,
            Step::MainDocuments,
            Step::FocusEditor,
            Step::Nav(NavScene::CallHierarchyError),
        ],
    },
    Scene {
        name: "recent-locations",
        tree_required: true,
        tooltip_required: false,
        steps: &[
            Step::ShowShell,
            Step::MainTree,
            Step::MainDocuments,
            Step::FocusEditor,
            Step::Nav(NavScene::RecentLocations),
        ],
    },
    Scene {
        name: "recent-locations-filtered",
        tree_required: true,
        tooltip_required: false,
        steps: &[
            Step::ShowShell,
            Step::MainTree,
            Step::MainDocuments,
            Step::FocusEditor,
            Step::Nav(NavScene::RecentLocationsFiltered),
        ],
    },
    Scene {
        name: "recent-locations-telex",
        tree_required: true,
        tooltip_required: false,
        steps: &[
            Step::ShowShell,
            Step::MainTree,
            Step::MainDocuments,
            Step::FocusEditor,
            Step::Nav(NavScene::RecentLocationsTelex),
        ],
    },
    Scene {
        name: "recent-locations-empty",
        tree_required: true,
        tooltip_required: false,
        steps: &[
            Step::ShowShell,
            Step::MainTree,
            Step::MainDocuments,
            Step::FocusEditor,
            Step::Nav(NavScene::RecentLocationsEmpty),
        ],
    },
    Scene {
        name: "recent-locations-changed",
        tree_required: true,
        tooltip_required: false,
        steps: &[
            Step::ShowShell,
            Step::MainTree,
            Step::MainDocuments,
            Step::FocusEditor,
            Step::Nav(NavScene::RecentLocationsChanged),
        ],
    },
    Scene {
        name: "inlay-hints",
        tree_required: true,
        tooltip_required: false,
        steps: &[
            Step::ShowShell,
            Step::MainTree,
            Step::Insight(InsightScene::Hints),
        ],
    },
    Scene {
        name: "inlay-hints-defaults",
        tree_required: true,
        tooltip_required: false,
        steps: &[
            Step::ShowShell,
            Step::MainTree,
            Step::Insight(InsightScene::HintsDefaults),
        ],
    },
    Scene {
        name: "inlay-hints-telex",
        tree_required: true,
        tooltip_required: false,
        steps: &[
            Step::ShowShell,
            Step::MainTree,
            Step::Insight(InsightScene::HintsTelex),
        ],
    },
    Scene {
        name: "type-info",
        tree_required: true,
        tooltip_required: false,
        steps: &[
            Step::ShowShell,
            Step::MainTree,
            Step::Insight(InsightScene::TypeInfo),
        ],
    },
    Scene {
        name: "type-info-selection",
        tree_required: true,
        tooltip_required: false,
        steps: &[
            Step::ShowShell,
            Step::MainTree,
            Step::Insight(InsightScene::TypeInfoSelection),
        ],
    },
    Scene {
        name: "type-info-empty",
        tree_required: true,
        tooltip_required: false,
        steps: &[
            Step::ShowShell,
            Step::MainTree,
            Step::Insight(InsightScene::TypeInfoEmpty),
        ],
    },
    Scene {
        name: "quick-definition",
        tree_required: true,
        tooltip_required: false,
        steps: &[
            Step::ShowShell,
            Step::MainTree,
            Step::Insight(InsightScene::QuickDefinition),
        ],
    },
    Scene {
        name: "quick-definition-multi",
        tree_required: true,
        tooltip_required: false,
        steps: &[
            Step::ShowShell,
            Step::MainTree,
            Step::Insight(InsightScene::QuickDefinitionMulti),
        ],
    },
    Scene {
        name: "quick-definition-empty",
        tree_required: true,
        tooltip_required: false,
        steps: &[
            Step::ShowShell,
            Step::MainTree,
            Step::Insight(InsightScene::QuickDefinitionEmpty),
        ],
    },
    Scene {
        name: "perf-inlay",
        tree_required: false,
        tooltip_required: false,
        steps: &[Step::ShowShell],
    },
    Scene {
        name: "regions-folded",
        tree_required: true,
        tooltip_required: false,
        steps: &[
            Step::ShowShell,
            Step::MainTree,
            Step::FocusEditor,
            Step::View(ViewScene::RegionsFolded),
        ],
    },
    Scene {
        name: "regions-unfolded",
        tree_required: true,
        tooltip_required: false,
        steps: &[
            Step::ShowShell,
            Step::MainTree,
            Step::FocusEditor,
            Step::View(ViewScene::RegionsUnfolded),
        ],
    },
    Scene {
        name: "indent-guides",
        tree_required: true,
        tooltip_required: false,
        steps: &[
            Step::ShowShell,
            Step::MainTree,
            Step::FocusEditor,
            Step::View(ViewScene::IndentGuides),
        ],
    },
    Scene {
        name: "split-right",
        tree_required: true,
        tooltip_required: false,
        steps: &[
            Step::ShowShell,
            Step::MainTree,
            Step::FocusEditor,
            Step::View(ViewScene::SplitRight),
        ],
    },
    Scene {
        name: "split-down",
        tree_required: true,
        tooltip_required: false,
        steps: &[
            Step::ShowShell,
            Step::MainTree,
            Step::FocusEditor,
            Step::View(ViewScene::SplitDown),
        ],
    },
    Scene {
        name: "column-block",
        tree_required: true,
        tooltip_required: false,
        steps: &[
            Step::ShowShell,
            Step::MainTree,
            Step::FocusEditor,
            Step::View(ViewScene::ColumnBlock),
        ],
    },
    Scene {
        name: "column-block-telex",
        tree_required: true,
        tooltip_required: false,
        steps: &[
            Step::ShowShell,
            Step::MainTree,
            Step::FocusEditor,
            Step::View(ViewScene::ColumnBlockTelex),
        ],
    },
    Scene {
        name: "soft-wrap",
        tree_required: true,
        tooltip_required: false,
        steps: &[
            Step::ShowShell,
            Step::MainTree,
            Step::FocusEditor,
            Step::View(ViewScene::SoftWrap),
        ],
    },
    Scene {
        name: "soft-wrap-markdown",
        tree_required: true,
        tooltip_required: false,
        steps: &[
            Step::ShowShell,
            Step::MainTree,
            Step::FocusEditor,
            Step::View(ViewScene::SoftWrapMarkdown),
        ],
    },
    Scene {
        name: "sticky-lines",
        tree_required: true,
        tooltip_required: false,
        steps: &[
            Step::ShowShell,
            Step::MainTree,
            Step::FocusEditor,
            Step::View(ViewScene::StickyLines),
        ],
    },
    Scene {
        name: "perf-editor-view",
        tree_required: false,
        tooltip_required: false,
        steps: &[Step::ShowShell],
    },
    Scene {
        name: "history-file",
        tree_required: true,
        tooltip_required: false,
        steps: &[
            Step::ShowShell,
            Step::MainTree,
            Step::HistoryRun(super::history_run_scenes::HistoryRunScene::File),
        ],
    },
    Scene {
        name: "history-empty",
        tree_required: true,
        tooltip_required: false,
        steps: &[
            Step::ShowShell,
            Step::MainTree,
            Step::HistoryRun(super::history_run_scenes::HistoryRunScene::Empty),
        ],
    },
    Scene {
        name: "history-folder",
        tree_required: true,
        tooltip_required: false,
        steps: &[
            Step::ShowShell,
            Step::MainTree,
            Step::HistoryRun(super::history_run_scenes::HistoryRunScene::Folder),
        ],
    },
    Scene {
        name: "history-selection",
        tree_required: true,
        tooltip_required: false,
        steps: &[
            Step::ShowShell,
            Step::MainTree,
            Step::HistoryRun(super::history_run_scenes::HistoryRunScene::Selection),
        ],
    },
    Scene {
        name: "history-put-label",
        tree_required: true,
        tooltip_required: false,
        steps: &[
            Step::ShowShell,
            Step::MainTree,
            Step::HistoryRun(super::history_run_scenes::HistoryRunScene::PutLabel),
        ],
    },
    Scene {
        name: "recent-changes",
        tree_required: true,
        tooltip_required: false,
        steps: &[
            Step::ShowShell,
            Step::MainTree,
            Step::HistoryRun(super::history_run_scenes::HistoryRunScene::RecentChanges),
        ],
    },
    Scene {
        name: "recent-changes-filtered",
        tree_required: true,
        tooltip_required: false,
        steps: &[
            Step::ShowShell,
            Step::MainTree,
            Step::HistoryRun(super::history_run_scenes::HistoryRunScene::RecentChangesFiltered),
        ],
    },
    Scene {
        name: "history-filter",
        tree_required: true,
        tooltip_required: false,
        steps: &[
            Step::ShowShell,
            Step::MainTree,
            Step::HistoryRun(super::history_run_scenes::HistoryRunScene::Filter),
        ],
    },
    Scene {
        name: "run-ts-node",
        tree_required: true,
        tooltip_required: false,
        steps: &[
            Step::ShowShell,
            Step::MainTree,
            Step::HistoryRun(super::history_run_scenes::HistoryRunScene::RunTsNode),
        ],
    },
    Scene {
        name: "run-ts-tsx",
        tree_required: true,
        tooltip_required: false,
        steps: &[
            Step::ShowShell,
            Step::MainTree,
            Step::HistoryRun(super::history_run_scenes::HistoryRunScene::RunTsTsx),
        ],
    },
    Scene {
        name: "compile-ts-problems",
        tree_required: true,
        tooltip_required: false,
        steps: &[
            Step::ShowShell,
            Step::MainTree,
            Step::HistoryRun(super::history_run_scenes::HistoryRunScene::CompileTsProblems),
        ],
    },
    Scene {
        name: "tsconfig-chooser",
        tree_required: true,
        tooltip_required: false,
        steps: &[
            Step::ShowShell,
            Step::MainTree,
            Step::HistoryRun(super::history_run_scenes::HistoryRunScene::TsconfigChooser),
        ],
    },
    Scene {
        name: "tsconfig-chooser-telex",
        tree_required: true,
        tooltip_required: false,
        steps: &[
            Step::ShowShell,
            Step::MainTree,
            Step::HistoryRun(super::history_run_scenes::HistoryRunScene::TsconfigChooserTelex),
        ],
    },
    Scene {
        name: "install-notice",
        tree_required: true,
        tooltip_required: false,
        steps: &[
            Step::ShowShell,
            Step::MainTree,
            Step::HistoryRun(super::history_run_scenes::HistoryRunScene::InstallNotice),
        ],
    },
    Scene {
        name: "install-notice-right-dock",
        tree_required: true,
        tooltip_required: false,
        steps: &[
            Step::ShowShell,
            Step::MainTree,
            Step::HistoryRun(super::history_run_scenes::HistoryRunScene::InstallNoticeRightDock),
        ],
    },
    Scene {
        name: "perf-history",
        tree_required: false,
        tooltip_required: false,
        steps: &[Step::ShowShell],
    },
    Scene {
        name: "dialog-about",
        tree_required: true,
        tooltip_required: false,
        steps: &[
            Step::ShowShell,
            Step::MainTree,
            Step::MainDocuments,
            Step::FocusEditor,
            Step::About,
        ],
    },
    Scene {
        name: "word-expansion-carets",
        tree_required: true,
        tooltip_required: false,
        steps: &[
            Step::ShowShell,
            Step::MainTree,
            Step::FocusEditor,
            Step::Assist(AssistScene::WordExpansion),
        ],
    },
    Scene {
        name: "paste-history",
        tree_required: true,
        tooltip_required: false,
        steps: &[
            Step::ShowShell,
            Step::MainTree,
            Step::FocusEditor,
            Step::Assist(AssistScene::History),
        ],
    },
    Scene {
        name: "paste-history-multi",
        tree_required: true,
        tooltip_required: false,
        steps: &[
            Step::ShowShell,
            Step::MainTree,
            Step::FocusEditor,
            Step::Assist(AssistScene::HistoryMulti),
        ],
    },
    Scene {
        name: "paste-history-telex",
        tree_required: true,
        tooltip_required: false,
        steps: &[
            Step::ShowShell,
            Step::MainTree,
            Step::FocusEditor,
            Step::Assist(AssistScene::HistoryTelex),
        ],
    },
    Scene {
        name: "paste-history-empty",
        tree_required: true,
        tooltip_required: false,
        steps: &[
            Step::ShowShell,
            Step::MainTree,
            Step::FocusEditor,
            Step::Assist(AssistScene::HistoryEmpty),
        ],
    },
    Scene {
        name: "paste-history-no-match",
        tree_required: true,
        tooltip_required: false,
        steps: &[
            Step::ShowShell,
            Step::MainTree,
            Step::FocusEditor,
            Step::Assist(AssistScene::HistoryNoMatch),
        ],
    },
    Scene {
        name: "refactor-this-move",
        tree_required: false,
        tooltip_required: false,
        steps: &[
            Step::ShowShell,
            Step::Refactor(super::refactor_scenes::RefactorScene::RefactorThisMove),
        ],
    },
    Scene {
        name: "move-symbol-chooser",
        tree_required: true,
        tooltip_required: false,
        steps: &[
            Step::ShowShell,
            Step::MainTree,
            Step::FocusEditor,
            Step::Assist(AssistScene::Chooser),
        ],
    },
    Scene {
        name: "move-symbol-chooser-telex",
        tree_required: true,
        tooltip_required: false,
        steps: &[
            Step::ShowShell,
            Step::MainTree,
            Step::FocusEditor,
            Step::Assist(AssistScene::ChooserTelex),
        ],
    },
    Scene {
        name: "move-symbol-conflict",
        tree_required: true,
        tooltip_required: false,
        steps: &[
            Step::ShowShell,
            Step::MainTree,
            Step::FocusEditor,
            Step::Assist(AssistScene::ChooserConflict),
        ],
    },
    Scene {
        name: "move-symbol-new-file",
        tree_required: true,
        tooltip_required: false,
        steps: &[
            Step::ShowShell,
            Step::MainTree,
            Step::FocusEditor,
            Step::Assist(AssistScene::ChooserNewFile),
        ],
    },
    Scene {
        name: "refactor-preview-move",
        tree_required: true,
        tooltip_required: false,
        steps: &[
            Step::ShowShell,
            Step::MainTree,
            Step::Refactor(super::refactor_scenes::RefactorScene::PreviewMove),
        ],
    },
    Scene {
        name: "perf-edit-assist",
        tree_required: false,
        tooltip_required: false,
        steps: &[Step::ShowShell],
    },
    Scene {
        name: "perf-large-untracked",
        tree_required: false,
        tooltip_required: false,
        steps: &[Step::ShowShell],
    },
    Scene {
        name: "status-large-untracked",
        tree_required: true,
        tooltip_required: false,
        steps: &[Step::ShowShell, Step::MainTree, Step::UntrackedStatusNote],
    },
    Scene {
        name: "highlight-level-menu",
        tree_required: true,
        tooltip_required: false,
        steps: &[
            Step::ShowShell,
            Step::MainTree,
            Step::Analysis(AnalysisScene::LevelMenu),
        ],
    },
    Scene {
        name: "highlight-syntax-only",
        tree_required: true,
        tooltip_required: false,
        steps: &[
            Step::ShowShell,
            Step::MainTree,
            Step::Analysis(AnalysisScene::SyntaxOnly),
        ],
    },
    Scene {
        name: "highlight-none",
        tree_required: true,
        tooltip_required: false,
        steps: &[
            Step::ShowShell,
            Step::MainTree,
            Step::Analysis(AnalysisScene::LevelNone),
        ],
    },
    Scene {
        name: "power-save-on",
        tree_required: true,
        tooltip_required: false,
        steps: &[
            Step::ShowShell,
            Step::MainTree,
            Step::Analysis(AnalysisScene::PowerSave),
        ],
    },
    Scene {
        name: "project-errors-refresh",
        tree_required: true,
        tooltip_required: false,
        steps: &[
            Step::ShowShell,
            Step::MainTree,
            Step::Analysis(AnalysisScene::ProjectErrorsRefresh),
        ],
    },
    Scene {
        name: "server-memory-status",
        tree_required: true,
        tooltip_required: false,
        steps: &[
            Step::ShowShell,
            Step::MainTree,
            Step::Analysis(AnalysisScene::MemoryStatus),
        ],
    },
    Scene {
        name: "server-memory-warning",
        tree_required: true,
        tooltip_required: false,
        steps: &[
            Step::ShowShell,
            Step::MainTree,
            Step::Analysis(AnalysisScene::MemoryWarning),
        ],
    },
    Scene {
        name: "server-memory-menu",
        tree_required: true,
        tooltip_required: false,
        steps: &[
            Step::ShowShell,
            Step::MainTree,
            Step::Analysis(AnalysisScene::ServerMenu),
        ],
    },
    Scene {
        name: "server-out-of-memory",
        tree_required: true,
        tooltip_required: false,
        steps: &[
            Step::ShowShell,
            Step::MainTree,
            Step::Analysis(AnalysisScene::OutOfMemory),
        ],
    },
    Scene {
        name: "server-out-of-memory-menu",
        tree_required: true,
        tooltip_required: false,
        steps: &[
            Step::ShowShell,
            Step::MainTree,
            Step::Analysis(AnalysisScene::OutOfMemoryMenu),
        ],
    },
    Scene {
        name: "server-out-of-memory-largest",
        tree_required: true,
        tooltip_required: false,
        steps: &[
            Step::ShowShell,
            Step::MainTree,
            Step::Analysis(AnalysisScene::OutOfMemoryLargest),
        ],
    },
    Scene {
        name: "settings-typescript-server",
        tree_required: true,
        tooltip_required: false,
        steps: &[
            Step::ShowShell,
            Step::MainTree,
            Step::Analysis(AnalysisScene::ServerSettings),
        ],
    },
    Scene {
        name: "settings-typescript-server-auto",
        tree_required: true,
        tooltip_required: false,
        steps: &[
            Step::ShowShell,
            Step::MainTree,
            Step::Analysis(AnalysisScene::ServerSettingsAuto),
        ],
    },
    Scene {
        name: "settings-memory-telex",
        tree_required: true,
        tooltip_required: false,
        steps: &[
            Step::ShowShell,
            Step::MainTree,
            Step::Analysis(AnalysisScene::ServerSettingsTelex),
        ],
    },
    Scene {
        name: "settings-code-style",
        tree_required: true,
        tooltip_required: false,
        steps: &[
            Step::ShowShell,
            Step::MainTree,
            Step::Analysis(AnalysisScene::CodeStyle),
        ],
    },
    Scene {
        name: "settings-code-style-unread",
        tree_required: true,
        tooltip_required: false,
        steps: &[
            Step::ShowShell,
            Step::MainTree,
            Step::Analysis(AnalysisScene::CodeStyleUnread),
        ],
    },
    Scene {
        name: "perf-power-save",
        tree_required: false,
        tooltip_required: false,
        steps: &[Step::ShowShell],
    },
    Scene {
        name: "git-log",
        tree_required: false,
        tooltip_required: false,
        steps: &[Step::ShowShell, Step::Git(GitScene::Log)],
    },
    Scene {
        name: "git-revision-diff",
        tree_required: false,
        tooltip_required: false,
        steps: &[Step::ShowShell, Step::Git(GitScene::RevisionDiff)],
    },
    Scene {
        name: "git-log-filtered",
        tree_required: false,
        tooltip_required: false,
        steps: &[Step::ShowShell, Step::Git(GitScene::LogFiltered)],
    },
    Scene {
        name: "git-log-filter-telex",
        tree_required: false,
        tooltip_required: false,
        steps: &[Step::ShowShell, Step::Git(GitScene::LogFilterTelex)],
    },
    Scene {
        name: "git-log-empty",
        tree_required: false,
        tooltip_required: false,
        steps: &[Step::ShowShell, Step::Git(GitScene::LogEmpty)],
    },
    Scene {
        name: "perf-git-log",
        tree_required: false,
        tooltip_required: false,
        steps: &[Step::ShowShell],
    },
    Scene {
        name: "git-history-file",
        tree_required: false,
        tooltip_required: false,
        steps: &[Step::ShowShell, Step::Git(GitScene::HistoryFile)],
    },
    Scene {
        name: "git-history-selection",
        tree_required: false,
        tooltip_required: false,
        steps: &[Step::ShowShell, Step::Git(GitScene::HistorySelection)],
    },
    Scene {
        name: "git-editor-menu-git",
        tree_required: false,
        tooltip_required: false,
        steps: &[Step::ShowShell, Step::Git(GitScene::EditorMenuGit)],
    },
    Scene {
        name: "git-tree-menu-git",
        tree_required: true,
        tooltip_required: false,
        steps: &[
            Step::ShowShell,
            Step::MainTree,
            Step::Git(GitScene::TreeMenuGit),
        ],
    },
    Scene {
        name: "git-stash-list",
        tree_required: false,
        tooltip_required: false,
        steps: &[Step::ShowShell, Step::Git(GitScene::StashList)],
    },
    Scene {
        name: "git-stash-dialog",
        tree_required: false,
        tooltip_required: false,
        steps: &[Step::ShowShell, Step::Git(GitScene::StashDialog)],
    },
    Scene {
        name: "git-stash-drop-confirm",
        tree_required: false,
        tooltip_required: false,
        steps: &[Step::ShowShell, Step::Git(GitScene::StashDropConfirm)],
    },
    Scene {
        name: "git-annotate",
        tree_required: false,
        tooltip_required: false,
        steps: &[Step::ShowShell, Step::Git(GitScene::Annotate)],
    },
    Scene {
        name: "git-annotate-hover",
        tree_required: false,
        tooltip_required: false,
        steps: &[Step::ShowShell, Step::Git(GitScene::AnnotateHover)],
    },
    Scene {
        name: "git-inline-author",
        tree_required: false,
        tooltip_required: false,
        steps: &[Step::ShowShell, Step::Git(GitScene::InlineAuthor)],
    },
    Scene {
        name: "settings-version-control",
        tree_required: false,
        tooltip_required: false,
        steps: &[Step::ShowShell, Step::Git(GitScene::VersionControlSettings)],
    },
    Scene {
        name: "git-vcs-operations",
        tree_required: false,
        tooltip_required: false,
        steps: &[Step::ShowShell, Step::Git(GitScene::VcsOperations)],
    },
    Scene {
        name: "git-vcs-operations-filtered",
        tree_required: false,
        tooltip_required: false,
        steps: &[Step::ShowShell, Step::Git(GitScene::VcsOperationsFiltered)],
    },
    Scene {
        name: "surround-popup-ts",
        tree_required: true,
        tooltip_required: false,
        steps: &[
            Step::ShowShell,
            Step::MainTree,
            Step::RefactorGen(super::refactor_gen_scenes::RefactorGenScene::SurroundPopupTs),
        ],
    },
    Scene {
        name: "surround-popup-tsx",
        tree_required: true,
        tooltip_required: false,
        steps: &[
            Step::ShowShell,
            Step::MainTree,
            Step::RefactorGen(super::refactor_gen_scenes::RefactorGenScene::SurroundPopupTsx),
        ],
    },
    Scene {
        name: "surround-jsx-linked",
        tree_required: true,
        tooltip_required: false,
        steps: &[
            Step::ShowShell,
            Step::MainTree,
            Step::RefactorGen(super::refactor_gen_scenes::RefactorGenScene::SurroundJsxLinked),
        ],
    },
    Scene {
        name: "postfix-popup",
        tree_required: true,
        tooltip_required: false,
        steps: &[
            Step::ShowShell,
            Step::MainTree,
            Step::RefactorGen(super::refactor_gen_scenes::RefactorGenScene::PostfixPopup),
        ],
    },
    Scene {
        name: "postfix-chooser",
        tree_required: true,
        tooltip_required: false,
        steps: &[
            Step::ShowShell,
            Step::MainTree,
            Step::RefactorGen(super::refactor_gen_scenes::RefactorGenScene::PostfixChooser),
        ],
    },
    Scene {
        name: "settings-postfix",
        tree_required: true,
        tooltip_required: false,
        steps: &[
            Step::ShowShell,
            Step::MainTree,
            Step::RefactorGen(super::refactor_gen_scenes::RefactorGenScene::SettingsPostfix),
        ],
    },
    Scene {
        name: "perf-postfix",
        tree_required: false,
        tooltip_required: false,
        steps: &[Step::ShowShell],
    },
    Scene {
        name: "generate-popup",
        tree_required: true,
        tooltip_required: false,
        steps: &[
            Step::ShowShell,
            Step::MainTree,
            Step::RefactorGen(super::refactor_gen_scenes::RefactorGenScene::GeneratePopup),
        ],
    },
    Scene {
        name: "generate-checklist",
        tree_required: true,
        tooltip_required: false,
        steps: &[
            Step::ShowShell,
            Step::MainTree,
            Step::RefactorGen(super::refactor_gen_scenes::RefactorGenScene::GenerateChecklist),
        ],
    },
    Scene {
        name: "generate-empty",
        tree_required: true,
        tooltip_required: false,
        steps: &[
            Step::ShowShell,
            Step::MainTree,
            Step::RefactorGen(super::refactor_gen_scenes::RefactorGenScene::GenerateEmpty),
        ],
    },
    Scene {
        name: "introduce-field-options",
        tree_required: true,
        tooltip_required: false,
        steps: &[
            Step::ShowShell,
            Step::MainTree,
            Step::RefactorGen(super::refactor_gen_scenes::RefactorGenScene::IntroduceFieldOptions),
        ],
    },
    Scene {
        name: "introduce-field-rename",
        tree_required: true,
        tooltip_required: false,
        steps: &[
            Step::ShowShell,
            Step::MainTree,
            Step::RefactorGen(super::refactor_gen_scenes::RefactorGenScene::IntroduceFieldRename),
        ],
    },
    Scene {
        name: "change-signature-dialog",
        tree_required: true,
        tooltip_required: false,
        steps: &[
            Step::ShowShell,
            Step::MainTree,
            Step::RefactorGen(super::refactor_gen_scenes::RefactorGenScene::ChangeSignatureDialog),
        ],
    },
    Scene {
        name: "change-signature-telex",
        tree_required: true,
        tooltip_required: false,
        steps: &[
            Step::ShowShell,
            Step::MainTree,
            Step::RefactorGen(super::refactor_gen_scenes::RefactorGenScene::ChangeSignatureTelex),
        ],
    },
    Scene {
        name: "change-signature-preview",
        tree_required: true,
        tooltip_required: false,
        steps: &[
            Step::ShowShell,
            Step::MainTree,
            Step::RefactorGen(super::refactor_gen_scenes::RefactorGenScene::ChangeSignaturePreview),
        ],
    },
    Scene {
        name: "safe-delete-symbol-dialog",
        tree_required: true,
        tooltip_required: false,
        steps: &[
            Step::ShowShell,
            Step::MainTree,
            Step::RefactorGen(super::refactor_gen_scenes::RefactorGenScene::SafeDeleteSymbol),
        ],
    },
    Scene {
        name: "safe-delete-file-dialog",
        tree_required: true,
        tooltip_required: false,
        steps: &[
            Step::ShowShell,
            Step::MainTree,
            Step::RefactorGen(super::refactor_gen_scenes::RefactorGenScene::SafeDeleteFile),
        ],
    },
    Scene {
        name: "perf-safe-delete",
        tree_required: false,
        tooltip_required: false,
        steps: &[Step::ShowShell],
    },
    Scene {
        name: "extract-component-dialog",
        tree_required: true,
        tooltip_required: false,
        steps: &[
            Step::ShowShell,
            Step::MainTree,
            Step::RefactorGen(super::refactor_gen_scenes::RefactorGenScene::ExtractComponentDialog),
        ],
    },
    Scene {
        name: "extract-component-telex",
        tree_required: true,
        tooltip_required: false,
        steps: &[
            Step::ShowShell,
            Step::MainTree,
            Step::RefactorGen(super::refactor_gen_scenes::RefactorGenScene::ExtractComponentTelex),
        ],
    },
    Scene {
        name: "react-convert-preview",
        tree_required: true,
        tooltip_required: false,
        steps: &[
            Step::ShowShell,
            Step::MainTree,
            Step::RefactorGen(super::refactor_gen_scenes::RefactorGenScene::ReactConvertPreview),
        ],
    },
    Scene {
        name: "react-convert-refused",
        tree_required: true,
        tooltip_required: false,
        steps: &[
            Step::ShowShell,
            Step::MainTree,
            Step::RefactorGen(super::refactor_gen_scenes::RefactorGenScene::ReactConvertRefused),
        ],
    },
    Scene {
        name: "web-css-highlight",
        tree_required: true,
        tooltip_required: false,
        steps: &[
            Step::ShowShell,
            Step::MainTree,
            Step::Web(super::web_scenes::WebScene::CssHighlight),
        ],
    },
    Scene {
        name: "web-scss-highlight",
        tree_required: true,
        tooltip_required: false,
        steps: &[
            Step::ShowShell,
            Step::MainTree,
            Step::Web(super::web_scenes::WebScene::ScssHighlight),
        ],
    },
    Scene {
        name: "web-less-highlight",
        tree_required: true,
        tooltip_required: false,
        steps: &[
            Step::ShowShell,
            Step::MainTree,
            Step::Web(super::web_scenes::WebScene::LessHighlight),
        ],
    },
    Scene {
        name: "web-html-highlight",
        tree_required: true,
        tooltip_required: false,
        steps: &[
            Step::ShowShell,
            Step::MainTree,
            Step::Web(super::web_scenes::WebScene::HtmlHighlight),
        ],
    },
    Scene {
        name: "perf-web",
        tree_required: false,
        tooltip_required: false,
        steps: &[Step::ShowShell],
    },
    Scene {
        name: "web-css-diagnostics",
        tree_required: true,
        tooltip_required: false,
        steps: &[
            Step::ShowShell,
            Step::MainTree,
            Step::Web(super::web_scenes::WebScene::CssDiagnostics),
        ],
    },
    Scene {
        name: "web-status-css-ready",
        tree_required: true,
        tooltip_required: false,
        steps: &[
            Step::ShowShell,
            Step::MainTree,
            Step::Web(super::web_scenes::WebScene::CssStatusReady),
        ],
    },
    Scene {
        name: "web-status-not-installed",
        tree_required: true,
        tooltip_required: false,
        steps: &[
            Step::ShowShell,
            Step::MainTree,
            Step::Web(super::web_scenes::WebScene::StatusNotInstalled),
        ],
    },
    Scene {
        name: "web-settings-languages",
        tree_required: true,
        tooltip_required: false,
        steps: &[
            Step::ShowShell,
            Step::MainTree,
            Step::Web(super::web_scenes::WebScene::SettingsLanguages),
        ],
    },
    Scene {
        name: "web-css-structure",
        tree_required: true,
        tooltip_required: false,
        steps: &[
            Step::ShowShell,
            Step::MainTree,
            Step::Web(super::web_scenes::WebScene::CssStructure),
        ],
    },
    Scene {
        name: "web-html-structure",
        tree_required: true,
        tooltip_required: false,
        steps: &[
            Step::ShowShell,
            Step::MainTree,
            Step::Web(super::web_scenes::WebScene::HtmlStructure),
        ],
    },
    Scene {
        name: "web-css-definition-chooser",
        tree_required: true,
        tooltip_required: false,
        steps: &[
            Step::ShowShell,
            Step::MainTree,
            Step::Web(super::web_scenes::WebScene::CssDefinitionChooser),
        ],
    },
    Scene {
        name: "web-css-completion",
        tree_required: true,
        tooltip_required: false,
        steps: &[
            Step::ShowShell,
            Step::MainTree,
            Step::Web(super::web_scenes::WebScene::CssCompletion),
        ],
    },
    Scene {
        name: "web-html-completion",
        tree_required: true,
        tooltip_required: false,
        steps: &[
            Step::ShowShell,
            Step::MainTree,
            Step::Web(super::web_scenes::WebScene::HtmlCompletion),
        ],
    },
    Scene {
        name: "web-css-hover",
        tree_required: true,
        tooltip_required: false,
        steps: &[
            Step::ShowShell,
            Step::MainTree,
            Step::Web(super::web_scenes::WebScene::CssHover),
        ],
    },
    Scene {
        name: "web-css-completion-live",
        tree_required: true,
        tooltip_required: false,
        steps: &[
            Step::ShowShell,
            Step::MainTree,
            Step::Web(super::web_scenes::WebScene::CssCompletionLive),
        ],
    },
    Scene {
        name: "web-color-swatches-css",
        tree_required: true,
        tooltip_required: false,
        steps: &[
            Step::ShowShell,
            Step::MainTree,
            Step::Web(super::web_scenes::WebScene::ColorSwatchesCss),
        ],
    },
    Scene {
        name: "web-color-swatches-ts",
        tree_required: true,
        tooltip_required: false,
        steps: &[
            Step::ShowShell,
            Step::MainTree,
            Step::Web(super::web_scenes::WebScene::ColorSwatchesTs),
        ],
    },
    Scene {
        name: "web-color-picker",
        tree_required: true,
        tooltip_required: false,
        steps: &[
            Step::ShowShell,
            Step::MainTree,
            Step::Web(super::web_scenes::WebScene::ColorPicker),
        ],
    },
    Scene {
        name: "web-color-picker-alpha",
        tree_required: true,
        tooltip_required: false,
        steps: &[
            Step::ShowShell,
            Step::MainTree,
            Step::Web(super::web_scenes::WebScene::ColorPickerAlpha),
        ],
    },
    Scene {
        name: "web-color-picker-telex",
        tree_required: true,
        tooltip_required: false,
        steps: &[
            Step::ShowShell,
            Step::MainTree,
            Step::Web(super::web_scenes::WebScene::ColorPickerTelex),
        ],
    },
    Scene {
        name: "web-tailwind-completion",
        tree_required: true,
        tooltip_required: false,
        steps: &[
            Step::ShowShell,
            Step::MainTree,
            Step::Web(super::web_scenes::WebScene::TailwindCompletion),
        ],
    },
    Scene {
        name: "web-tailwind-hover",
        tree_required: true,
        tooltip_required: false,
        steps: &[
            Step::ShowShell,
            Step::MainTree,
            Step::Web(super::web_scenes::WebScene::TailwindHover),
        ],
    },
    Scene {
        name: "web-tailwind-apply-diagnostic",
        tree_required: true,
        tooltip_required: false,
        steps: &[
            Step::ShowShell,
            Step::MainTree,
            Step::Web(super::web_scenes::WebScene::TailwindApplyDiagnostic),
        ],
    },
    Scene {
        name: "web-tailwind-unknown-class",
        tree_required: true,
        tooltip_required: false,
        steps: &[
            Step::ShowShell,
            Step::MainTree,
            Step::Web(super::web_scenes::WebScene::TailwindUnknownClass),
        ],
    },
    Scene {
        name: "web-stylelint-problems",
        tree_required: true,
        tooltip_required: false,
        steps: &[
            Step::ShowShell,
            Step::MainTree,
            Step::Web(super::web_scenes::WebScene::StylelintProblems),
        ],
    },
    Scene {
        name: "web-stylelint-actions",
        tree_required: true,
        tooltip_required: false,
        steps: &[
            Step::ShowShell,
            Step::MainTree,
            Step::Web(super::web_scenes::WebScene::StylelintActions),
        ],
    },
    Scene {
        name: "web-stylelint-live",
        tree_required: true,
        tooltip_required: false,
        steps: &[
            Step::ShowShell,
            Step::MainTree,
            Step::Web(super::web_scenes::WebScene::StylelintLive),
        ],
    },
    Scene {
        name: "web-html-auto-close",
        tree_required: true,
        tooltip_required: false,
        steps: &[
            Step::ShowShell,
            Step::MainTree,
            Step::Web(super::web_scenes::WebScene::HtmlAutoClose),
        ],
    },
    Scene {
        name: "web-html-tag-rename",
        tree_required: true,
        tooltip_required: false,
        steps: &[
            Step::ShowShell,
            Step::MainTree,
            Step::Web(super::web_scenes::WebScene::HtmlTagRename),
        ],
    },
    Scene {
        name: "web-emmet-html-before",
        tree_required: true,
        tooltip_required: false,
        steps: &[
            Step::ShowShell,
            Step::MainTree,
            Step::Web(super::web_scenes::WebScene::EmmetHtmlBefore),
        ],
    },
    Scene {
        name: "web-emmet-html",
        tree_required: true,
        tooltip_required: false,
        steps: &[
            Step::ShowShell,
            Step::MainTree,
            Step::Web(super::web_scenes::WebScene::EmmetHtml),
        ],
    },
    Scene {
        name: "web-emmet-jsx-before",
        tree_required: true,
        tooltip_required: false,
        steps: &[
            Step::ShowShell,
            Step::MainTree,
            Step::Web(super::web_scenes::WebScene::EmmetJsxBefore),
        ],
    },
    Scene {
        name: "web-emmet-jsx",
        tree_required: true,
        tooltip_required: false,
        steps: &[
            Step::ShowShell,
            Step::MainTree,
            Step::Web(super::web_scenes::WebScene::EmmetJsx),
        ],
    },
    Scene {
        name: "web-emmet-css",
        tree_required: true,
        tooltip_required: false,
        steps: &[
            Step::ShowShell,
            Step::MainTree,
            Step::Web(super::web_scenes::WebScene::EmmetCss),
        ],
    },
    Scene {
        name: "web-emmet-error",
        tree_required: true,
        tooltip_required: false,
        steps: &[
            Step::ShowShell,
            Step::MainTree,
            Step::Web(super::web_scenes::WebScene::EmmetError),
        ],
    },
    Scene {
        name: "perf-inline-values",
        tree_required: false,
        tooltip_required: false,
        steps: &[Step::ShowShell],
    },
    Scene {
        name: "perf-coverage",
        tree_required: false,
        tooltip_required: false,
        steps: &[Step::ShowShell],
    },
    Scene {
        name: "debug-inline-values",
        tree_required: false,
        tooltip_required: false,
        steps: &[
            Step::ShowShell,
            Step::TestDebug(super::test_debug_scenes::TestDebugScene::InlineValues),
        ],
    },
    Scene {
        name: "settings-debugger",
        tree_required: false,
        tooltip_required: false,
        steps: &[
            Step::ShowShell,
            Step::TestDebug(super::test_debug_scenes::TestDebugScene::SettingsDebugger),
        ],
    },
    Scene {
        name: "settings-debugger-small",
        tree_required: false,
        tooltip_required: false,
        steps: &[
            Step::ShowShell,
            Step::TestDebug(super::test_debug_scenes::TestDebugScene::SettingsDebugger),
        ],
    },
    Scene {
        name: "run-config-javascript-debug",
        tree_required: false,
        tooltip_required: false,
        steps: &[
            Step::ShowShell,
            Step::TestDebug(super::test_debug_scenes::TestDebugScene::BrowserConfiguration),
        ],
    },
    Scene {
        name: "debug-browser-paused",
        tree_required: false,
        tooltip_required: false,
        steps: &[
            Step::ShowShell,
            Step::TestDebug(super::test_debug_scenes::TestDebugScene::BrowserPaused),
        ],
    },
    Scene {
        name: "debug-browser-not-found",
        tree_required: false,
        tooltip_required: false,
        steps: &[
            Step::ShowShell,
            Step::TestDebug(super::test_debug_scenes::TestDebugScene::BrowserNotFound),
        ],
    },
    Scene {
        name: "tests-mocha-stack",
        tree_required: false,
        tooltip_required: false,
        steps: &[
            Step::ShowShell,
            Step::TestDebug(super::test_debug_scenes::TestDebugScene::MochaStack),
        ],
    },
    Scene {
        name: "tests-playwright-projects",
        tree_required: false,
        tooltip_required: false,
        steps: &[
            Step::ShowShell,
            Step::TestDebug(super::test_debug_scenes::TestDebugScene::PlaywrightProjects),
        ],
    },
    Scene {
        name: "editor-coverage-gutter",
        tree_required: false,
        tooltip_required: false,
        steps: &[
            Step::ShowShell,
            Step::TestDebug(super::test_debug_scenes::TestDebugScene::CoverageGutter),
        ],
    },
    Scene {
        name: "coverage-window",
        tree_required: false,
        tooltip_required: false,
        steps: &[
            Step::ShowShell,
            Step::TestDebug(super::test_debug_scenes::TestDebugScene::CoverageWindow),
        ],
    },
    Scene {
        name: "coverage-window-empty",
        tree_required: false,
        tooltip_required: false,
        steps: &[
            Step::ShowShell,
            Step::TestDebug(super::test_debug_scenes::TestDebugScene::CoverageEmpty),
        ],
    },
    Scene {
        name: "run-config-javascript-debug-telex",
        tree_required: false,
        tooltip_required: false,
        steps: &[
            Step::ShowShell,
            Step::TestDebug(super::test_debug_scenes::TestDebugScene::BrowserConfigurationTelex),
        ],
    },
    Scene {
        name: "bookmarks-gutter",
        tree_required: true,
        tooltip_required: false,
        steps: &[
            Step::ShowShell,
            Step::MainTree,
            Step::NavWorkbench(NavWorkbenchScene::BookmarksGutter),
        ],
    },
    Scene {
        name: "bookmarks-mnemonic-picker",
        tree_required: true,
        tooltip_required: false,
        steps: &[
            Step::ShowShell,
            Step::MainTree,
            Step::NavWorkbench(NavWorkbenchScene::BookmarksMnemonicPicker),
        ],
    },
    Scene {
        name: "bookmarks-popup",
        tree_required: true,
        tooltip_required: false,
        steps: &[
            Step::ShowShell,
            Step::MainTree,
            Step::NavWorkbench(NavWorkbenchScene::BookmarksPopup),
        ],
    },
    Scene {
        name: "bookmarks-window",
        tree_required: false,
        tooltip_required: false,
        steps: &[
            Step::ShowShell,
            Step::NavWorkbench(NavWorkbenchScene::BookmarksWindow),
        ],
    },
    Scene {
        name: "bookmarks-window-empty",
        tree_required: false,
        tooltip_required: false,
        steps: &[
            Step::ShowShell,
            Step::NavWorkbench(NavWorkbenchScene::BookmarksWindowEmpty),
        ],
    },
    Scene {
        name: "bookmarks-description-telex",
        tree_required: false,
        tooltip_required: false,
        steps: &[
            Step::ShowShell,
            Step::NavWorkbench(NavWorkbenchScene::BookmarksDescriptionTelex),
        ],
    },
    Scene {
        name: "todo-window",
        tree_required: true,
        tooltip_required: false,
        steps: &[
            Step::ShowShell,
            Step::MainTree,
            Step::NavWorkbench(NavWorkbenchScene::TodoWindow),
        ],
    },
    Scene {
        name: "todo-window-current-file",
        tree_required: true,
        tooltip_required: false,
        steps: &[
            Step::ShowShell,
            Step::MainTree,
            Step::NavWorkbench(NavWorkbenchScene::TodoCurrentFile),
        ],
    },
    Scene {
        name: "todo-window-empty",
        tree_required: true,
        tooltip_required: false,
        steps: &[
            Step::ShowShell,
            Step::MainTree,
            Step::NavWorkbench(NavWorkbenchScene::TodoEmpty),
        ],
    },
    Scene {
        name: "todo-window-power-save",
        tree_required: true,
        tooltip_required: false,
        steps: &[
            Step::ShowShell,
            Step::MainTree,
            Step::NavWorkbench(NavWorkbenchScene::TodoPowerSave),
        ],
    },
    Scene {
        name: "perf-todo-tree",
        tree_required: true,
        tooltip_required: false,
        steps: &[Step::ShowShell, Step::MainTree],
    },
    Scene {
        name: "settings-todo",
        tree_required: true,
        tooltip_required: false,
        steps: &[
            Step::ShowShell,
            Step::MainTree,
            Step::NavWorkbench(NavWorkbenchScene::TodoSettings),
        ],
    },
    Scene {
        name: "settings-todo-telex",
        tree_required: true,
        tooltip_required: false,
        steps: &[
            Step::ShowShell,
            Step::MainTree,
            Step::NavWorkbench(NavWorkbenchScene::TodoSettingsTelex),
        ],
    },
    Scene {
        name: "settings-todo-invalid",
        tree_required: true,
        tooltip_required: false,
        steps: &[
            Step::ShowShell,
            Step::MainTree,
            Step::NavWorkbench(NavWorkbenchScene::TodoSettingsInvalid),
        ],
    },
    Scene {
        name: "navigation-bar",
        tree_required: true,
        tooltip_required: false,
        steps: &[
            Step::ShowShell,
            Step::MainTree,
            Step::NavWorkbench(NavWorkbenchScene::NavigationBar),
        ],
    },
    Scene {
        name: "navigation-bar-dropdown",
        tree_required: true,
        tooltip_required: false,
        steps: &[
            Step::ShowShell,
            Step::MainTree,
            Step::NavWorkbench(NavWorkbenchScene::NavigationBarDropdown),
        ],
    },
    Scene {
        name: "navigation-bar-filter-telex",
        tree_required: true,
        tooltip_required: false,
        steps: &[
            Step::ShowShell,
            Step::MainTree,
            Step::NavWorkbench(NavWorkbenchScene::NavigationBarFilterTelex),
        ],
    },
    Scene {
        name: "navigation-bar-focused",
        tree_required: true,
        tooltip_required: false,
        steps: &[
            Step::ShowShell,
            Step::MainTree,
            Step::NavWorkbench(NavWorkbenchScene::NavigationBarFocused),
        ],
    },
    Scene {
        name: "scratch-language-picker",
        tree_required: true,
        tooltip_required: false,
        steps: &[
            Step::ShowShell,
            Step::MainTree,
            Step::NavWorkbench(NavWorkbenchScene::ScratchLanguagePicker),
        ],
    },
    Scene {
        name: "scratch-language-picker-telex",
        tree_required: true,
        tooltip_required: false,
        steps: &[
            Step::ShowShell,
            Step::MainTree,
            Step::NavWorkbench(NavWorkbenchScene::ScratchLanguagePickerTelex),
        ],
    },
    Scene {
        name: "scratch-editor",
        tree_required: true,
        tooltip_required: false,
        steps: &[
            Step::ShowShell,
            Step::MainTree,
            Step::NavWorkbench(NavWorkbenchScene::ScratchEditor),
        ],
    },
    Scene {
        name: "scratches-tree",
        tree_required: true,
        tooltip_required: false,
        steps: &[
            Step::ShowShell,
            Step::MainTree,
            Step::NavWorkbench(NavWorkbenchScene::ScratchesTree),
        ],
    },
    Scene {
        name: "code-vision",
        tree_required: true,
        tooltip_required: false,
        steps: &[
            Step::ShowShell,
            Step::MainTree,
            Step::NavWorkbench(NavWorkbenchScene::CodeVision),
        ],
    },
    Scene {
        name: "code-vision-soft-wrap",
        tree_required: true,
        tooltip_required: false,
        steps: &[
            Step::ShowShell,
            Step::MainTree,
            Step::NavWorkbench(NavWorkbenchScene::CodeVisionSoftWrap),
        ],
    },
    Scene {
        name: "code-vision-usages",
        tree_required: true,
        tooltip_required: false,
        steps: &[
            Step::ShowShell,
            Step::MainTree,
            Step::NavWorkbench(NavWorkbenchScene::CodeVisionUsages),
        ],
    },
    Scene {
        name: "code-vision-implementations",
        tree_required: true,
        tooltip_required: false,
        steps: &[
            Step::ShowShell,
            Step::MainTree,
            Step::NavWorkbench(NavWorkbenchScene::CodeVisionImplementations),
        ],
    },
    Scene {
        name: "settings-code-vision",
        tree_required: true,
        tooltip_required: false,
        steps: &[
            Step::ShowShell,
            Step::MainTree,
            Step::NavWorkbench(NavWorkbenchScene::CodeVisionSettings),
        ],
    },
    Scene {
        name: "perf-code-vision",
        tree_required: true,
        tooltip_required: false,
        steps: &[Step::ShowShell, Step::MainTree],
    },
    Scene {
        name: "view-distraction-free",
        tree_required: false,
        tooltip_required: false,
        steps: &[
            Step::ShowShell,
            Step::NavWorkbench(NavWorkbenchScene::ViewDistractionFree),
        ],
    },
    Scene {
        name: "view-presentation",
        tree_required: false,
        tooltip_required: false,
        steps: &[
            Step::ShowShell,
            Step::NavWorkbench(NavWorkbenchScene::ViewPresentation),
        ],
    },
    Scene {
        name: "quick-switch",
        tree_required: true,
        tooltip_required: false,
        steps: &[
            Step::ShowShell,
            Step::MainTree,
            Step::NavWorkbench(NavWorkbenchScene::QuickSwitch),
        ],
    },
    Scene {
        name: "quick-switch-theme",
        tree_required: true,
        tooltip_required: false,
        steps: &[
            Step::ShowShell,
            Step::MainTree,
            Step::NavWorkbench(NavWorkbenchScene::QuickSwitchTheme),
        ],
    },
    Scene {
        name: "quick-switch-look",
        tree_required: true,
        tooltip_required: false,
        steps: &[
            Step::ShowShell,
            Step::MainTree,
            Step::NavWorkbench(NavWorkbenchScene::QuickSwitchLook),
        ],
    },
    Scene {
        name: "quick-switch-filter-telex",
        tree_required: true,
        tooltip_required: false,
        steps: &[
            Step::ShowShell,
            Step::MainTree,
            Step::NavWorkbench(NavWorkbenchScene::QuickSwitchFilterTelex),
        ],
    },
    Scene {
        name: "view-zen",
        tree_required: false,
        tooltip_required: false,
        steps: &[
            Step::ShowShell,
            Step::NavWorkbench(NavWorkbenchScene::ViewZen),
        ],
    },
    Scene {
        name: "quick-switch-view-mode",
        tree_required: true,
        tooltip_required: false,
        steps: &[
            Step::ShowShell,
            Step::MainTree,
            Step::NavWorkbench(NavWorkbenchScene::QuickSwitchViewMode),
        ],
    },
    Scene {
        name: "quick-switch-keymap",
        tree_required: true,
        tooltip_required: false,
        steps: &[
            Step::ShowShell,
            Step::MainTree,
            Step::NavWorkbench(NavWorkbenchScene::QuickSwitchKeymap),
        ],
    },
    Scene {
        name: "perf-navigation-dropdown",
        tree_required: true,
        tooltip_required: false,
        steps: &[Step::ShowShell, Step::MainTree],
    },
    Scene {
        name: "perf-frameworks",
        tree_required: false,
        tooltip_required: false,
        steps: &[Step::ShowShell],
    },
    Scene {
        name: "fw-vue-sfc-highlight",
        tree_required: true,
        tooltip_required: false,
        steps: &[
            Step::ShowShell,
            Step::MainTree,
            Step::Frameworks(super::frameworks_scenes::FrameworksScene::VueSfcHighlight),
        ],
    },
    Scene {
        name: "fw-svelte-highlight",
        tree_required: true,
        tooltip_required: false,
        steps: &[
            Step::ShowShell,
            Step::MainTree,
            Step::Frameworks(super::frameworks_scenes::FrameworksScene::SvelteHighlight),
        ],
    },
    Scene {
        name: "fw-vue-status-not-installed",
        tree_required: true,
        tooltip_required: false,
        steps: &[
            Step::ShowShell,
            Step::MainTree,
            Step::Frameworks(super::frameworks_scenes::FrameworksScene::VueStatusNotInstalled),
        ],
    },
    Scene {
        name: "fw-vue-status-untrusted",
        tree_required: true,
        tooltip_required: false,
        steps: &[
            Step::ShowShell,
            Step::MainTree,
            Step::Frameworks(super::frameworks_scenes::FrameworksScene::VueStatusUntrusted),
        ],
    },
    Scene {
        name: "fw-settings-frameworks",
        tree_required: true,
        tooltip_required: false,
        steps: &[
            Step::ShowShell,
            Step::MainTree,
            Step::Frameworks(super::frameworks_scenes::FrameworksScene::SettingsFrameworks),
        ],
    },
    Scene {
        name: "fw-vue-completion",
        tree_required: true,
        tooltip_required: false,
        steps: &[
            Step::ShowShell,
            Step::MainTree,
            Step::Frameworks(super::frameworks_scenes::FrameworksScene::VueCompletion),
        ],
    },
    Scene {
        name: "fw-vue-diagnostics",
        tree_required: true,
        tooltip_required: false,
        steps: &[
            Step::ShowShell,
            Step::MainTree,
            Step::Frameworks(super::frameworks_scenes::FrameworksScene::VueDiagnostics),
        ],
    },
    Scene {
        name: "fw-vue-hover",
        tree_required: true,
        tooltip_required: false,
        steps: &[
            Step::ShowShell,
            Step::MainTree,
            Step::Frameworks(super::frameworks_scenes::FrameworksScene::VueHover),
        ],
    },
    Scene {
        name: "fw-angular-template-completion",
        tree_required: true,
        tooltip_required: false,
        steps: &[
            Step::ShowShell,
            Step::MainTree,
            Step::Frameworks(super::frameworks_scenes::FrameworksScene::AngularTemplateCompletion),
        ],
    },
    Scene {
        name: "fw-angular-inline-template-diagnostics",
        tree_required: true,
        tooltip_required: false,
        steps: &[
            Step::ShowShell,
            Step::MainTree,
            Step::Frameworks(
                super::frameworks_scenes::FrameworksScene::AngularInlineTemplateDiagnostics,
            ),
        ],
    },
    Scene {
        name: "fw-svelte-completion",
        tree_required: true,
        tooltip_required: false,
        steps: &[
            Step::ShowShell,
            Step::MainTree,
            Step::Frameworks(super::frameworks_scenes::FrameworksScene::SvelteCompletion),
        ],
    },
    Scene {
        name: "fw-svelte-diagnostics",
        tree_required: true,
        tooltip_required: false,
        steps: &[
            Step::ShowShell,
            Step::MainTree,
            Step::Frameworks(super::frameworks_scenes::FrameworksScene::SvelteDiagnostics),
        ],
    },
    Scene {
        name: "fw-sveltekit-route-markers",
        tree_required: true,
        tooltip_required: false,
        steps: &[
            Step::ShowShell,
            Step::MainTree,
            Step::Frameworks(super::frameworks_scenes::FrameworksScene::SvelteKitRouteMarkers),
        ],
    },
    Scene {
        name: "fw-svelte-server-live",
        tree_required: true,
        tooltip_required: false,
        steps: &[
            Step::ShowShell,
            Step::MainTree,
            Step::Frameworks(super::frameworks_scenes::FrameworksScene::SvelteServerLive),
        ],
    },
    Scene {
        name: "fw-vue-structure",
        tree_required: true,
        tooltip_required: false,
        steps: &[
            Step::ShowShell,
            Step::MainTree,
            Step::Frameworks(super::frameworks_scenes::FrameworksScene::VueStructure),
        ],
    },
    Scene {
        name: "fw-watchers-run-console",
        tree_required: true,
        tooltip_required: false,
        steps: &[
            Step::ShowShell,
            Step::MainTree,
            Step::Frameworks(super::frameworks_scenes::FrameworksScene::WatchersRunConsole),
        ],
    },
    Scene {
        name: "fw-watchers-live",
        tree_required: true,
        tooltip_required: false,
        steps: &[
            Step::ShowShell,
            Step::MainTree,
            Step::Frameworks(super::frameworks_scenes::FrameworksScene::WatchersLive),
        ],
    },
    Scene {
        name: "fw-angular-run-configs",
        tree_required: true,
        tooltip_required: false,
        steps: &[
            Step::ShowShell,
            Step::MainTree,
            Step::Frameworks(super::frameworks_scenes::FrameworksScene::AngularRunConfigs),
        ],
    },
    Scene {
        name: "fw-watchers-settings-list",
        tree_required: true,
        tooltip_required: false,
        steps: &[
            Step::ShowShell,
            Step::MainTree,
            Step::Frameworks(super::frameworks_scenes::FrameworksScene::WatchersSettingsList),
        ],
    },
    Scene {
        name: "fw-watchers-settings-editor",
        tree_required: true,
        tooltip_required: false,
        steps: &[
            Step::ShowShell,
            Step::MainTree,
            Step::Frameworks(super::frameworks_scenes::FrameworksScene::WatchersSettingsEditor),
        ],
    },
    Scene {
        name: "fw-watchers-settings-telex",
        tree_required: true,
        tooltip_required: false,
        steps: &[
            Step::ShowShell,
            Step::MainTree,
            Step::Frameworks(super::frameworks_scenes::FrameworksScene::WatchersSettingsTelex),
        ],
    },
    Scene {
        name: "fw-watchers-settings-validation",
        tree_required: true,
        tooltip_required: false,
        steps: &[
            Step::ShowShell,
            Step::MainTree,
            Step::Frameworks(super::frameworks_scenes::FrameworksScene::WatchersSettingsValidation),
        ],
    },
    Scene {
        name: "fw-watchers-error-status",
        tree_required: true,
        tooltip_required: false,
        steps: &[
            Step::ShowShell,
            Step::MainTree,
            Step::Frameworks(super::frameworks_scenes::FrameworksScene::WatchersErrorStatus),
        ],
    },
    Scene {
        name: "fw-watchers-paused",
        tree_required: true,
        tooltip_required: false,
        steps: &[
            Step::ShowShell,
            Step::MainTree,
            Step::Frameworks(super::frameworks_scenes::FrameworksScene::WatchersPaused),
        ],
    },
    Scene {
        name: "fw-alias-import-completion",
        tree_required: true,
        tooltip_required: false,
        steps: &[
            Step::ShowShell,
            Step::MainTree,
            Step::Frameworks(super::frameworks_scenes::FrameworksScene::AliasImportCompletion),
        ],
    },
    Scene {
        name: "fw-settings-frameworks-manual-alias",
        tree_required: true,
        tooltip_required: false,
        steps: &[
            Step::ShowShell,
            Step::MainTree,
            Step::Frameworks(super::frameworks_scenes::FrameworksScene::SettingsManualAlias),
        ],
    },
    Scene {
        name: "fw-alias-find-usages",
        tree_required: true,
        tooltip_required: false,
        steps: &[
            Step::ShowShell,
            Step::MainTree,
            Step::Frameworks(super::frameworks_scenes::FrameworksScene::AliasFindUsages),
        ],
    },
    Scene {
        name: "fw-alias-project-errors-unsupported",
        tree_required: true,
        tooltip_required: false,
        steps: &[
            Step::ShowShell,
            Step::MainTree,
            Step::Frameworks(super::frameworks_scenes::FrameworksScene::AliasProjectErrors),
        ],
    },
    Scene {
        name: "fw-npm-hints-inlay",
        tree_required: true,
        tooltip_required: false,
        steps: &[
            Step::ShowShell,
            Step::MainTree,
            Step::Frameworks(super::frameworks_scenes::FrameworksScene::NpmHintsInlay),
        ],
    },
    Scene {
        name: "fw-npm-hints-hover",
        tree_required: true,
        tooltip_required: false,
        steps: &[
            Step::ShowShell,
            Step::MainTree,
            Step::Frameworks(super::frameworks_scenes::FrameworksScene::NpmHintsHover),
        ],
    },
    Scene {
        name: "fw-npm-upgrade-intention",
        tree_required: true,
        tooltip_required: false,
        steps: &[
            Step::ShowShell,
            Step::MainTree,
            Step::Frameworks(super::frameworks_scenes::FrameworksScene::NpmUpgradeIntention),
        ],
    },
    Scene {
        name: "fw-npm-safe-candidate-hover",
        tree_required: true,
        tooltip_required: false,
        steps: &[
            Step::ShowShell,
            Step::MainTree,
            Step::Frameworks(super::frameworks_scenes::FrameworksScene::NpmCandidateHover),
        ],
    },
    Scene {
        name: "fw-npm-safe-candidate-fix",
        tree_required: true,
        tooltip_required: false,
        steps: &[
            Step::ShowShell,
            Step::MainTree,
            Step::Frameworks(super::frameworks_scenes::FrameworksScene::NpmCandidateFix),
        ],
    },
    Scene {
        name: "scopes-settings",
        tree_required: true,
        tooltip_required: false,
        steps: &[
            Step::ShowShell,
            Step::MainTree,
            Step::Scopes(ScopesScene::Settings),
        ],
    },
    Scene {
        name: "scopes-settings-invalid",
        tree_required: true,
        tooltip_required: false,
        steps: &[
            Step::ShowShell,
            Step::MainTree,
            Step::Scopes(ScopesScene::SettingsInvalid),
        ],
    },
    Scene {
        name: "scopes-find-picker",
        tree_required: true,
        tooltip_required: false,
        steps: &[
            Step::ShowShell,
            Step::MainTree,
            Step::Scopes(ScopesScene::FindPicker),
        ],
    },
    Scene {
        name: "status-items",
        tree_required: true,
        tooltip_required: false,
        steps: &[
            Step::ShowShell,
            Step::MainTree,
            Step::StatusItems(StatusItemsScene::Live),
        ],
    },
    Scene {
        name: "status-items-idle",
        tree_required: true,
        tooltip_required: false,
        steps: &[
            Step::ShowShell,
            Step::MainTree,
            Step::StatusItems(StatusItemsScene::Idle),
        ],
    },
    Scene {
        name: "status-items-narrow",
        tree_required: true,
        tooltip_required: false,
        steps: &[
            Step::ShowShell,
            Step::MainTree,
            Step::StatusItems(StatusItemsScene::Narrow),
        ],
    },
    Scene {
        name: "status-items-keep-awake-menu",
        tree_required: true,
        tooltip_required: false,
        steps: &[
            Step::ShowShell,
            Step::MainTree,
            Step::StatusItems(StatusItemsScene::KeepAwakeMenu),
        ],
    },
    Scene {
        name: "status-items-terminals-menu",
        tree_required: true,
        tooltip_required: false,
        steps: &[
            Step::ShowShell,
            Step::MainTree,
            Step::StatusItems(StatusItemsScene::TerminalsMenu),
        ],
    },
    Scene {
        name: "status-items-ports-popover",
        tree_required: true,
        tooltip_required: false,
        steps: &[
            Step::ShowShell,
            Step::MainTree,
            Step::StatusItems(StatusItemsScene::PortsPopover),
        ],
    },
    Scene {
        name: "status-items-ports-empty",
        tree_required: true,
        tooltip_required: false,
        steps: &[
            Step::ShowShell,
            Step::MainTree,
            Step::StatusItems(StatusItemsScene::PortsEmpty),
        ],
    },
    Scene {
        name: "status-items-tasks-popover",
        tree_required: true,
        tooltip_required: false,
        steps: &[
            Step::ShowShell,
            Step::MainTree,
            Step::StatusItems(StatusItemsScene::TasksPopover),
        ],
    },
    Scene {
        name: "status-items-context-menu",
        tree_required: true,
        tooltip_required: false,
        steps: &[
            Step::ShowShell,
            Step::MainTree,
            Step::StatusItems(StatusItemsScene::ContextMenu),
        ],
    },
    Scene {
        name: "status-items-overflow-menu",
        tree_required: true,
        tooltip_required: false,
        steps: &[
            Step::ShowShell,
            Step::MainTree,
            Step::StatusItems(StatusItemsScene::OverflowMenu),
        ],
    },
    Scene {
        name: "py-editor",
        tree_required: true,
        tooltip_required: false,
        steps: &[
            Step::ShowShell,
            Step::MainTree,
            Step::Python(super::python_scenes::PythonScene::Editor),
        ],
    },
    Scene {
        name: "py-interpreter-picker",
        tree_required: true,
        tooltip_required: false,
        steps: &[
            Step::ShowShell,
            Step::MainTree,
            Step::Python(super::python_scenes::PythonScene::InterpreterPicker),
        ],
    },
    Scene {
        name: "py-uv-not-synced",
        tree_required: true,
        tooltip_required: false,
        steps: &[
            Step::ShowShell,
            Step::MainTree,
            Step::Python(super::python_scenes::PythonScene::UvNotSynced),
        ],
    },
    Scene {
        name: "py-server-missing",
        tree_required: true,
        tooltip_required: false,
        steps: &[
            Step::ShowShell,
            Step::MainTree,
            Step::Python(super::python_scenes::PythonScene::ServerMissing),
        ],
    },
    Scene {
        name: "py-ruff-diagnostics",
        tree_required: true,
        tooltip_required: false,
        steps: &[
            Step::ShowShell,
            Step::MainTree,
            Step::Python(super::python_scenes::PythonScene::RuffDiagnostics),
        ],
    },
    Scene {
        name: "py-tests",
        tree_required: true,
        tooltip_required: false,
        steps: &[
            Step::ShowShell,
            Step::MainTree,
            Step::Python(super::python_scenes::PythonScene::Tests),
        ],
    },
    Scene {
        name: "py-structure",
        tree_required: true,
        tooltip_required: false,
        steps: &[
            Step::ShowShell,
            Step::MainTree,
            Step::Python(super::python_scenes::PythonScene::Structure),
        ],
    },
    Scene {
        name: "py-debug-hint",
        tree_required: true,
        tooltip_required: false,
        steps: &[
            Step::ShowShell,
            Step::MainTree,
            Step::Python(super::python_scenes::PythonScene::DebugHint),
        ],
    },
    Scene {
        name: "py-run-dialog",
        tree_required: true,
        tooltip_required: false,
        steps: &[
            Step::ShowShell,
            Step::MainTree,
            Step::Python(super::python_scenes::PythonScene::RunDialog),
        ],
    },
    Scene {
        name: "py-settings",
        tree_required: true,
        tooltip_required: false,
        steps: &[
            Step::ShowShell,
            Step::MainTree,
            Step::Python(super::python_scenes::PythonScene::Settings),
        ],
    },
    Scene {
        name: "toml-structure",
        tree_required: true,
        tooltip_required: false,
        steps: &[
            Step::ShowShell,
            Step::MainTree,
            Step::Python(super::python_scenes::PythonScene::TomlStructure),
        ],
    },
    Scene {
        name: "yaml-structure",
        tree_required: true,
        tooltip_required: false,
        steps: &[
            Step::ShowShell,
            Step::MainTree,
            Step::Python(super::python_scenes::PythonScene::YamlStructure),
        ],
    },
    Scene {
        name: "md-structure",
        tree_required: true,
        tooltip_required: false,
        steps: &[
            Step::ShowShell,
            Step::MainTree,
            Step::Python(super::python_scenes::PythonScene::MarkdownStructure),
        ],
    },
    Scene {
        name: "perf-python-typing",
        tree_required: false,
        tooltip_required: false,
        steps: &[Step::ShowShell],
    },
    Scene {
        name: "rust-highlight",
        tree_required: true,
        tooltip_required: false,
        steps: &[
            Step::ShowShell,
            Step::MainTree,
            Step::Rust(super::rust_scenes::RustScene::Highlight),
        ],
    },
    Scene {
        name: "rust-server-live",
        tree_required: true,
        tooltip_required: false,
        steps: &[
            Step::ShowShell,
            Step::MainTree,
            Step::Rust(super::rust_scenes::RustScene::ServerLive),
        ],
    },
    Scene {
        name: "rust-status-not-installed",
        tree_required: true,
        tooltip_required: false,
        steps: &[
            Step::ShowShell,
            Step::MainTree,
            Step::Rust(super::rust_scenes::RustScene::StatusNotInstalled),
        ],
    },
    Scene {
        name: "rust-completion",
        tree_required: true,
        tooltip_required: false,
        steps: &[
            Step::ShowShell,
            Step::MainTree,
            Step::Rust(super::rust_scenes::RustScene::Completion),
        ],
    },
    Scene {
        name: "rust-diagnostics",
        tree_required: true,
        tooltip_required: false,
        steps: &[
            Step::ShowShell,
            Step::MainTree,
            Step::Rust(super::rust_scenes::RustScene::Diagnostics),
        ],
    },
    Scene {
        name: "rust-settings",
        tree_required: true,
        tooltip_required: false,
        steps: &[
            Step::ShowShell,
            Step::MainTree,
            Step::Rust(super::rust_scenes::RustScene::Settings),
        ],
    },
    Scene {
        name: "rust-run-gutter",
        tree_required: true,
        tooltip_required: false,
        steps: &[
            Step::ShowShell,
            Step::MainTree,
            Step::Rust(super::rust_scenes::RustScene::RunGutter),
        ],
    },
    Scene {
        name: "perf-rust",
        tree_required: true,
        tooltip_required: false,
        steps: &[Step::ShowShell, Step::MainTree],
    },
    Scene {
        name: "rust-tests-window",
        tree_required: true,
        tooltip_required: false,
        steps: &[
            Step::ShowShell,
            Step::MainTree,
            Step::Rust(super::rust_scenes::RustScene::TestsWindow),
        ],
    },
    Scene {
        name: "perf-agent-chat",
        tree_required: true,
        tooltip_required: false,
        steps: &[Step::ShowShell, Step::MainTree],
    },
    Scene {
        name: "agent-chat-empty",
        tree_required: true,
        tooltip_required: false,
        steps: &[
            Step::ShowShell,
            Step::MainTree,
            Step::AgentChat(super::agent_chat_scenes::AgentChatScene::Empty),
        ],
    },
    Scene {
        name: "agent-chat-not-installed",
        tree_required: true,
        tooltip_required: false,
        steps: &[
            Step::ShowShell,
            Step::MainTree,
            Step::AgentChat(super::agent_chat_scenes::AgentChatScene::NotInstalled),
        ],
    },
    Scene {
        name: "agent-chat-untrusted",
        tree_required: true,
        tooltip_required: false,
        steps: &[
            Step::ShowShell,
            Step::MainTree,
            Step::AgentChat(super::agent_chat_scenes::AgentChatScene::Untrusted),
        ],
    },
    Scene {
        name: "agent-chat-conversation",
        tree_required: true,
        tooltip_required: false,
        steps: &[
            Step::ShowShell,
            Step::MainTree,
            Step::AgentChat(super::agent_chat_scenes::AgentChatScene::Conversation),
        ],
    },
    Scene {
        name: "agent-chat-busy",
        tree_required: true,
        tooltip_required: false,
        steps: &[
            Step::ShowShell,
            Step::MainTree,
            Step::AgentChat(super::agent_chat_scenes::AgentChatScene::Busy),
        ],
    },
    Scene {
        name: "agent-chat-sessions",
        tree_required: true,
        tooltip_required: false,
        steps: &[
            Step::ShowShell,
            Step::MainTree,
            Step::AgentChat(super::agent_chat_scenes::AgentChatScene::Sessions),
        ],
    },
    Scene {
        name: "agent-chat-permission-edit",
        tree_required: true,
        tooltip_required: false,
        steps: &[
            Step::ShowShell,
            Step::MainTree,
            Step::AgentChat(super::agent_chat_scenes::AgentChatScene::PermissionEdit),
        ],
    },
    Scene {
        name: "agent-chat-permission-command",
        tree_required: true,
        tooltip_required: false,
        steps: &[
            Step::ShowShell,
            Step::MainTree,
            Step::AgentChat(super::agent_chat_scenes::AgentChatScene::PermissionCommand),
        ],
    },
    Scene {
        name: "agent-chat-diff-tab",
        tree_required: true,
        tooltip_required: false,
        steps: &[
            Step::ShowShell,
            Step::MainTree,
            Step::AgentChat(super::agent_chat_scenes::AgentChatScene::DiffTab),
        ],
    },
    Scene {
        name: "agent-chat-mention",
        tree_required: true,
        tooltip_required: false,
        steps: &[
            Step::ShowShell,
            Step::MainTree,
            Step::AgentChat(super::agent_chat_scenes::AgentChatScene::Mention),
        ],
    },
    Scene {
        name: "agent-settings",
        tree_required: true,
        tooltip_required: false,
        steps: &[
            Step::ShowShell,
            Step::MainTree,
            Step::AgentChat(super::agent_chat_scenes::AgentChatScene::Settings),
        ],
    },
];

// The native shutdown test uses a live session. This route is outside the capture inventory.
static PYTHON_DEBUG_LIVE: Scene = Scene {
    name: "python-debug-live",
    tree_required: true,
    tooltip_required: false,
    steps: &[
        Step::ShowShell,
        Step::MainTree,
        Step::Python(super::python_scenes::PythonScene::DebugLive),
    ],
};

pub fn find(name: &str) -> Result<&'static Scene, String> {
    if cfg!(debug_assertions) && name == PYTHON_DEBUG_LIVE.name {
        return Ok(&PYTHON_DEBUG_LIVE);
    }
    SCENES
        .iter()
        .find(|scene| scene.name == name)
        .ok_or_else(|| {
            format!(
                "unknown scene {name:?}; available scenes: {}",
                names().join(", ")
            )
        })
}
pub fn names() -> Vec<&'static str> {
    SCENES.iter().map(|scene| scene.name).collect()
}

#[test]
fn status_items_scenes_are_registered_at_the_end_with_the_tree() {
    let expected = [
        ("status-items", StatusItemsScene::Live),
        ("status-items-idle", StatusItemsScene::Idle),
        ("status-items-narrow", StatusItemsScene::Narrow),
        (
            "status-items-keep-awake-menu",
            StatusItemsScene::KeepAwakeMenu,
        ),
        (
            "status-items-terminals-menu",
            StatusItemsScene::TerminalsMenu,
        ),
        ("status-items-ports-popover", StatusItemsScene::PortsPopover),
        ("status-items-ports-empty", StatusItemsScene::PortsEmpty),
        ("status-items-tasks-popover", StatusItemsScene::TasksPopover),
        ("status-items-context-menu", StatusItemsScene::ContextMenu),
        ("status-items-overflow-menu", StatusItemsScene::OverflowMenu),
    ];
    // The Python scenes were appended after the status item scenes.
    let end = SCENES
        .iter()
        .position(|scene| scene.name == "py-editor")
        .unwrap();
    let tail = &SCENES[end - expected.len()..end];
    for (scene, (name, kind)) in tail.iter().zip(expected) {
        assert_eq!(scene.name, name);
        assert!(scene.tree_required, "{name}");
        assert!(matches!(
            scene.steps,
            [Step::ShowShell, Step::MainTree, Step::StatusItems(actual)] if *actual == kind
        ));
    }
}

#[cfg(test)]
#[test]
fn scopes_scenes_are_registered_with_the_tree_and_the_driver_hook() {
    for (name, kind) in [
        ("scopes-settings", ScopesScene::Settings),
        ("scopes-settings-invalid", ScopesScene::SettingsInvalid),
        ("scopes-find-picker", ScopesScene::FindPicker),
    ] {
        let scene = find(name).unwrap();
        assert!(scene.tree_required, "{name}");
        assert!(matches!(
            scene.steps,
            [Step::ShowShell, Step::MainTree, Step::Scopes(actual)] if *actual == kind
        ));
    }
}

#[cfg(test)]
#[test]
fn search_scenes_are_registered_with_steps() {
    for (name, kind) in [
        ("find-in-files-results", SearchScene::Results),
        ("find-in-files-empty", SearchScene::Empty),
        ("find-in-files-searching", SearchScene::Searching),
        ("find-in-files-telex", SearchScene::Telex),
        ("find-window-pinned-tabs", SearchScene::PinnedTabs),
        ("find-window-preview", SearchScene::Preview),
        ("replace-in-files-preview", SearchScene::ReplacePreview),
        ("replace-in-files-outcome", SearchScene::ReplaceOutcome),
        ("find-usages-results", SearchScene::UsagesResults),
        ("find-usages-empty", SearchScene::UsagesEmpty),
        ("usages-popup", SearchScene::UsagesPopup),
        ("usages-popup-analysing", SearchScene::UsagesPopupAnalysing),
        ("search-everywhere-all", SearchScene::EverywhereAll),
        ("search-everywhere-classes", SearchScene::EverywhereClasses),
        ("search-everywhere-text", SearchScene::EverywhereText),
        ("search-everywhere-telex", SearchScene::EverywhereTelex),
    ] {
        let scene = find(name).unwrap();
        assert_eq!(scene.steps, &[Step::ShowShell, Step::Search(kind)]);
    }
}

#[cfg(test)]
#[test]
fn perf_search_scenes_are_registered_with_steps() {
    assert_eq!(find("perf-find-tree").unwrap().steps, &[Step::ShowShell]);
    assert_eq!(
        find("perf-replace-preview").unwrap().steps,
        &[Step::ShowShell]
    );
    assert_eq!(find("perf-usages").unwrap().steps, &[Step::ShowShell]);
    assert_eq!(
        find("perf-search-everywhere").unwrap().steps,
        &[Step::ShowShell]
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fold_scenes_are_registered_with_steps() {
        for (name, kind) in [
            ("fold-collapsed", FoldScene::Collapsed),
            ("fold-closer-on-body-row", FoldScene::CloserOnBodyRow),
            ("fold-chevrons-hover", FoldScene::ChevronsHover),
            ("fold-nested", FoldScene::Nested),
            ("fold-jsx-imports-comment", FoldScene::JsxImportsComment),
            ("fold-diagnostic", FoldScene::Diagnostic),
            ("fold-selection", FoldScene::Selection),
            ("fold-telex", FoldScene::Telex),
            ("fold-caret-placeholder", FoldScene::CaretPlaceholder),
            ("fold-zoom", FoldScene::Zoom),
        ] {
            let scene = find(name).unwrap();
            assert_eq!(
                scene.steps,
                &[
                    Step::ShowShell,
                    Step::MainTree,
                    Step::FocusEditor,
                    Step::Fold(kind)
                ],
                "{name}"
            );
        }
    }

    #[test]
    fn perf_fold_is_registered_with_steps() {
        let scene = find("perf-fold").unwrap();
        assert_eq!(scene.steps, &[Step::ShowShell]);
    }
    #[test]
    fn unknown_scene_name_is_rejected_with_the_list() {
        let error = find("unknown").unwrap_err();
        assert!(error.contains("unknown scene"));
        for name in names() {
            assert!(error.contains(name));
        }
    }
    #[test]
    fn every_registered_scene_has_steps() {
        assert!(!SCENES.is_empty());
        let mut names = std::collections::BTreeSet::new();
        for scene in SCENES {
            assert!(!scene.steps.is_empty(), "{}", scene.name);
            assert!(names.insert(scene.name));
        }
    }

    #[test]
    fn every_workbench_scene_is_registered_once() {
        let registered = names();
        for name in [
            "tree-new-file",
            "tree-rename",
            "tree-rename-telex",
            "tree-rename-error",
            "status-file",
            "status-file-readonly",
            "typescript-picker",
            "typescript-picker-untrusted",
            "menu-open-recent",
            "dialog-trash",
            "tree-reveal",
            "dock-terminal",
            "dock-terminal-untrusted",
            "dock-terminal-telex",
            "dock-terminal-selection",
            "run-running",
            "run-failed",
            "npm-scripts",
            "npm-scripts-untrusted",
            "run-dialog-script",
            "run-dialog-command-invalid",
            "run-dialog-telex",
            "run-selector-menu",
            "run-dev-server",
            "services",
        ] {
            assert_eq!(find(name).unwrap().name, name);
            assert_eq!(registered.iter().filter(|&&entry| entry == name).count(), 1);
        }
    }

    #[test]
    fn git_scenes_are_registered_with_steps() {
        let scene = find("git-worktree-trust").unwrap();
        assert_eq!(
            scene.steps,
            &[Step::ShowShell, Step::Git(GitScene::WorktreeTrust)]
        );
        assert_eq!(
            names().iter().filter(|&&name| name == scene.name).count(),
            1
        );
    }

    #[test]
    fn git_gutter_scene_is_registered() {
        assert_eq!(
            find("git-gutter-markers").unwrap().steps,
            &[Step::ShowShell, Step::Git(GitScene::GutterMarkers)]
        );
    }

    #[test]
    fn hunk_popup_scene_is_registered() {
        assert_eq!(
            find("git-hunk-popup").unwrap().steps,
            &[Step::ShowShell, Step::Git(GitScene::HunkPopup)]
        );
    }

    #[test]
    fn perf_git_is_registered() {
        assert_eq!(find("perf-git").unwrap().steps, &[Step::ShowShell]);
    }
    #[test]
    fn diff_scenes_are_registered_with_their_layouts() {
        for (name, mode) in [
            ("git-diff-side-by-side", GitScene::DiffSideBySide),
            ("git-diff-unified", GitScene::DiffUnified),
        ] {
            assert_eq!(
                find(name).unwrap().steps,
                &[Step::ShowShell, Step::Git(mode)]
            );
        }
    }

    #[test]
    fn merge_scenes_are_registered() {
        for (name, kind) in [
            ("git-merge-view", GitScene::MergeView),
            ("git-merge-resolved", GitScene::MergeResolved),
        ] {
            assert_eq!(
                find(name).unwrap().steps,
                &[Step::ShowShell, Step::Git(kind)]
            );
        }
    }
    #[test]
    fn vcs_scenes_are_registered() {
        for (name, kind) in [
            ("git-branches-popup", GitScene::BranchesPopup),
            ("git-branch-actions", GitScene::BranchActions),
            ("git-branch-new", GitScene::BranchNew),
            ("git-widget-off", GitScene::WidgetOff),
            ("git-sync-progress", GitScene::SyncProgress),
            ("git-sync-error", GitScene::SyncError),
        ] {
            assert_eq!(
                find(name).unwrap().steps,
                &[Step::ShowShell, Step::Git(kind)]
            );
        }
    }

    #[test]
    fn clone_dialog_scenes_are_registered() {
        for (name, kind) in [
            ("git-clone-dialog", GitScene::CloneDialog),
            ("git-clone-progress", GitScene::CloneProgress),
            ("git-clone-invalid", GitScene::CloneInvalid),
            ("git-commit-window", GitScene::CommitWindow),
            ("git-commit-composing", GitScene::CommitComposing),
            ("git-commit-amend", GitScene::CommitAmend),
        ] {
            assert_eq!(
                find(name).unwrap().steps,
                &[Step::ShowShell, Step::Git(kind)]
            );
        }
    }
    #[test]
    fn the_gutter_breakpoints_scene_is_registered() {
        assert_eq!(
            find("gutter-breakpoints").unwrap().steps,
            &[Step::ShowShell, Step::Debug(DebugScene::GutterBreakpoints)]
        );
    }

    #[test]
    fn perf_debug_vars_is_registered() {
        let scene = find("perf-debug-vars").unwrap();
        assert_eq!(scene.steps, &[Step::ShowShell]);
        assert!(!scene.tree_required);
    }

    #[test]
    fn perf_test_tree_is_registered() {
        let scene = find("perf-test-tree").unwrap();
        assert_eq!(scene.steps, &[Step::ShowShell]);
        assert!(!scene.tree_required);
    }

    #[test]
    fn single_test_debug_scenes_are_registered() {
        assert_eq!(
            find("tests-gutter-menu-debug").unwrap().steps,
            &[Step::ShowShell, Step::Tests(TestScene::GutterMenuDebug)],
        );
        assert_eq!(
            find("debug-test-paused").unwrap().steps,
            &[Step::ShowShell, Step::Debug(DebugScene::TestPaused)],
        );
    }

    #[test]
    fn chrome_scenes_are_registered_with_steps() {
        for (name, kind) in [
            ("npm-scripts-managers", ChromeScene::NpmScriptsManagers),
            ("run-config-manager", ChromeScene::RunConfigManager),
            ("header-widgets", ChromeScene::HeaderWidgets),
            ("header-narrow", ChromeScene::HeaderNarrow),
            ("header-overflow-menu", ChromeScene::HeaderOverflowMenu),
            ("header-project-menu", ChromeScene::HeaderProjectMenu),
            ("header-running", ChromeScene::HeaderRunning),
            ("welcome", ChromeScene::Welcome),
            ("welcome-search", ChromeScene::WelcomeSearch),
            ("welcome-empty", ChromeScene::WelcomeEmpty),
            ("docks-three-sides", ChromeScene::DocksThreeSides),
            ("stripe-move-menu", ChromeScene::StripeMoveMenu),
            ("dock-maximized", ChromeScene::DockMaximized),
        ] {
            assert_eq!(find(name).unwrap().steps, &[Step::Chrome(kind)]);
        }
    }

    #[test]
    fn perf_refactor_is_registered() {
        let scene = find("perf-refactor").unwrap();
        assert_eq!(scene.steps, &[Step::ShowShell]);
        assert!(scene.tree_required);
        assert!(!scene.tooltip_required);
    }

    #[test]
    fn perf_problems_tree_is_registered() {
        let scene = find("perf-problems-tree").unwrap();
        assert_eq!(scene.steps, &[Step::ShowShell, Step::MainTree]);
        assert!(scene.tree_required);
    }

    #[test]
    fn the_gutter_breakpoint_kinds_scene_is_registered() {
        let scene = find("gutter-breakpoint-kinds").unwrap();
        assert_eq!(
            scene.steps,
            &[
                Step::ShowShell,
                Step::Breakpoints(BreakpointScene::GutterKinds)
            ]
        );
    }

    #[test]
    fn the_breakpoint_popover_scenes_are_registered() {
        for (name, kind) in [
            ("breakpoint-popover", BreakpointScene::Popover),
            (
                "breakpoint-popover-logpoint",
                BreakpointScene::PopoverLogpoint,
            ),
            ("breakpoint-popover-telex", BreakpointScene::PopoverTelex),
            (
                "breakpoint-popover-unsupported",
                BreakpointScene::PopoverUnsupported,
            ),
        ] {
            let scene = find(name).expect(name);
            assert_eq!(scene.steps, &[Step::ShowShell, Step::Breakpoints(kind)]);
        }
    }
    #[test]
    fn the_json_scenes_are_registered() {
        for (name, kind) in [
            ("json-diagnostics", JsonScene::Diagnostics),
            ("json-strict-comment", JsonScene::StrictComment),
            ("jsonc-comments", JsonScene::JsoncComments),
            ("json5-highlight", JsonScene::Json5Highlight),
            ("json-schema-offline", JsonScene::Offline),
        ] {
            assert_eq!(
                find(name).unwrap().steps,
                &[Step::ShowShell, Step::Json(kind)]
            );
        }
    }

    #[test]
    fn perf_json_validate_is_registered() {
        assert_eq!(
            find("perf-json-validate").unwrap().steps,
            &[Step::ShowShell]
        );
    }

    #[test]
    fn the_json_mapping_scenes_are_registered() {
        for (name, kind) in [
            ("json-schema-mapped", JsonScene::SchemaMapped),
            ("json-settings-schema", JsonScene::SettingsSchema),
        ] {
            assert_eq!(
                find(name).unwrap().steps,
                &[Step::ShowShell, Step::Json(kind)]
            );
        }
    }

    #[test]
    fn the_json_completion_and_hover_scenes_are_registered() {
        for (name, kind) in [
            ("json-completion-keys", JsonScene::CompletionKeys),
            ("json-completion-values", JsonScene::CompletionValues),
            ("json-hover", JsonScene::Hover),
        ] {
            assert_eq!(
                find(name).unwrap().steps,
                &[Step::ShowShell, Step::Json(kind)]
            );
        }
    }

    #[test]
    fn the_breakpoints_list_scenes_are_registered() {
        for (name, kind) in [
            ("debug-breakpoints-list", BreakpointScene::List),
            ("debug-breakpoints-empty", BreakpointScene::ListEmpty),
        ] {
            assert_eq!(
                find(name).unwrap().steps,
                &[Step::ShowShell, Step::Breakpoints(kind)]
            );
        }
    }

    #[test]
    fn perf_debug_breakpoints_is_registered() {
        let scene = find("perf-debug-breakpoints").unwrap();
        assert_eq!(scene.steps, &[Step::ShowShell]);
        assert!(!scene.tree_required);
    }

    #[test]
    fn the_exception_breakpoints_scene_is_registered() {
        let scene = find("debug-breakpoints-exceptions").unwrap();
        assert_eq!(
            scene.steps,
            &[
                Step::ShowShell,
                Step::Breakpoints(BreakpointScene::ListExceptions)
            ]
        );
    }

    fn arranges_a_tree(scene: &Scene) -> bool {
        scene
            .steps
            .iter()
            .any(|step| matches!(step, Step::MainTree | Step::StressTree | Step::LongNameTree))
    }

    #[test]
    fn every_capture_scene_that_waits_on_the_tree_arranges_it() {
        // Perf scenes are driven by the perf driver, which owns their readiness.
        for scene in SCENES
            .iter()
            .filter(|scene| scene.tree_required && !scene.name.starts_with("perf-"))
        {
            assert!(
                arranges_a_tree(scene),
                "{} waits on the Project tree without arranging it",
                scene.name
            );
        }
    }

    #[test]
    fn breakpoint_and_json_scenes_open_their_own_project_and_never_wait_on_the_main_tree() {
        // These scenes switch to a fixture project, so the ts-sample tree arrangement
        // would target a tree they replace; their readiness must not depend on it.
        let lane: Vec<_> = SCENES
            .iter()
            .filter(|scene| {
                scene
                    .steps
                    .iter()
                    .any(|step| matches!(step, Step::Breakpoints(_) | Step::Json(_)))
            })
            .collect();
        assert_eq!(lane.len(), 18);
        for scene in lane {
            assert!(!scene.tree_required, "{}", scene.name);
            assert!(!arranges_a_tree(scene), "{}", scene.name);
        }
    }

    #[test]
    fn the_console_scenes_are_registered() {
        for name in [
            "debug-console",
            "debug-console-repl",
            "debug-console-multiline",
            "debug-console-telex",
            "debug-console-completion",
            "debug-console-running",
        ] {
            let scene = find(name).expect(name);
            assert!(
                matches!(scene.steps, [Step::ShowShell, Step::Debug(_)]),
                "{name}"
            );
            assert!(!scene.tree_required && !scene.tooltip_required, "{name}");
        }
    }

    #[test]
    fn the_attach_scenes_are_registered() {
        let names = [
            "debug-attach-picker",
            "debug-attach-picker-telex",
            "debug-attach-picker-empty",
            "debug-attached",
        ];
        for name in names {
            let scene = find(name).expect(name);
            assert!(
                matches!(scene.steps, [Step::ShowShell, Step::Debug(_)]),
                "{name}"
            );
            assert!(!scene.tree_required && !scene.tooltip_required, "{name}");
        }
    }

    #[test]
    fn the_terminal_debugger_offer_scene_arranges_the_main_tree() {
        let scene = find("terminal-debugger-offer").expect("terminal debugger offer scene");
        assert!(scene.tree_required && !scene.tooltip_required);
        assert!(matches!(scene.steps, [Step::ShowShell, Step::MainTree, _]));
    }

    #[test]
    fn perf_agent_chat_is_registered() {
        let scene = find("perf-agent-chat").expect("Agent Chat perf scene");
        assert_eq!(scene.steps, &[Step::ShowShell, Step::MainTree]);
        assert!(scene.tree_required && !scene.tooltip_required);
    }

    #[test]
    fn perf_debug_console_is_registered() {
        let scene = find("perf-debug-console").expect("console perf scene");
        assert_eq!(scene.steps, &[Step::ShowShell]);
        assert!(!scene.tree_required && !scene.tooltip_required);
    }

    #[test]
    fn perf_debug_attach_picker_is_registered() {
        let scene = find("perf-debug-attach-picker").expect("attach picker perf scene");
        assert_eq!(scene.steps, &[Step::ShowShell]);
        assert!(!scene.tree_required && !scene.tooltip_required);
    }

    #[test]
    fn the_inlay_scenes_are_registered() {
        for (name, kind) in [
            ("inlay-hints", InsightScene::Hints),
            ("inlay-hints-defaults", InsightScene::HintsDefaults),
            ("inlay-hints-telex", InsightScene::HintsTelex),
        ] {
            let scene = find(name).expect(name);
            assert_eq!(
                scene.steps,
                &[Step::ShowShell, Step::MainTree, Step::Insight(kind)]
            );
            assert!(scene.tree_required && !scene.tooltip_required, "{name}");
        }
    }

    #[test]
    fn the_type_info_scenes_are_registered() {
        for (name, kind) in [
            ("type-info", InsightScene::TypeInfo),
            ("type-info-selection", InsightScene::TypeInfoSelection),
            ("type-info-empty", InsightScene::TypeInfoEmpty),
        ] {
            let scene = find(name).expect(name);
            assert_eq!(
                scene.steps,
                &[Step::ShowShell, Step::MainTree, Step::Insight(kind)]
            );
            assert!(scene.tree_required && !scene.tooltip_required, "{name}");
        }
    }

    #[test]
    fn the_quick_definition_scenes_are_registered() {
        for (name, kind) in [
            ("quick-definition", InsightScene::QuickDefinition),
            ("quick-definition-multi", InsightScene::QuickDefinitionMulti),
            ("quick-definition-empty", InsightScene::QuickDefinitionEmpty),
        ] {
            let scene = find(name).expect(name);
            assert_eq!(
                scene.steps,
                &[Step::ShowShell, Step::MainTree, Step::Insight(kind)]
            );
            assert!(scene.tree_required && !scene.tooltip_required, "{name}");
        }
    }

    #[test]
    fn perf_inlay_is_registered() {
        let scene = find("perf-inlay").expect("inlay hints perf scene");
        assert_eq!(scene.steps, &[Step::ShowShell]);
        assert!(!scene.tree_required && !scene.tooltip_required);
    }

    #[test]
    fn view_scenes_are_registered_with_steps() {
        for (name, kind) in [
            ("regions-folded", ViewScene::RegionsFolded),
            ("regions-unfolded", ViewScene::RegionsUnfolded),
            ("indent-guides", ViewScene::IndentGuides),
            ("split-right", ViewScene::SplitRight),
            ("split-down", ViewScene::SplitDown),
            ("column-block", ViewScene::ColumnBlock),
            ("column-block-telex", ViewScene::ColumnBlockTelex),
            ("soft-wrap", ViewScene::SoftWrap),
            ("soft-wrap-markdown", ViewScene::SoftWrapMarkdown),
            ("sticky-lines", ViewScene::StickyLines),
        ] {
            let scene = find(name).expect(name);
            assert_eq!(scene.steps.last(), Some(&Step::View(kind)), "{name}");
        }
        for scene in SCENES
            .iter()
            .filter(|scene| scene.steps.iter().any(|step| matches!(step, Step::View(_))))
        {
            assert!(
                matches!(
                    scene.steps,
                    [
                        Step::ShowShell,
                        Step::MainTree,
                        Step::FocusEditor,
                        Step::View(_)
                    ]
                ),
                "{}",
                scene.name
            );
            assert!(
                scene.tree_required && !scene.tooltip_required,
                "{}",
                scene.name
            );
        }
    }

    #[test]
    fn perf_editor_view_is_registered() {
        let scene = find("perf-editor-view").expect("editor view perf scene");
        assert_eq!(scene.steps, &[Step::ShowShell]);
        assert!(!scene.tree_required && !scene.tooltip_required);
    }

    #[test]
    fn perf_history_is_registered() {
        let scene = find("perf-history").unwrap();
        assert_eq!(scene.steps, &[Step::ShowShell]);
        assert!(!scene.tree_required);
    }

    #[test]
    fn assist_scenes_are_registered_with_steps() {
        use crate::state::refactor_scenes::RefactorScene;

        for (name, kind) in [
            ("word-expansion-carets", AssistScene::WordExpansion),
            ("paste-history", AssistScene::History),
            ("paste-history-multi", AssistScene::HistoryMulti),
            ("paste-history-telex", AssistScene::HistoryTelex),
            ("paste-history-empty", AssistScene::HistoryEmpty),
            ("paste-history-no-match", AssistScene::HistoryNoMatch),
            ("move-symbol-chooser", AssistScene::Chooser),
            ("move-symbol-chooser-telex", AssistScene::ChooserTelex),
            ("move-symbol-conflict", AssistScene::ChooserConflict),
            ("move-symbol-new-file", AssistScene::ChooserNewFile),
        ] {
            let scene = find(name).unwrap_or_else(|_| panic!("missing scene {name}"));
            assert!(scene.tree_required && !scene.tooltip_required, "{name}");
            assert_eq!(
                scene.steps,
                &[
                    Step::ShowShell,
                    Step::MainTree,
                    Step::FocusEditor,
                    Step::Assist(kind)
                ],
                "{name}"
            );
        }
        let entry = find("refactor-this-move").unwrap();
        assert_eq!(
            entry.steps,
            &[
                Step::ShowShell,
                Step::Refactor(RefactorScene::RefactorThisMove)
            ]
        );
        let preview = find("refactor-preview-move").unwrap();
        assert!(preview.tree_required);
        assert_eq!(
            preview.steps,
            &[
                Step::ShowShell,
                Step::MainTree,
                Step::Refactor(RefactorScene::PreviewMove)
            ]
        );
    }

    #[test]
    fn perf_edit_assist_is_registered() {
        let scene = find("perf-edit-assist").expect("edit assist perf scene");
        assert_eq!(scene.steps, &[Step::ShowShell]);
        assert!(!scene.tree_required && !scene.tooltip_required);
    }

    #[test]
    fn analysis_scenes_are_registered_with_the_tree() {
        let expected = [
            ("highlight-level-menu", AnalysisScene::LevelMenu),
            ("highlight-syntax-only", AnalysisScene::SyntaxOnly),
            ("highlight-none", AnalysisScene::LevelNone),
            ("power-save-on", AnalysisScene::PowerSave),
            (
                "project-errors-refresh",
                AnalysisScene::ProjectErrorsRefresh,
            ),
            ("server-memory-status", AnalysisScene::MemoryStatus),
            ("server-memory-warning", AnalysisScene::MemoryWarning),
            ("server-memory-menu", AnalysisScene::ServerMenu),
            ("server-out-of-memory", AnalysisScene::OutOfMemory),
            ("server-out-of-memory-menu", AnalysisScene::OutOfMemoryMenu),
            (
                "server-out-of-memory-largest",
                AnalysisScene::OutOfMemoryLargest,
            ),
            ("settings-typescript-server", AnalysisScene::ServerSettings),
            (
                "settings-typescript-server-auto",
                AnalysisScene::ServerSettingsAuto,
            ),
            ("settings-memory-telex", AnalysisScene::ServerSettingsTelex),
            ("settings-code-style", AnalysisScene::CodeStyle),
            ("settings-code-style-unread", AnalysisScene::CodeStyleUnread),
        ];
        let registered: Vec<_> = SCENES
            .iter()
            .filter(|scene| {
                scene
                    .steps
                    .iter()
                    .any(|step| matches!(step, Step::Analysis(_)))
            })
            .collect();
        assert_eq!(registered.len(), expected.len());
        for (scene, (name, kind)) in registered.into_iter().zip(expected) {
            assert_eq!(scene.name, name);
            assert!(scene.tree_required);
            assert_eq!(
                scene.steps,
                &[Step::ShowShell, Step::MainTree, Step::Analysis(kind)]
            );
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AnalysisScene {
    LevelMenu,
    SyntaxOnly,
    LevelNone,
    PowerSave,
    ProjectErrorsRefresh,
    MemoryStatus,
    MemoryWarning,
    ServerMenu,
    OutOfMemory,
    OutOfMemoryMenu,
    OutOfMemoryLargest,
    ServerSettings,
    ServerSettingsAuto,
    ServerSettingsTelex,
    CodeStyle,
    CodeStyleUnread,
}

#[cfg(test)]
#[test]
fn log_scenes_are_registered_with_steps() {
    for (name, kind) in [
        ("git-log", GitScene::Log),
        ("git-revision-diff", GitScene::RevisionDiff),
    ] {
        let scene = find(name).unwrap();
        assert!(!scene.tree_required);
        assert!(matches!(scene.steps, [Step::ShowShell, Step::Git(actual)] if *actual == kind));
    }
}

#[cfg(test)]
#[test]
fn log_filter_scenes_are_registered() {
    for (name, kind) in [
        ("git-log-filtered", GitScene::LogFiltered),
        ("git-log-filter-telex", GitScene::LogFilterTelex),
        ("git-log-empty", GitScene::LogEmpty),
    ] {
        let scene = find(name).unwrap();
        assert!(!scene.tree_required);
        assert!(matches!(scene.steps, [Step::ShowShell, Step::Git(actual)] if *actual == kind));
    }
}

#[cfg(test)]
#[test]
fn perf_git_log_is_registered() {
    let scene = find("perf-git-log").unwrap();
    assert!(!scene.tree_required);
    assert!(!scene.tooltip_required);
    assert!(matches!(scene.steps, [Step::ShowShell]));
}

#[cfg(test)]
#[test]
fn history_scenes_are_registered() {
    for (name, kind) in [
        ("git-history-file", GitScene::HistoryFile),
        ("git-history-selection", GitScene::HistorySelection),
        ("git-editor-menu-git", GitScene::EditorMenuGit),
        ("git-tree-menu-git", GitScene::TreeMenuGit),
    ] {
        let scene = find(name).unwrap();
        assert!(!scene.tooltip_required);
        if kind == GitScene::TreeMenuGit {
            assert!(scene.tree_required);
            assert!(
                matches!(scene.steps, [Step::ShowShell, Step::MainTree, Step::Git(actual)] if *actual == kind)
            );
        } else {
            assert!(!scene.tree_required);
            assert!(matches!(scene.steps, [Step::ShowShell, Step::Git(actual)] if *actual == kind));
        }
    }
}

#[cfg(test)]
#[test]
fn stash_scenes_are_registered() {
    for (name, kind) in [
        ("git-stash-list", GitScene::StashList),
        ("git-stash-dialog", GitScene::StashDialog),
        ("git-stash-drop-confirm", GitScene::StashDropConfirm),
    ] {
        let scene = find(name).unwrap();
        assert!(!scene.tree_required);
        assert!(!scene.tooltip_required);
        assert!(matches!(scene.steps, [Step::ShowShell, Step::Git(actual)] if *actual == kind));
    }
}

#[cfg(test)]
#[test]
fn annotate_scenes_are_registered() {
    for (name, kind) in [
        ("git-annotate", GitScene::Annotate),
        ("git-annotate-hover", GitScene::AnnotateHover),
    ] {
        let scene = find(name).unwrap();
        assert!(!scene.tree_required);
        assert!(!scene.tooltip_required);
        assert!(matches!(scene.steps, [Step::ShowShell, Step::Git(actual)] if *actual == kind));
    }
}

#[cfg(test)]
#[test]
fn inline_author_scenes_are_registered() {
    for (name, kind) in [
        ("git-inline-author", GitScene::InlineAuthor),
        ("settings-version-control", GitScene::VersionControlSettings),
    ] {
        let scene = find(name).unwrap();
        assert!(!scene.tree_required);
        assert!(!scene.tooltip_required);
        assert!(matches!(scene.steps, [Step::ShowShell, Step::Git(actual)] if *actual == kind));
    }
}

#[cfg(test)]
#[test]
fn vcs_operations_scenes_are_registered() {
    for (name, kind) in [
        ("git-vcs-operations", GitScene::VcsOperations),
        (
            "git-vcs-operations-filtered",
            GitScene::VcsOperationsFiltered,
        ),
    ] {
        let scene = find(name).unwrap();
        assert!(!scene.tree_required);
        assert!(!scene.tooltip_required);
        assert_eq!(scene.steps, &[Step::ShowShell, Step::Git(kind)]);
        assert_eq!(names().iter().filter(|&&entry| entry == name).count(), 1);
    }
}

#[cfg(test)]
#[test]
fn perf_inline_values_is_registered() {
    let scene = find("perf-inline-values").unwrap();
    assert!(!scene.tree_required && !scene.tooltip_required);
    assert_eq!(scene.steps, &[Step::ShowShell]);
}

#[cfg(test)]
#[test]
fn perf_coverage_is_registered() {
    let scene = find("perf-coverage").unwrap();
    assert!(!scene.tree_required && !scene.tooltip_required);
    assert_eq!(scene.steps, &[Step::ShowShell]);
}

#[cfg(test)]
#[test]
fn test_debug_scenes_are_registered() {
    let names = [
        "debug-inline-values",
        "settings-debugger",
        "settings-debugger-small",
        "run-config-javascript-debug",
        "debug-browser-paused",
        "debug-browser-not-found",
        "tests-mocha-stack",
        "tests-playwright-projects",
        "editor-coverage-gutter",
        "coverage-window",
        "coverage-window-empty",
        "run-config-javascript-debug-telex",
    ];
    use super::test_debug_scenes::TestDebugScene;
    let kinds = TestDebugScene::ALL
        .into_iter()
        .flat_map(|kind| {
            [
                Some(kind),
                (kind == TestDebugScene::SettingsDebugger).then_some(kind),
            ]
        })
        .flatten();
    for (name, kind) in names.into_iter().zip(kinds) {
        let scene = find(name).unwrap();
        assert!(!scene.tree_required && !scene.tooltip_required, "{name}");
        assert_eq!(
            scene.steps,
            &[Step::ShowShell, Step::TestDebug(kind)],
            "{name}"
        );
    }
    let count = SCENES
        .iter()
        .filter(|scene| matches!(scene.steps, [Step::ShowShell, Step::TestDebug(_)]))
        .count();
    assert_eq!(count, 12);
    let all = self::names();
    assert_eq!(
        all.len(),
        all.iter()
            .copied()
            .collect::<std::collections::HashSet<_>>()
            .len()
    );
    let start = all
        .iter()
        .position(|&name| name == "perf-inline-values")
        .unwrap();
    assert_eq!(
        &all[start..start + 2],
        &["perf-inline-values", "perf-coverage"]
    );
    assert_eq!(&all[start + 2..start + 2 + names.len()], &names);
    assert_eq!(all[start + 2 + names.len()], "bookmarks-gutter");
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NavWorkbenchScene {
    BookmarksGutter,
    BookmarksMnemonicPicker,
    BookmarksPopup,
    BookmarksWindow,
    BookmarksWindowEmpty,
    BookmarksDescriptionTelex,
    TodoWindow,
    TodoCurrentFile,
    TodoEmpty,
    TodoPowerSave,
    TodoSettings,
    TodoSettingsTelex,
    TodoSettingsInvalid,
    NavigationBar,
    NavigationBarDropdown,
    NavigationBarFilterTelex,
    NavigationBarFocused,
    ScratchLanguagePicker,
    ScratchLanguagePickerTelex,
    ScratchEditor,
    ScratchesTree,
    CodeVision,
    CodeVisionSoftWrap,
    CodeVisionUsages,
    CodeVisionImplementations,
    CodeVisionSettings,
    ViewDistractionFree,
    ViewPresentation,
    QuickSwitch,
    QuickSwitchTheme,
    QuickSwitchLook,
    QuickSwitchFilterTelex,
    ViewZen,
    QuickSwitchViewMode,
    QuickSwitchKeymap,
}

#[cfg(test)]
#[test]
fn perf_todo_tree_is_registered() {
    let scene = find("perf-todo-tree").unwrap();
    assert!(scene.tree_required);
    assert!(!scene.tooltip_required);
    assert_eq!(scene.steps, &[Step::ShowShell, Step::MainTree]);
}
