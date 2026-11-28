#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")/.."

cargo test -p tempest-git --test filesystem_watch -- --ignored
cargo test -p tempest-project --test project_watch -- --ignored
cargo test -p tempest-preview --test preview watch:: -- --ignored
cargo test -p tempest-todo --test todo -- --ignored
cargo test -p tempest-ui --lib -- --ignored --exact tree_refresh_tests::native_watcher_refreshes_the_tree_and_stops_when_it_is_dropped git_tests::a_file_created_in_the_dock_terminal_appears_as_unversioned
