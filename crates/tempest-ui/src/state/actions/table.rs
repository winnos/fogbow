// One declaration supplies both toolkit-independent records and toolkit actions.
macro_rules! action_table {
    ($consumer:ident) => {
        $consumer! {
            About, "About Tempest", None, None, 1, Some(always), true;
            Settings, "Settings…", None, key(",", CMD), 2, None, true;
            Quit, "Quit Tempest", None, key("q", CMD), 1, Some(always), true;
            NewFile, "New File", Some("File…"), key("n", CMD), 2, None, true;
            OpenFolder, "Open Folder…", None, key("o", CMD), 2, None, true;
            OpenRecent, "Open Recent", None, None, 2, None, true;
            Save, "Save", None, key("s", CMD), 1, Some(writable), true;
            SaveAll, "Save All", None, key("s", ALT | CMD), 1, Some(dirty), true;
            CloseTab, "Close Tab", Some("Close"), key("w", CMD), 1, Some(active), true;
            CloseWindow, "Close Window", None, key("w", SHIFT | CMD), 1, Some(always), true;
            Undo, "Undo", None, key("z", CMD), 1, Some(undo), true;
            Redo, "Redo", None, key("z", SHIFT | CMD), 1, Some(redo), true;
            Cut, "Cut", None, key("x", CMD), 1, Some(cut), true;
            Copy, "Copy", None, key("c", CMD), 1, Some(selected), true;
            Paste, "Paste", None, key("v", CMD), 1, Some(writable), true;
            SelectAll, "Select All", None, key("a", CMD), 1, Some(active), true;
            Find, "Find…", Some("Find"), key("f", CMD), 2, None, true;
            FindNext, "Find Next", None, key("g", CMD), 2, None, true;
            Replace, "Replace…", None, key("f", ALT | CMD), 2, None, true;
            ToggleComment, "Toggle Comment", None, key("/", CMD), 2, None, true;
            Project, "Project", None, key("1", CMD), 1, Some(always), true;
            Structure, "Structure", None, key("7", CMD), 4, None, true;
            Git, "Git", None, key("9", CMD), 4, None, true;
            Problems, "Problems", None, key("6", CMD), 3, None, true;
            Terminal, "Terminal", None, key("f12", ALT), 4, None, true;
            Run, "Run", None, key("4", CMD), 4, None, true;
            Debug, "Debug", None, key("5", CMD), 5, None, true;
            CommandPalette, "Command Palette…", None, key("p", SHIFT | CMD), 2, Some(always), true;
            ZoomIn, "Zoom In", None, None, 2, None, true;
            ZoomOut, "Zoom Out", None, None, 2, None, true;
            ActualSize, "Actual Size", None, None, 2, None, true;
            Back, "Back", None, key("[", CMD), 1, Some(back), true;
            Forward, "Forward", None, key("]", CMD), 1, Some(forward), true;
            GoToDefinition, "Go to Definition", None, key("f12", 0), 1, Some(definition), true;
            GoToFile, "Go to File…", None, key("p", CMD), 2, Some(always), true;
            GoToLine, "Go to Line…", None, key("g", CTRL), 2, Some(active), true;
            RecentFiles, "Recent Files", None, key("r", CTRL), 2, Some(always), true;
            NextRecentTab, "Next Recent Tab", None, key("tab", CTRL), 2, Some(tabs), true;
            PreviousRecentTab, "Previous Recent Tab", None, key("tab", CTRL | SHIFT), 2, Some(tabs), true;
            NextProblem, "Next Problem", None, None, 2, None, true;
            KeyboardShortcuts, "Keyboard Shortcuts", None, None, 2, None, true;
            ProjectMenu, "Project menu", None, None, 1, Some(always), false;
            RunConfigurations, "Run configurations", None, None, 4, None, false;
            Open, "Open", None, None, 1, Some(always), false;
            Expand, "Expand", None, None, 1, Some(always), false;
            Collapse, "Collapse", None, None, 1, Some(always), false;
            New, "New", None, None, 2, None, false;
            NewFolder, "New Folder", Some("Folder…"), None, 2, None, false;
            CopyPath, "Copy Path", None, None, 1, Some(always), false;
            CopyRelativePath, "Copy Relative Path", None, None, 1, Some(always), false;
            RevealInFinder, "Reveal in Finder", None, None, 1, Some(always), false;
            Rename, "Rename…", None, None, 2, None, false;
            MoveToTrash, "Move to Trash", None, None, 2, None, false;
            CloseOthers, "Close Others", None, None, 1, Some(others), true;
            CloseAll, "Close All", None, None, 1, Some(tabs), true;
        }
    };
}
pub(crate) use action_table;
