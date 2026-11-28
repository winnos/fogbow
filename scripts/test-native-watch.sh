#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")/.."

run_native() {
    local argument expected=0 exact=false output status=0 passed
    for argument in "$@"; do
        if [[ "$exact" == true ]]; then
            expected=$((expected + 1))
        elif [[ "$argument" == --exact ]]; then
            exact=true
        fi
    done

    output=$(cargo test "$@" 2>&1) || status=$?
    printf '%s\n' "$output"
    if ((status != 0)); then
        return "$status"
    fi

    passed=$(printf '%s\n' "$output" | awk '/^test result: / { passed += $4 } END { print passed + 0 }')
    if ((passed == 0 || passed < expected)); then
        printf 'Native test command ran %s tests, expected at least %s for cargo test %s\n' \
            "$passed" "$((expected > 0 ? expected : 1))" "$*" >&2
        return 1
    fi
}

run_native -p tempest-git --test filesystem_watch -- --ignored --exact \
    writing_head_publishes_a_native_head_change \
    linked_worktree_reports_native_change_to_its_shared_ref
run_native -p tempest-project --test project_watch -- --ignored
run_native -p tempest-project --test watch -- --ignored --exact native_watcher_creates_the_directory_and_reloads
run_native -p tempest-project --lib -- --ignored --exact watch::tests::initial_snapshot_resolves_retarget_after_registration
run_native -p tempest-watchers --test watchers -- --ignored --exact run::native_project_event_starts_the_tool
run_native -p tempest-preview --test preview watch:: -- --ignored
run_native -p tempest-todo --test todo -- --ignored
run_native -p tempest-ui --lib -- --ignored --exact \
    tree_refresh_tests::native_watcher_refreshes_the_tree_and_stops_when_it_is_dropped \
    tree_refresh_tests::dropping_the_tree_stops_its_watcher \
    status_tests::saving_valid_settings_applies_without_restart \
    foundation::keymap_tests::user_binding_runs_its_action \
    git_tests::a_file_created_in_the_dock_terminal_appears_as_unversioned \
    commit_panel_tests::a_commit_made_in_the_dock_terminal_refreshes_the_list
