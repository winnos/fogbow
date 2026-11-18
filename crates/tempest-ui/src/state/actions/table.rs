// One declaration supplies both toolkit-independent records and toolkit actions.
macro_rules! action_table {
    ($consumer:ident) => {
        $consumer! {
            About, "About Tempest", None, None, 1, Some(always);
            Settings, "Settings…", None, key(",", CMD), 2, None;
            Quit, "Quit Tempest", None, key("q", CMD), 1, Some(always);
            NewFile, "New File", Some("File…"), key("n", CMD), 2, None;
            OpenFolder, "Open Folder…", None, key("o", CMD), 2, None;
            OpenRecent, "Open Recent", None, None, 2, None;
            Save, "Save", None, key("s", CMD), 1, Some(writable);
            SaveAll, "Save All", None, key("s", ALT | CMD), 1, Some(dirty);
            CloseTab, "Close Tab", Some("Close"), key("w", CMD), 1, Some(active);
            CloseWindow, "Close Window", None, key("w", SHIFT | CMD), 1, Some(always);
            Undo, "Undo", None, key("z", CMD), 1, Some(undo);
            Redo, "Redo", None, key("z", SHIFT | CMD), 1, Some(redo);
            Cut, "Cut", None, key("x", CMD), 1, Some(cut);
            Copy, "Copy", None, key("c", CMD), 1, Some(selected);
            Paste, "Paste", None, key("v", CMD), 1, Some(writable);
            SelectAll, "Select All", None, key("a", CMD), 1, Some(active);
            Find, "Find…", Some("Find"), key("f", CMD), 2, None;
            FindNext, "Find Next", None, key("g", CMD), 2, None;
            Replace, "Replace…", None, key("f", ALT | CMD), 2, None;
            ToggleComment, "Toggle Comment", None, key("/", CMD), 2, None;
            Project, "Project", None, key("1", CMD), 1, Some(always);
            Structure, "Structure", None, key("7", CMD), 4, None;
            Git, "Git", None, key("9", CMD), 4, None;
            Problems, "Problems", None, key("6", CMD), 3, None;
            Terminal, "Terminal", None, key("f12", ALT), 4, None;
            Run, "Run", None, key("4", CMD), 4, None;
            Debug, "Debug", None, key("5", CMD), 5, None;
            CommandPalette, "Command Palette…", None, None, 2, None;
            ZoomIn, "Zoom In", None, None, 2, None;
            ZoomOut, "Zoom Out", None, None, 2, None;
            ActualSize, "Actual Size", None, None, 2, None;
            Back, "Back", None, key("[", CMD), 1, Some(back);
            Forward, "Forward", None, key("]", CMD), 1, Some(forward);
            GoToDefinition, "Go to Definition", None, key("f12", 0), 1, Some(definition);
            GoToFile, "Go to File…", None, None, 2, None;
            GoToLine, "Go to Line…", None, None, 2, None;
            RecentFiles, "Recent Files", None, None, 2, None;
            NextProblem, "Next Problem", None, None, 2, None;
            KeyboardShortcuts, "Keyboard Shortcuts", None, None, 2, None;
            ProjectMenu, "Project menu", None, None, 1, Some(always);
            RunConfigurations, "Run configurations", None, None, 4, None;
            Open, "Open", None, None, 1, Some(always);
            Expand, "Expand", None, None, 1, Some(always);
            Collapse, "Collapse", None, None, 1, Some(always);
            New, "New", None, None, 2, None;
            NewFolder, "New Folder", Some("Folder…"), None, 2, None;
            CopyPath, "Copy Path", None, None, 1, Some(always);
            CopyRelativePath, "Copy Relative Path", None, None, 1, Some(always);
            RevealInFinder, "Reveal in Finder", None, None, 1, Some(always);
            Rename, "Rename…", None, None, 2, None;
            MoveToTrash, "Move to Trash", None, None, 2, None;
            CloseOthers, "Close Others", None, None, 1, Some(others);
            CloseAll, "Close All", None, None, 1, Some(tabs);
        }
    };
}
pub(crate) use action_table;
