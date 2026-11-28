#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")/.."

cargo test -p tempest-git --test filesystem_watch -- --ignored
cargo test -p tempest-project --test project_watch -- --ignored
cargo test -p tempest-project --test watch -- --ignored --exact native_watcher_creates_the_directory_and_reloads
cargo test -p tempest-project --lib -- --ignored --exact watch::tests::initial_snapshot_resolves_retarget_after_registration
cargo test -p tempest-preview --test preview watch:: -- --ignored
cargo test -p tempest-todo --test todo -- --ignored
cargo test -p tempest-ui --lib -- --ignored --exact \
    tree_refresh_tests::native_watcher_refreshes_the_tree_and_stops_when_it_is_dropped \
    tree_refresh_tests::dropping_the_tree_stops_its_watcher \
    status_tests::saving_valid_settings_applies_without_restart \
    foundation::keymap_tests::user_binding_runs_its_action \
    git_tests::a_file_created_in_the_dock_terminal_appears_as_unversioned \
    commit_panel_tests::a_commit_made_in_the_dock_terminal_refreshes_the_list
