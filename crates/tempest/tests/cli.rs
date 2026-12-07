use std::process::Command;

#[test]
fn a_missing_folder_argument_exits_with_an_error() {
    let directory = tempfile::tempdir().unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_tempest"))
        .arg(directory.path().join("missing"))
        .env_remove("TEMPEST_SCENE")
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(2));
    assert!(
        String::from_utf8(output.stderr)
            .unwrap()
            .starts_with("Cannot open project folder:")
    );
}

#[test]
fn a_file_argument_exits_with_an_error() {
    let file = tempfile::NamedTempFile::new().unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_tempest"))
        .arg(file.path())
        .env_remove("TEMPEST_SCENE")
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(2));
    assert_eq!(
        String::from_utf8(output.stderr).unwrap().trim(),
        "Project path must be a folder"
    );
}

#[test]
fn scene_inventory_is_available_without_a_folder() {
    let output = Command::new(env!("CARGO_BIN_EXE_tempest"))
        .arg("--list-scenes")
        .output()
        .unwrap();
    assert!(output.status.success());
    let mut output = output;
    let scenes = std::str::from_utf8(&output.stdout).unwrap();
    let (_, after_multi_caret) = scenes.split_once("\nmulti-caret\n").unwrap();
    let fold = "perf-fold\n";
    let fold_scenes = [
        concat!(
            "fold-collapsed\n",
            "fold-closer-on-body-row\n",
            "fold-chevrons-hover\n",
            "fold-nested\n",
            "fold-jsx-imports-comment\n",
            "fold-diagnostic\n",
            "fold-selection\n",
            "fold-telex\n",
            "fold-caret-placeholder\n",
            "fold-zoom\n",
        ),
        fold,
    ]
    .concat();
    let fold = fold_scenes.as_str();
    assert!(after_multi_caret.starts_with(fold));
    let start = scenes.len() - after_multi_caret.len();
    output.stdout.drain(start..start + fold.len());
    let agent_chat_capture_scenes = concat!(
        "agent-chat-empty\n",
        "agent-chat-not-installed\n",
        "agent-chat-untrusted\n",
        "agent-chat-conversation\n",
        "agent-chat-busy\n",
        "agent-chat-sessions\n",
        "agent-chat-permission-edit\n",
        "agent-chat-permission-command\n",
        "agent-chat-diff-tab\n",
        "agent-chat-mention\n",
        "agent-settings\n",
    )
    .as_bytes();
    assert!(output.stdout.ends_with(agent_chat_capture_scenes));
    output
        .stdout
        .truncate(output.stdout.len() - agent_chat_capture_scenes.len());
    let agent_chat_scenes = b"perf-agent-chat\n";
    assert!(output.stdout.ends_with(agent_chat_scenes));
    output
        .stdout
        .truncate(output.stdout.len() - agent_chat_scenes.len());
    let rust_scenes =
        b"rust-highlight\nrust-server-live\nrust-status-not-installed\nrust-completion\nrust-diagnostics\nrust-settings\nrust-run-gutter\nperf-rust\nrust-tests-window\n";
    assert!(output.stdout.ends_with(rust_scenes));
    output
        .stdout
        .truncate(output.stdout.len() - rust_scenes.len());
    let python_perf = b"perf-python-typing\n";
    assert!(output.stdout.ends_with(python_perf));
    output
        .stdout
        .truncate(output.stdout.len() - python_perf.len());
    let format_scenes = b"toml-structure\nyaml-structure\nmd-structure\n";
    assert!(output.stdout.ends_with(format_scenes));
    output
        .stdout
        .truncate(output.stdout.len() - format_scenes.len());
    let python_scenes = b"py-editor\npy-interpreter-picker\npy-uv-not-synced\npy-server-missing\npy-ruff-diagnostics\npy-tests\npy-structure\npy-debug-hint\npy-run-dialog\npy-settings\n";
    assert!(output.stdout.ends_with(python_scenes));
    output
        .stdout
        .truncate(output.stdout.len() - python_scenes.len());
    let status_items_scenes = concat!(
        "status-items\n",
        "status-items-idle\n",
        "status-items-narrow\n",
        "status-items-keep-awake-menu\n",
        "status-items-terminals-menu\n",
        "status-items-ports-popover\n",
        "status-items-ports-empty\n",
        "status-items-tasks-popover\n",
        "status-items-context-menu\n",
        "status-items-overflow-menu\n",
    )
    .as_bytes();
    assert!(output.stdout.ends_with(status_items_scenes));
    output
        .stdout
        .truncate(output.stdout.len() - status_items_scenes.len());
    let scopes_scenes = b"scopes-settings\nscopes-settings-invalid\nscopes-find-picker\n";
    assert!(output.stdout.ends_with(scopes_scenes));
    output
        .stdout
        .truncate(output.stdout.len() - scopes_scenes.len());
    let frameworks_scenes = concat!(
        "perf-frameworks\n",
        "fw-vue-sfc-highlight\n",
        "fw-svelte-highlight\n",
        "fw-vue-status-not-installed\n",
        "fw-vue-status-untrusted\n",
        "fw-settings-frameworks\n",
        "fw-vue-completion\n",
        "fw-vue-diagnostics\n",
        "fw-vue-hover\n",
        "fw-angular-template-completion\n",
        "fw-angular-inline-template-diagnostics\n",
        "fw-svelte-completion\n",
        "fw-svelte-diagnostics\n",
        "fw-sveltekit-route-markers\n",
        "fw-svelte-server-live\n",
        "fw-vue-structure\n",
        "fw-watchers-run-console\n",
        "fw-watchers-live\n",
        "fw-angular-run-configs\n",
        "fw-watchers-settings-list\n",
        "fw-watchers-settings-editor\n",
        "fw-watchers-settings-telex\n",
        "fw-watchers-settings-validation\n",
        "fw-watchers-error-status\n",
        "fw-watchers-paused\n",
        "fw-alias-import-completion\n",
        "fw-settings-frameworks-manual-alias\n",
        "fw-alias-find-usages\n",
        "fw-alias-project-errors-unsupported\n",
        "fw-npm-hints-inlay\n",
        "fw-npm-hints-hover\n",
        "fw-npm-upgrade-intention\n",
        "fw-npm-safe-candidate-hover\n",
        "fw-npm-safe-candidate-fix\n",
    );
    assert!(output.stdout.ends_with(frameworks_scenes.as_bytes()));
    output
        .stdout
        .truncate(output.stdout.len() - frameworks_scenes.len());
    let view_review_scenes =
        b"view-zen\nquick-switch-view-mode\nquick-switch-keymap\nperf-navigation-dropdown\n";
    assert!(output.stdout.ends_with(view_review_scenes));
    output
        .stdout
        .truncate(output.stdout.len() - view_review_scenes.len());
    let quick_switch =
        b"quick-switch\nquick-switch-theme\nquick-switch-look\nquick-switch-filter-telex\n";
    assert!(output.stdout.ends_with(quick_switch));
    output
        .stdout
        .truncate(output.stdout.len() - quick_switch.len());
    let view_modes = b"view-distraction-free\nview-presentation\n";
    assert!(output.stdout.ends_with(view_modes));
    output
        .stdout
        .truncate(output.stdout.len() - view_modes.len());
    let code_vision_batch = b"code-vision-usages\ncode-vision-implementations\nsettings-code-vision\nperf-code-vision\n";
    assert!(output.stdout.ends_with(code_vision_batch));
    output
        .stdout
        .truncate(output.stdout.len() - code_vision_batch.len());
    let code_vision_scenes = b"code-vision\ncode-vision-soft-wrap\n";
    assert!(output.stdout.ends_with(code_vision_scenes));
    output
        .stdout
        .truncate(output.stdout.len() - code_vision_scenes.len());
    let scratches_tree = b"scratches-tree\n";
    assert!(output.stdout.ends_with(scratches_tree));
    output
        .stdout
        .truncate(output.stdout.len() - scratches_tree.len());
    let scratch_scenes =
        b"scratch-language-picker\nscratch-language-picker-telex\nscratch-editor\n";
    assert!(output.stdout.ends_with(scratch_scenes));
    output
        .stdout
        .truncate(output.stdout.len() - scratch_scenes.len());
    let keyboard_scene = b"navigation-bar-focused\n";
    assert!(output.stdout.ends_with(keyboard_scene));
    output
        .stdout
        .truncate(output.stdout.len() - keyboard_scene.len());
    let navigation_bar_scenes =
        b"navigation-bar\nnavigation-bar-dropdown\nnavigation-bar-filter-telex\n";
    assert!(output.stdout.ends_with(navigation_bar_scenes));
    output
        .stdout
        .truncate(output.stdout.len() - navigation_bar_scenes.len());
    let todo_settings_scenes = b"settings-todo\nsettings-todo-telex\nsettings-todo-invalid\n";
    assert!(output.stdout.ends_with(todo_settings_scenes));
    output
        .stdout
        .truncate(output.stdout.len() - todo_settings_scenes.len());
    let todo_perf = b"perf-todo-tree\n";
    assert!(output.stdout.ends_with(todo_perf));
    output
        .stdout
        .truncate(output.stdout.len() - todo_perf.len());
    let todo_scenes =
        b"todo-window\ntodo-window-current-file\ntodo-window-empty\ntodo-window-power-save\n";
    assert!(output.stdout.ends_with(todo_scenes));
    output
        .stdout
        .truncate(output.stdout.len() - todo_scenes.len());
    let bookmarks_window_scenes =
        b"bookmarks-window\nbookmarks-window-empty\nbookmarks-description-telex\n";
    assert!(output.stdout.ends_with(bookmarks_window_scenes));
    output
        .stdout
        .truncate(output.stdout.len() - bookmarks_window_scenes.len());
    let nav_workbench_scenes = b"bookmarks-gutter\nbookmarks-mnemonic-picker\nbookmarks-popup\n";
    assert!(output.stdout.ends_with(nav_workbench_scenes));
    output
        .stdout
        .truncate(output.stdout.len() - nav_workbench_scenes.len());
    let test_debug_scenes = concat!(
        "perf-inline-values\n",
        "perf-coverage\n",
        "debug-inline-values\n",
        "settings-debugger\n",
        "settings-debugger-small\n",
        "run-config-javascript-debug\n",
        "debug-browser-paused\n",
        "debug-browser-not-found\n",
        "tests-mocha-stack\n",
        "tests-playwright-projects\n",
        "editor-coverage-gutter\n",
        "coverage-window\n",
        "coverage-window-empty\n",
        "run-config-javascript-debug-telex\n",
    );
    assert!(output.stdout.ends_with(test_debug_scenes.as_bytes()));
    output
        .stdout
        .truncate(output.stdout.len() - test_debug_scenes.len());
    let web_scenes = concat!(
        "web-css-highlight\n",
        "web-scss-highlight\n",
        "web-less-highlight\n",
        "web-html-highlight\n",
        "perf-web\n",
        "web-css-diagnostics\n",
        "web-status-css-ready\n",
        "web-status-not-installed\n",
        "web-settings-languages\n",
        "web-css-structure\n",
        "web-html-structure\n",
        "web-css-definition-chooser\n",
        "web-css-completion\n",
        "web-html-completion\n",
        "web-css-hover\n",
        "web-css-completion-live\n",
        "web-color-swatches-css\n",
        "web-color-swatches-ts\n",
        "web-color-picker\n",
        "web-color-picker-alpha\n",
        "web-color-picker-telex\n",
        "web-tailwind-completion\n",
        "web-tailwind-hover\n",
        "web-tailwind-apply-diagnostic\n",
        "web-tailwind-unknown-class\n",
        "web-stylelint-problems\n",
        "web-stylelint-actions\n",
        "web-stylelint-live\n",
        "web-html-auto-close\n",
        "web-html-tag-rename\n",
        "web-emmet-html-before\n",
        "web-emmet-html\n",
        "web-emmet-jsx-before\n",
        "web-emmet-jsx\n",
        "web-emmet-css\n",
        "web-emmet-error\n",
    );
    assert!(output.stdout.ends_with(web_scenes.as_bytes()));
    output
        .stdout
        .truncate(output.stdout.len() - web_scenes.len());
    let refactor_gen_scenes = b"surround-popup-ts\nsurround-popup-tsx\nsurround-jsx-linked\npostfix-popup\npostfix-chooser\nsettings-postfix\nperf-postfix\ngenerate-popup\ngenerate-checklist\ngenerate-empty\nintroduce-field-options\nintroduce-field-rename\nchange-signature-dialog\nchange-signature-telex\nchange-signature-preview\nsafe-delete-symbol-dialog\nsafe-delete-file-dialog\nperf-safe-delete\nextract-component-dialog\nextract-component-telex\nreact-convert-preview\nreact-convert-refused\n";
    assert!(output.stdout.ends_with(refactor_gen_scenes));
    output
        .stdout
        .truncate(output.stdout.len() - refactor_gen_scenes.len());

    let vcs_operations_scenes = b"git-vcs-operations\ngit-vcs-operations-filtered\n";
    assert!(output.stdout.ends_with(vcs_operations_scenes));
    output
        .stdout
        .truncate(output.stdout.len() - vcs_operations_scenes.len());

    let inline_author_scenes = b"git-inline-author\nsettings-version-control\n";
    assert!(output.stdout.ends_with(inline_author_scenes));
    output
        .stdout
        .truncate(output.stdout.len() - inline_author_scenes.len());

    let annotate_scenes = b"git-annotate\ngit-annotate-hover\n";
    assert!(output.stdout.ends_with(annotate_scenes));
    output
        .stdout
        .truncate(output.stdout.len() - annotate_scenes.len());

    let stash_scenes = b"git-stash-list\ngit-stash-dialog\ngit-stash-drop-confirm\n";
    assert!(output.stdout.ends_with(stash_scenes));
    output
        .stdout
        .truncate(output.stdout.len() - stash_scenes.len());

    let history_scenes =
        b"git-history-file\ngit-history-selection\ngit-editor-menu-git\ngit-tree-menu-git\n";
    assert!(output.stdout.ends_with(history_scenes));
    output
        .stdout
        .truncate(output.stdout.len() - history_scenes.len());

    let git_log_perf = b"perf-git-log\n";
    assert!(output.stdout.ends_with(git_log_perf));
    output
        .stdout
        .truncate(output.stdout.len() - git_log_perf.len());

    let filter_scenes = b"git-log-filtered\ngit-log-filter-telex\ngit-log-empty\n";
    assert!(output.stdout.ends_with(filter_scenes));
    output
        .stdout
        .truncate(output.stdout.len() - filter_scenes.len());
    let log_scenes = b"git-log\ngit-revision-diff\n";
    assert!(output.stdout.ends_with(log_scenes));
    output
        .stdout
        .truncate(output.stdout.len() - log_scenes.len());
    assert_eq!(
        String::from_utf8(output.stdout).unwrap(),
        "hover-doc\nsignature\nusages\nfile-structure\nfile-structure-query\nworkspace-symbols\ntargets\nproblems\ndeprecated\nfind-bar\nreplace\nfind-no-results\nfind-invalid-regex\nfind-in-selection\nmulti-caret\noccurrences\nsettings-error\npalette\nquick-open\nrecent-files\ngo-to-line\nswitcher\ncompletion-member\ncompletion-doc\ncompletion-doc-narrow\ncompletion-flip\ncompletion-with-signature\ncompletion-auto-import\ncompletion-deprecated\ncompletion-long\ncompletion-telex\ncompletion-multi-caret\nsnippet-session\ncompletion-tsx\ncompletion-empty\nperf-lsp\nperf-completion\nperf-find\nperf-carets\nperf-palette\nstatus-not-found\nperf-busy\ndialog-trust\nsyntax-tsx\nlarge-file\nperf-memory\nperf-file\nmenu-project\ntooltip-disabled\nmenu-context-tab\nmenu-context-editor\nmenu-context-tree\ndialog-quit\ndialog-conflict\ndialog-dirty-close\nproject-hidden\nperf-open\nperf-tree\nspecimen\nshell\ntooltip-live\nmain\ntree-stress\ntree-long-name\ntree-new-file\ntree-rename\ntree-rename-telex\ntree-rename-error\nstatus-file\nstatus-file-readonly\ntypescript-picker\ntypescript-picker-untrusted\nmenu-open-recent\ndialog-trash\ntree-reveal\ndock-empty\ndock-terminal\ndock-terminal-untrusted\ndock-terminal-telex\ndock-terminal-selection\nrun-running\nrun-failed\nnpm-scripts\nnpm-scripts-untrusted\nrun-dialog-script\nrun-dialog-command-invalid\nrun-dialog-telex\nrun-selector-menu\nrun-dev-server\nservices\ngit-worktree-trust\ngit-gutter-markers\ngit-hunk-popup\nperf-git\ngit-diff-side-by-side\ngit-diff-unified\ngit-merge-view\ngit-merge-resolved\ngit-branches-popup\ngit-branch-actions\ngit-branch-new\ngit-widget-off\ngit-sync-progress\ngit-sync-error\ngit-clone-dialog\ngit-clone-progress\ngit-clone-invalid\ngit-commit-window\ngit-commit-composing\ngit-commit-amend\nfind-in-files-results\nfind-in-files-empty\nfind-in-files-searching\nfind-in-files-telex\nperf-find-tree\nfind-window-pinned-tabs\nfind-window-preview\nreplace-in-files-preview\nreplace-in-files-outcome\nperf-replace-preview\nfind-usages-results\nfind-usages-empty\nperf-usages\nusages-popup\nusages-popup-analysing\nsearch-everywhere-all\nsearch-everywhere-classes\nsearch-everywhere-text\nsearch-everywhere-telex\nperf-search-everywhere\ngutter-breakpoints\ndebug-window-paused\ndebug-console\ndebug-window-empty\ndebug-paused-line\ndebug-variables\ndebug-watches\ndebug-watch-telex\nperf-debug-vars\ndebug-evaluate\ndebug-evaluate-telex\ndebug-quick-evaluate\ndebug-hover-value\ntests-gutter-icons\ntests-gutter-menu\ntests-window-results\ntests-window-failed-output\ntests-window-empty\ntests-window-search-telex\nperf-test-tree\ntests-subject-chooser\ntests-gutter-menu-debug\ndebug-test-paused\nnpm-scripts-managers\nrun-config-manager\nheader-widgets\nheader-narrow\nheader-overflow-menu\nheader-project-menu\nheader-running\nwelcome\nwelcome-search\nwelcome-empty\ndocks-three-sides\nstripe-move-menu\ndock-maximized\nrefactor-undo-conflict\nrefactor-preview\nrefactor-preview-conflicts\nrefactor-preview-stale\nintentions-popup\nintentions-popup-filter-telex\nintentions-popup-multi-file\nintentions-popup-no-preview\nintention-bulb\nintention-bulb-error\nintention-bulb-clamped\nrename-in-place\nrename-in-place-telex\nrename-dialog\nrename-dialog-telex\nrename-unavailable\nrefactor-this\nrefactor-this-filter-telex\nrefactor-scope-chooser\nrefactor-unavailable\ntree-move-dialog\ntree-move-dialog-telex\ntree-move-error\ntree-copy-dialog\nintentions-popup-eslint\nintentions-popup-eslint-loading\nperf-refactor\nproblems-window-file\nproblems-window-project\nproblems-window-filtered\nproblems-window-empty\nperf-problems-tree\nproblems-window-project-errors\nproblems-window-untrusted\neslint-diagnostic-hover\nproblems-window-eslint\nquality-notice\nquality-worker-live\nquality-prettier-notice\nquality-prettier-live\nsave-actions-running\nsave-actions-failed\nsave-actions-stopped\nsave-actions-report\ngutter-breakpoint-kinds\nbreakpoint-popover\nbreakpoint-popover-logpoint\nbreakpoint-popover-telex\nbreakpoint-popover-unsupported\njson-diagnostics\njson-strict-comment\njsonc-comments\njson5-highlight\njson-schema-offline\nperf-json-validate\njson-schema-mapped\njson-settings-schema\njson-completion-keys\njson-completion-values\njson-hover\ndebug-breakpoints-list\ndebug-breakpoints-empty\ndebug-breakpoints-exceptions\nperf-debug-breakpoints\ndebug-console-repl\ndebug-console-multiline\ndebug-console-telex\ndebug-console-completion\ndebug-console-running\ndebug-attach-picker\ndebug-attach-picker-telex\ndebug-attach-picker-empty\ndebug-attached\nterminal-debugger-offer\nperf-debug-console\nperf-debug-attach-picker\nstructure-window\nstructure-empty\nstructure-no-server\nstructure-filter\nstructure-filter-telex\nstructure-sorted\nbreadcrumbs-bottom\nbreadcrumbs-top\nbreadcrumbs-siblings\nperf-structure-nav\ncall-hierarchy-callers\ncall-hierarchy-callees\ncall-hierarchy-recursive\ncall-hierarchy-empty\ncall-hierarchy-error\nrecent-locations\nrecent-locations-filtered\nrecent-locations-telex\nrecent-locations-empty\nrecent-locations-changed\ninlay-hints\ninlay-hints-defaults\ninlay-hints-telex\ntype-info\ntype-info-selection\ntype-info-empty\nquick-definition\nquick-definition-multi\nquick-definition-empty\nperf-inlay\nregions-folded\nregions-unfolded\nindent-guides\nsplit-right\nsplit-down\ncolumn-block\ncolumn-block-telex\nsoft-wrap\nsoft-wrap-markdown\nsticky-lines\nperf-editor-view\nhistory-file\nhistory-empty\nhistory-folder\nhistory-selection\nhistory-put-label\nrecent-changes\nrecent-changes-filtered\nhistory-filter\nrun-ts-node\nrun-ts-tsx\ncompile-ts-problems\ntsconfig-chooser\ntsconfig-chooser-telex\ninstall-notice\ninstall-notice-right-dock\nperf-history\ndialog-about\nword-expansion-carets\npaste-history\npaste-history-multi\npaste-history-telex\npaste-history-empty\npaste-history-no-match\nrefactor-this-move\nmove-symbol-chooser\nmove-symbol-chooser-telex\nmove-symbol-conflict\nmove-symbol-new-file\nrefactor-preview-move\nperf-edit-assist\nperf-large-untracked\nstatus-large-untracked\nhighlight-level-menu\nhighlight-syntax-only\nhighlight-none\npower-save-on\nproject-errors-refresh\nserver-memory-status\nserver-memory-warning\nserver-memory-menu\nserver-out-of-memory\nserver-out-of-memory-menu\nserver-out-of-memory-largest\nsettings-typescript-server\nsettings-typescript-server-auto\nsettings-memory-telex\nsettings-code-style\nsettings-code-style-unread\nperf-power-save\n"
    );
}
