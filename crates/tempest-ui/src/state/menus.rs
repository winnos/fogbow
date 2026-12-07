//! Native menu structure. Labels and availability of application actions remain
//! in the action table; only operating-system facilities have labels here.
use super::actions::{ActionContext, ActionId};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SystemItem {
    Services,
    AutoFill,
    Dictation,
    Emoji,
    Hide,
    HideOthers,
    ShowAll,
    FullScreen,
    Minimize,
    Zoom,
}
impl SystemItem {
    /// AppKit inserts these rows into the named Edit and View menus.
    pub fn automatic(self) -> bool {
        matches!(
            self,
            Self::AutoFill | Self::Dictation | Self::Emoji | Self::FullScreen
        )
    }
    pub fn title(self) -> &'static str {
        match self {
            Self::Services => "Services",
            Self::AutoFill => "AutoFill",
            Self::Dictation => "Start Dictation…",
            Self::Emoji => "Emoji & Symbols",
            Self::Hide => "Hide Tempest",
            Self::HideOthers => "Hide Others",
            Self::ShowAll => "Show All",
            Self::FullScreen => "Enter Full Screen",
            Self::Minimize => "Minimize",
            Self::Zoom => "Zoom",
        }
    }
}

#[derive(Debug)]
pub enum Row {
    Action(ActionId),
    System(SystemItem),
    Separator,
    Submenu {
        title: Heading,
        rows: &'static [Row],
    },
}
#[derive(Clone, Copy, Debug)]
pub enum Heading {
    Action(ActionId),
    ToolWindows,
}
impl Heading {
    pub fn title(self) -> &'static str {
        match self {
            Self::Action(id) => id.spec().context_title.unwrap_or(id.spec().title),
            Self::ToolWindows => "Tool Windows",
        }
    }
    pub fn enabled(self, context: &ActionContext) -> bool {
        match self {
            Self::Action(id) => id.spec().enabled(context, true),
            Self::ToolWindows => !context.dialog_open,
        }
    }
}
#[derive(Debug)]
pub struct Menu {
    pub title: &'static str,
    pub rows: &'static [Row],
}

use ActionId::*;
use Row::{Action as A, Separator as S, Submenu, System};
pub const MENUS: &[Menu] = &[
    Menu {
        title: "Tempest",
        rows: &[
            A(About),
            S,
            A(Settings),
            S,
            System(SystemItem::Services),
            S,
            System(SystemItem::Hide),
            System(SystemItem::HideOthers),
            System(SystemItem::ShowAll),
            S,
            A(Quit),
        ],
    },
    Menu {
        title: "File",
        rows: &[
            A(NewFile),
            A(NewScratchFile),
            A(OpenFolder),
            Submenu {
                title: Heading::Action(OpenRecent),
                rows: &[],
            },
            S,
            A(Save),
            A(SaveAll),
            S,
            A(CloseTab),
            A(CloseWindow),
            A(CloseProject),
            S,
            A(TogglePowerSave),
        ],
    },
    Menu {
        title: "Edit",
        rows: &[
            A(Undo),
            A(Redo),
            S,
            A(Cut),
            A(Copy),
            A(Paste),
            A(PasteFromHistory),
            A(PasteSimple),
            A(SelectAll),
            A(ColumnSelectionMode),
            S,
            Submenu {
                title: Heading::Action(Find),
                rows: &[
                    A(Find),
                    A(FindNext),
                    A(Replace),
                    A(FindInFiles),
                    A(ReplaceInFiles),
                    A(FindUsages),
                ],
            },
            A(ToggleComment),
            System(SystemItem::AutoFill),
            System(SystemItem::Dictation),
            System(SystemItem::Emoji),
            S,
            A(FixAllEslintProblems),
            A(ReformatCode),
            A(OptimizeImports),
            A(SurroundWith),
            A(Generate),
        ],
    },
    Menu {
        title: "View",
        rows: &[
            Submenu {
                title: Heading::ToolWindows,
                rows: &[
                    A(Project),
                    A(Structure),
                    A(Git),
                    A(Problems),
                    A(Terminal),
                    A(Run),
                    A(Debug),
                    A(HideToolWindow),
                    A(NpmScripts),
                    A(Services),
                    A(FindToolWindow),
                    A(CallHierarchyWindow),
                    A(Bookmarks),
                    A(TodoWindow),
                    A(AgentChat),
                ],
            },
            S,
            A(CommandPalette),
            A(ZoomIn),
            A(ZoomOut),
            A(ActualSize),
            A(ToggleSoftWrap),
            A(ToggleNavigationBar),
            A(ToggleDistractionFree),
            A(ToggleZen),
            A(TogglePresentation),
            A(QuickSwitch),
            S,
            System(SystemItem::FullScreen),
        ],
    },
    Menu {
        title: "Navigate",
        rows: &[
            A(Back),
            A(Forward),
            S,
            A(GoToDefinition),
            A(GoToTypeDefinition),
            A(GoToImplementation),
            S,
            A(GoToFile),
            A(GoToLine),
            A(FileStructure),
            A(GoToSymbol),
            A(RecentFiles),
            A(NextProblem),
            A(PreviousProblem),
            A(SearchEverywhere),
            A(ShowCallHierarchy),
            A(RecentLocations),
        ],
    },
    Menu {
        title: "Refactor",
        rows: &[
            A(RefactorThis),
            A(RenameSymbol),
            S,
            A(ExtractVariable),
            A(ExtractConstant),
            A(ExtractFunction),
            A(ExtractTypeAlias),
            A(ExtractInterface),
            A(InlineSymbol),
            A(ConvertExport),
            A(ConvertParametersToObject),
            A(MoveSymbol),
            A(IntroduceField),
            A(ChangeSignature),
            A(SafeDelete),
            A(ExtractComponent),
            A(ConvertToFunctionComponent),
            A(ConvertToClassComponent),
        ],
    },
    Menu {
        title: "Run",
        rows: &[
            A(RunSelected),
            A(Stop),
            A(Rerun),
            S,
            A(EditConfigurations),
            A(SaveConfiguration),
            S,
            A(OpenInBrowser),
            A(DebugInBrowser),
        ],
    },
    Menu {
        title: "Window",
        rows: &[System(SystemItem::Minimize), System(SystemItem::Zoom)],
    },
    Menu {
        title: "Help",
        rows: &[A(KeyboardShortcuts)],
    },
];

#[cfg(test)]
mod tests {
    use super::*;
    fn visit(rows: &[Row], f: &mut impl FnMut(&Row)) {
        for row in rows {
            f(row);
            if let Submenu { rows, .. } = row {
                visit(rows, f);
            }
        }
    }
    #[test]
    fn menu_model_has_the_nine_menus_in_order() {
        assert_eq!(
            MENUS.iter().map(|m| m.title).collect::<Vec<_>>(),
            [
                "Tempest", "File", "Edit", "View", "Navigate", "Refactor", "Run", "Window", "Help"
            ]
        );
        assert!(matches!(
            MENUS[1].rows[..5],
            [
                A(NewFile),
                A(NewScratchFile),
                A(OpenFolder),
                Submenu {
                    title: Heading::Action(OpenRecent),
                    ..
                },
                S,
            ]
        ));
        assert!(matches!(MENUS[2].rows[6], A(PasteFromHistory)));
        assert!(matches!(MENUS[2].rows[7], A(PasteSimple)));
        assert!(matches!(MENUS[2].rows[9], A(ColumnSelectionMode)));
        assert!(matches!(
            MENUS[2].rows[11],
            Submenu {
                title: Heading::Action(Find),
                ..
            }
        ));
        assert!(matches!(
            MENUS[3].rows[0],
            Submenu {
                title: Heading::ToolWindows,
                ..
            }
        ));
        assert!(matches!(MENUS[0].rows[1], S));
        assert!(matches!(MENUS[4].rows[2], S));
        for item in [
            SystemItem::AutoFill,
            SystemItem::Dictation,
            SystemItem::Emoji,
            SystemItem::FullScreen,
        ] {
            assert!(item.automatic());
        }
        assert!(!SystemItem::Minimize.automatic());
    }
    #[test]
    fn every_menu_row_is_an_action_or_a_system_item() {
        let mut actions = Vec::new();
        for menu in MENUS {
            visit(menu.rows, &mut |row| match row {
                A(id) => {
                    assert_eq!(id.spec().id, *id);
                    actions.push(*id);
                }
                System(item) => assert!(!item.title().is_empty()),
                Submenu { title, .. } => assert!(!title.title().is_empty()),
                S => (),
            });
        }
        assert_eq!(
            actions,
            [
                About,
                Settings,
                Quit,
                NewFile,
                NewScratchFile,
                OpenFolder,
                Save,
                SaveAll,
                CloseTab,
                CloseWindow,
                CloseProject,
                TogglePowerSave,
                Undo,
                Redo,
                Cut,
                Copy,
                Paste,
                PasteFromHistory,
                PasteSimple,
                SelectAll,
                ColumnSelectionMode,
                Find,
                FindNext,
                Replace,
                FindInFiles,
                ReplaceInFiles,
                FindUsages,
                ToggleComment,
                FixAllEslintProblems,
                ReformatCode,
                OptimizeImports,
                SurroundWith,
                Generate,
                Project,
                Structure,
                Git,
                Problems,
                Terminal,
                Run,
                Debug,
                HideToolWindow,
                NpmScripts,
                Services,
                FindToolWindow,
                CallHierarchyWindow,
                Bookmarks,
                TodoWindow,
                AgentChat,
                CommandPalette,
                ZoomIn,
                ZoomOut,
                ActualSize,
                ToggleSoftWrap,
                ToggleNavigationBar,
                ToggleDistractionFree,
                ToggleZen,
                TogglePresentation,
                QuickSwitch,
                Back,
                Forward,
                GoToDefinition,
                GoToTypeDefinition,
                GoToImplementation,
                GoToFile,
                GoToLine,
                FileStructure,
                GoToSymbol,
                RecentFiles,
                NextProblem,
                PreviousProblem,
                SearchEverywhere,
                ShowCallHierarchy,
                RecentLocations,
                RefactorThis,
                RenameSymbol,
                ExtractVariable,
                ExtractConstant,
                ExtractFunction,
                ExtractTypeAlias,
                ExtractInterface,
                InlineSymbol,
                ConvertExport,
                ConvertParametersToObject,
                MoveSymbol,
                IntroduceField,
                ChangeSignature,
                SafeDelete,
                ExtractComponent,
                ConvertToFunctionComponent,
                ConvertToClassComponent,
                RunSelected,
                Stop,
                Rerun,
                EditConfigurations,
                SaveConfiguration,
                OpenInBrowser,
                DebugInBrowser,
                KeyboardShortcuts
            ]
        );
        assert!(actions.contains(&Quit));
        assert!(actions.contains(&GoToDefinition));
    }
    #[test]
    fn future_rows_are_disabled_and_keep_their_shortcuts_without_native_tooltips() {
        for menu in MENUS {
            visit(menu.rows, &mut |row| {
                if let A(id) = row {
                    if !id.spec().is_built() {
                        assert!(!id.spec().enabled(&ActionContext::default(), true));
                    }
                }
            });
        }
        assert_eq!(NewFile.spec().shortcut.unwrap().text(), "⌘N");
        assert_eq!(NewScratchFile.spec().shortcut.unwrap().text(), "⇧⌘N");
        assert_eq!(Terminal.spec().shortcut.unwrap().text(), "⌥F12");
        assert!(!Heading::Action(Find).enabled(&ActionContext::default()));
        assert!(Heading::Action(OpenRecent).enabled(&ActionContext::default()));
    }
    #[test]
    fn menu_enabled_state_follows_the_action_context() {
        let mut c = ActionContext::default();
        assert!(!Undo.spec().enabled(&c, true));
        c.has_active_tab = true;
        c.can_undo = true;
        assert!(Undo.spec().enabled(&c, true));
        c.read_only = true;
        assert!(!Undo.spec().enabled(&c, true));
        c.read_only = false;
        assert!(!Undo.spec().enabled(&c, false));
        c.dialog_open = true;
        for menu in MENUS {
            visit(menu.rows, &mut |row| match row {
                A(id) => assert!(!id.spec().enabled(&c, true)),
                Submenu { title, .. } => assert!(!title.enabled(&c)),
                _ => (),
            });
        }
    }

    #[test]
    fn refactor_menu_families_follow_fresh_cache_or_coarse_availability() {
        use crate::state::refactor_menu::Family;

        let menu = MENUS.iter().find(|menu| menu.title == "Refactor").unwrap();
        let ids: Vec<_> = menu
            .rows
            .iter()
            .filter_map(|row| match row {
                A(id) => Some(*id),
                _ => None,
            })
            .collect();
        assert_eq!(
            ids,
            [RefactorThis, RenameSymbol]
                .into_iter()
                .chain(Family::ALL.map(Family::id))
                .chain([IntroduceField])
                .chain([ChangeSignature])
                .chain([SafeDelete])
                .chain([ExtractComponent])
                .chain([ConvertToFunctionComponent])
                .chain([ConvertToClassComponent])
                .collect::<Vec<_>>()
        );

        let mut context = ActionContext {
            has_active_tab: true,
            editor_focused: true,
            document_writable: true,
            server_ready: true,
            can_code_action: true,
            can_rename_symbol: true,
            script_document: true,
            ..Default::default()
        };
        assert!(ids.iter().all(|id| id.spec().enabled(&context, true)));
        context.refactor_families = Some(Family::Function.bit() | Family::Export.bit());
        assert_eq!(
            ids.into_iter()
                .filter(|id| id.spec().enabled(&context, true))
                .collect::<Vec<_>>(),
            [
                RefactorThis,
                RenameSymbol,
                ExtractFunction,
                ConvertExport,
                IntroduceField,
                ChangeSignature,
                SafeDelete,
                ExtractComponent,
                ConvertToFunctionComponent,
                ConvertToClassComponent,
            ],
        );
    }

    #[test]
    fn file_menu_ends_with_power_save_mode() {
        assert!(matches!(
            MENUS[1].rows,
            [.., A(CloseProject), S, A(ActionId::TogglePowerSave)]
        ));
    }
}
