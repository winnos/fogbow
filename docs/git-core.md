# Git core

`fogbow-git` provides synchronous Git services for a background executor. It uses the system Git CLI for reads and writes, including worktree and branch operations, remote sync and local-history rollback. This reuses Git's index, hooks, filters and ownership checks and avoids a native Git library or a large new dependency tree. The read API could move selected operations to gix later. The core reads across local branches, remote-tracking refs and tags. Submodule operations are outside its scope. [Public exports](../crates/fogbow-git/src/lib.rs)

## Opening and trust

Call `discover(path)` to find the nearest worktree marker without starting Git. `Repository::open` requires an approved project and validates the canonical worktree and Git directory against Git's own output. The worktree can equal or enclose the opened project. A repository nested below it is rejected. The discovered worktree must be approved before the first Git spawn. The top level reported by Git must also be approved. `GitError::UntrustedWorktree` gives the path to show in the trust prompt. [Discovery](../crates/fogbow-git/src/discover.rs) · [Repository validation](../crates/fogbow-git/src/repo.rs)

Every Git spawn reloads the persisted project and worktree approvals. Git ownership failures surface as `GitError::UnsafeDirectory`. Fogbow preserves Git's `safe.directory` checks. [Invocation](../crates/fogbow-git/src/invoke.rs)

- Git receives literal pathspecs, the supplied `PATH`, the C locale, disabled terminal prompts, and `cat` as its pager.
- Inherited `GIT_*` variables are removed except `GIT_CONFIG_GLOBAL`, `GIT_CONFIG_SYSTEM`, `GIT_CONFIG_NOSYSTEM` and the `GIT_AUTHOR_*` and `GIT_COMMITTER_*` families.
- Local read commands disable optional locks and have a 30-second timeout. Local writes, including `commit`, have 120 seconds. On a write timeout the runner sends SIGTERM to the process group and allows two seconds for cleanup before SIGKILL.
- The runner cleans up the process group after the Git leader exits. Background work left in that group by hooks or fsmonitor can be terminated when the command returns. [Process runner](../crates/fogbow-process/src/collect.rs)

## Status, diffs and staging

`status()` reports HEAD and tracked, untracked and conflicted paths relative to the worktree. Status and unfiltered diffs cover the opened folder when the worktree encloses it. [Status API](../crates/fogbow-git/src/status.rs)

`diff(target, path)` returns `FileDiff` values with `Hunk`s from `fogbow-diff`. Choose `WorktreeVsIndex` for unstaged edits, `IndexVsHead` for staged edits or `WorktreeVsHead` for their combined delta. The HEAD targets use the empty tree before the first commit. Untracked files appear in status and are omitted from diffs. The patch format uses full blob IDs and fixed prefixes and context formatting. Diff commands turn off external diff drivers and text conversion. [Diff API](../crates/fogbow-git/src/diff.rs) · [Shared diff model](../crates/fogbow-diff/src/lib.rs)

`stage()` and `unstage()` accept literal, worktree-relative or absolute paths. The Stage operation is available when the only worktree entries are conflicted files. Pass both `orig_path` and the new path when unstaging a rename.

Pass a current `WorktreeVsIndex` diff to `stage_hunk`, or an `IndexVsHead` diff to `unstage_hunk`. Both use a zero-based hunk number and require a modified regular text file with unchanged mode. Use whole-file staging for additions, deletions, renames and binary or mode changes. The core compares the patch's base blob ID against the index before applying the hunk. On `GitError::StalePatch`, refresh the diff and let the caller select a hunk from the new result. Index comparison and patch application use separate Git commands, so an external writer can still race them. Git applies the patch to the index and keeps the working file intact. [Staging API](../crates/fogbow-git/src/stage.rs)

## Commits and branches

`commit(message)` commits the index and runs configured hooks. It reports success from that command. Call `status()` to read the branch's current HEAD separately. It submits the message on stdin with verbatim cleanup. Signing and hooks run under the write timeout. A timed-out checkout can have updated files before Git stopped. Refresh status after a timeout. [Commit API](../crates/fogbow-git/src/commit.rs)

`branches()` lists local names and object IDs and marks the current branch. None is marked under detached HEAD. An unborn branch has no ref to list. `switch(name)` accepts existing local branches and surfaces Git's refusal to overwrite local changes. [Branch API](../crates/fogbow-git/src/branch.rs)

## Merge, rebase and cherry-pick

`merge` accepts a revision and a `MergeMode` for default, fast-forward only, no fast-forward or squash. `cherry_pick` takes an ordered list of commits and can record each origin with `-x`. Both require the index and tracked files to match HEAD. `rebase` accepts an upstream and an optional `--onto` and requires a clean index and worktree, including untracked files.

Use `sequence()` to read the current `Sequence` from Git's per-worktree directory after a command stops, including operations started from a terminal. For an in-progress cherry-pick or revert, the sequencer todo can identify the action after a manual commit clears its head marker. A `git am` session is reported as `Sequence::Am` and blocks new sequences. Fogbow leaves its controls to Git.

`sequence_continue` advances a supported sequence after conflicts are resolved. For merge it uses `git commit --no-edit`. `sequence_skip` skips a step in a cherry-pick, revert or rebase. `sequence_abort` invokes Git's abort for the current sequence. Git runs with `GIT_EDITOR=true` and Fogbow pins the comment character to `#`, disables merge and rebase auto-stash, disables autosquash and update-refs, checks for missing rebase commits, uses full todo commands and reschedules failed exec steps. Continue and skip use the same settings as start. A `SequenceOutcome` reports completion, a stopped sequence or a failure. [Sequence API](../crates/fogbow-git/src/sequence.rs)

A squash merge with unmerged entries reports `Sequence::SquashMerge` and can be aborted with `git reset --merge`. After resolving and staging every conflict, commit the staged changes as for a clean squash merge.

`rebase_interactive` validates a `RebasePlan` and runs it through `GIT_SEQUENCE_EDITOR`. Scratch todo and message files live under `<git-dir>/fogbow/rebase/` and are cleaned up on completion or abort through Fogbow. Supplied reword and squash messages use verbatim cleanup, including lines that start with `#`. Message-only amends use `--no-verify` so pre-commit and commit-msg hooks do not rerun for the unchanged tree. Other hooks, including prepare-commit-msg and post-rewrite, can still run and the user's signing configuration still applies.

Both rebase entry points return `GitError::IgnoredCheckout` when the checkout of the target tree would overwrite an ignored local path.

If an interactive rebase times out mid-plan and Git still has rebase state, the call returns the stopped sequence. Refresh `sequence()`, then use `sequence_abort` to ask Git to restore the original state. A remaining `index.lock` produces `GitError::Locked` with the lock path. Verify that the process owning the lock has exited before clearing a stale lock and retrying abort. [Rebase API](../crates/fogbow-git/src/rebase.rs)

## Sync

Use `remotes()` for configured remote names and `upstream()` for the current branch's `Upstream`, which carries the remote name, its branch and the local tracking ref. Pass a configured name to sync. Raw URLs and option-like names are refused as `SyncError::UnknownRemote`. A detached HEAD gives `SyncError::DetachedHead` for branch-based commands. A missing upstream gives `None` from `upstream()` and `SyncError::NoUpstream` for integration or a push with no remote selected. [Sync API](../crates/fogbow-git/src/sync.rs)

Pass a fresh `Cancel` and a mutable callback to each sync call. The callback runs on the calling thread as Git produces `Progress::Phase` (remote, phase, current, optional total and done) and `Progress::Message` (remote and message text). Keep it lightweight and forward events to the UI. A cloned token can call `cancel()` from another thread. `is_cancelled()` reports the token state. The network step runs without a wall-clock timeout and cancellation kills its Git process group. The token also gates the local integration step before it starts. Once integration starts, the normal local Git write timeout applies.

Git uses its configured credential helpers and SSH configuration. Fogbow disables terminal credential prompts, keeps credentials in Git's hands and redacts recognized credential material in progress and sync errors. Prompt the user to fix Git authentication when you receive `SyncError::AuthRequired { remote }`. Other Git and process failures surface as `SyncError::Git`. An SSH passphrase prompt can still wait for cancellation in a terminal-launched build. Fogbow scrubs inherited `GIT_SSH_COMMAND`. Configure an SSH command through Git's `core.sshCommand`. [Progress and redaction](../crates/fogbow-git/src/progress.rs)

### Push

Call `push(&PushOptions, progress, cancel)` on the branch to publish. An omitted remote uses the configured upstream. A push to the upstream remote targets its configured branch. A push to a different named remote targets the current branch name there. Git is asked to set upstream when `set_upstream` is enabled or when the branch has no upstream. `PushReport` returns the remote, local branch, whether upstream was set and the `PushedRef` entries. Each entry contains a source ref when present, a destination ref and its `RefStatus`.

| Result | Meaning |
| --- | --- |
| `FastForward`, `Forced`, `New`, `Deleted`, `UpToDate` | Git reports the outcome for that ref. |
| `Rejected(Reject::NonFastForward { fetch_first })` | The update would overwrite divergent history. The flag records Git's request to fetch first. |
| `Rejected(Reject::StaleLease)` | The remote tip differs from the expected lease. |
| `Rejected(Reject::NotIntegrated)` | The lease names a commit unreachable from HEAD and the local branch's reflog tips. Fogbow returns before sending any refs or tags. |
| `Rejected(Reject::AlreadyExists)`, `Rejected(Reject::Other(_))` | Git rejected this ref because it exists or for another reported reason. |
| `RemoteRejected(_)` | The remote rejected the update and supplied a reason. |

Force-with-lease is explicit in `PushOptions::force_with_lease`. Fogbow reads the expected OID from the matching local tracking ref and gives Git that exact lease. An empty lease expects a new remote branch. For a lease with an OID, Fogbow requires it to be an ancestor of HEAD or of a tip in the local branch's reflog. A fetch alone can advance the tracking ref and still produce `NotIntegrated`. The reflog check allows a rewrite such as rebasing a previously pushed branch. Git checks the same lease against the current remote tip when the push reaches it.

`Tags::None` is the default and overrides `push.followTags`. `Tags::All` sends all local tags. `Tags::CurrentBranch` follows missing annotated tags reachable from the pushed branch and excludes lightweight tags.

### Fetch, pull and update

`fetch(name, progress, cancel)` fetches one configured remote and updates its tracking refs according to the refspec. `fetch_all(progress, cancel)` walks eligible remotes in Git's order, honors `skipFetchAll` and `skipDefaultUpdate`, and collects a `RemoteFetch` with an optional `SyncError` for each. It continues across individual fetch failures. Cancellation stops the walk. Tracking ref updates from successful fetches persist if a later fetch fails or the operation is cancelled.

`pull(Integrate, progress, cancel)` fetches the current branch's upstream remote, then integrates the updated tip. `update_project` fetches the upstream remote and all eligible remotes. It integrates only if each fetch succeeds. Set `Integrate::Merge` to merge with Git's default fast-forward behavior or `Integrate::Rebase` to replay local work, using the pre-fetch fork point when available. The calls require a current branch, a remote upstream and a worktree free of any active sequence. If the fetch prunes the upstream tracking ref, integration reports `SyncError::NoUpstream`.

| `UpdateOutcome` | Caller action |
| --- | --- |
| `UpToDate` | The upstream tip is already reachable from HEAD. Refresh tracking information. |
| `Integrated { head, before, after }` | Refresh the branch and worktree. `head` is the resulting local tip. `before` and `after` identify the upstream tip around the fetch, with `None` possible for the earlier tip. |
| `Stopped(sequence)` | Present the existing sequence and conflict controls. Re-read `sequence()` and `status()`, then pass each conflicted entry to `conflict_three_way`. Stage resolved paths before `sequence_continue`, or use `sequence_abort` to abandon the integration. |
| `Blocked { reason }` | Show paths from `BlockReason::LocalChanges` or `BlockReason::Untracked`. Merge may be blocked by an untracked overwrite. Rebase requires the untracked files to be handled before integration. The fetch has already run. |
| `FetchFailed { remote, error }` | Show the fetch error and refresh tracking information. Integration never started. Update prefers an upstream failure and otherwise reports the first failure in Git order. |

An ignored file that would be overwritten produces `SyncError::Git(GitError::IgnoredCheckout { path })`.

Cancellation can be reported after the remote has accepted a push. Repeating the same push can then return `UpToDate` for the refs Git already accepted. Cancellation terminates every process in the operation's process group, with SIGTERM first and a two-second grace period. A SIGKILL fallback can leave an `objects/incoming-*` quarantine directory in a bare repository. Git manages its detached `credential-cache` daemon, which intentionally persists outside that group. Remote maintenance and an SSH `ControlPersist` master can also outlive the process group. [Process runner](../crates/fogbow-process/src/stream.rs)

The sync outcome enums are exhaustive. Branch on the typed variants and reserve diagnostic strings for display.

## Rollback

Pass a `HistoryStore`, literal worktree-relative file paths and `RollbackOptions` to `rollback`. The operation reads status once and classifies the selection, including both sides of a staged rename. It proves all required local-history snapshots before touching the worktree or index. A refusal during that phase leaves the files and index intact, and any history already recorded is available. The mutation phase rechecks each path's index entry and the bytes to be overwritten or removed. A later failure can leave earlier paths rolled back.

| Selected state | `RollbackAction` and history |
| --- | --- |
| Modified tracked file | `Restored` returns the index and file to HEAD. Records the worktree bytes and any distinct staged bytes that differ from HEAD. |
| Deleted tracked file | `Recreated` restores HEAD to the index and worktree. History holds the staged bytes if they differ from HEAD. A deletion with no staged edits needs no snapshot. |
| Staged addition | `Unstaged` by default, after snapshotting staged bytes if the worktree file is absent or differs. With `delete_added`, it is `Deleted` after also snapshotting any worktree bytes. |
| Staged rename | The original path is restored from HEAD. The new path follows the staged addition policy. |
| Untracked file | `Skipped` by default. With `delete_untracked`, it is snapshotted and then `Deleted`. |
| Clean or absent path | `Skipped`. |

File deletion preserves parent directories. `RolledBack` names the path and action. Its `snapshot` identifies the worktree revision and `index_snapshot` identifies a separate staged revision. When both are needed, the staged bytes are recorded first and the worktree bytes are recorded last. A byte-for-byte match with the latest history revision can reuse that revision.

`RollbackError::NotSnapshotted` stops the operation if bytes changed or a required snapshot could not be proved, including content over 8 MiB. `RollbackError::History` reports failures from the history store or filesystem. A selected conflict returns `RollbackError::Git(GitError::UnresolvedConflicts { paths })`. `RollbackError::Unsupported` covers invalid paths, symlinks, submodules, type changes, mode-only changes and unborn HEAD.

For a partial rollback, pass the displayed `WorktreeVsHead` `FileDiff` to `rollback_hunks` with zero-based hunk indices. It accepts a modified regular text file with unchanged mode. A fully staged file is updated in the index and on disk. An unstaged file is updated on disk alone. Mixed staged and unstaged edits, additions, deletions, renames, binary files and symlinks require a different selection. Refresh the diff and prompt for reselection on `RollbackError::Git(GitError::StalePatch)`.

Hunk rollback snapshots the full working file, reverse-applies the selected patch in an isolated scratch worktree and checks the actual worktree and index against the expected result. A mismatch attempts to restore both to their pre-apply state. Unexpected working bytes are saved first. If Git rejected a stale patch and recovery succeeded, the call returns `StalePatch`. Use `HistoryStore::revisions` to find any saved edit for the file, with the newest revision first. Other recovery errors name the Local History revision when one was saved. If the bytes cannot be saved or change again during recovery, the worktree is left as found. On success the action is `HunksReverted`.

Call `history.restore(&repository.worktree().join(path), revision.id)` on the `HistoryStore` using the appropriate reported revision. History uses the existing parent directory to identify the file. Recovery is bounded by local-history retention. Restoring bytes writes the worktree. Stage the recovered file explicitly if it should go back into the index. [Rollback API](../crates/fogbow-git/src/rollback.rs) · [Local history core](local-history.md)

## Calling from the UI

Fogbow opens a Git session after project and worktree trust are settled. The session serializes
writes and refreshes status after each write, on save and when a watcher reports external changes.

1. Open a trusted `Repository` and run its commands on a background executor. Serialize checkout, sync, rollback and other writes for the worktree. Save pending editor buffers and hold autosave for selected rollback paths until the result is known. Git and external tools can still race separate checks and writes.
2. Use `remotes()` and `upstream()` to populate sync choices. Use a fresh `Cancel` for each operation, forward `Progress`, and refresh status and refs on completion, refusal or cancellation.
3. For park, update and unpark, open a `ParkStore` and save the selected tracked changes with `ParkStore::save`. Keep its entry ID while running `update_project`. Resolve and continue any stopped sequence or abort it before calling `ParkStore::restore`. Set `remove_when_clean` if the entry should be removed on clean restoration. Use the existing conflict model if unpark returns `RestoreOutcome::Conflicted`. Keep the saved entry available when update is blocked or fetching fails.
4. For destructive rollback, confirm the selected files or displayed hunks. Treat deletion of added or untracked files as separate opt-in actions. Reload affected buffers and status after the call and make the reported revision IDs available for undo.

The [branch widget](../crates/fogbow-ui/src/state/vcs.rs) maps typed sync outcomes to status
text or a dialog. It offers Update Project for push rejections and Resolve Conflicts when
update stops in a merge. It displays the paths that block an update and the sync core’s redacted
error text. A first push with one configured remote selects that remote and Git sets the upstream.

The Git Log uses `log_filtered` and `log_more_cancellable` to load up to 2,000 rows at a time.
For status refreshes, compare `log_refs_fingerprint` and HEAD before reloading the loaded range.
Recheck after a completed write as well. The UI anchors the replacement to the top visible commit
and retains a selected commit that still exists. In Power Save Mode the Refresh button can reload
the Log on request.

Use `commit_details` for the message and files changed relative to the first parent. Read the two
commit and path pairs with `read_commit_blob_cancellable`, using the earlier path for a rename.
An absent path has an empty side. Both sides come from Git objects, so editor and worktree edits
leave a revision diff unchanged. Route Log, details and revision diff reads through the Git session
so cancellation and shutdown reap their Git processes.

## Conflict views

`conflict_regions(path)` parses complete conflict blocks from the working file, so it reflects manual edits and partial resolutions. `parse_conflict_markers` recognizes merge, diff3 and zdiff3 markers, keeps LF and CRLF in the content, and returns unfinished blocks as common text. Conflict payloads omit the marker lines. For the working file, `conflict-marker-size` comes from Git attributes and defaults to seven.

`conflict_three_way(entry)` uses the object IDs from an `Entry::Conflicted` status entry. Stage 1 is the base, stage 2 is ours (HEAD), and stage 3 is theirs. During a rebase, ours refers to the upstream side onto which commits are being replayed. A both-modified conflict with three text blobs yields `ThreeWay::Regions` from a diff3 preview made in a temporary directory outside the worktree. Other conflict kinds and blobs containing NUL yield `ThreeWay::Sides` with the available whole-file contents. The preview leaves the working file and index intact. [Conflict API](../crates/fogbow-git/src/conflict.rs)

## Commit log

Open **Git** (⌘9) and choose **Log**. Narrow the list with **Branch**,
**Author**, **Path** or **Text**. Select a commit to see its changed files.
Double-click a changed file, or select it and press Enter, to open its
revision diff.

`log(LogQuery)` walks from HEAD, from HEAD plus all branch and tag refs, or from explicitly named refs. It returns commit summaries in topological order with a lane, row width and edges to parent and through lanes. `log_more` resumes from the opaque cursor, which keeps the original start commits and lane state. Git supplies the ref decorations when each page is read. Paging re-walks history, and later pages can get slower on repositories without a commit-graph file. Log reads use the 30-second timeout. [Commit log API](../crates/fogbow-git/src/log.rs) · [Lane assignment](../crates/fogbow-git/src/graph.rs)

`log_filtered` passes the author and commit-message fields of `LogFilter` to Git as case-insensitive literal matches. Path filters use literal paths relative to the worktree and keep the graph connected through Git's rewritten parents. A page with an author or message filter has `graph: false` and flat rows. `log_more_cancellable` resumes with the same filter. Both methods take a `Cancel` and report cancellation as an interrupted I/O error.

`commit_details(oid, cancel)` takes a full commit ID and returns its summary, message body, committer name and time, and changed files relative to the first parent. Each `ChangedFile` contains the worktree-relative path, change kind, previous path for a rename or copy, and the full IDs for the two diff sides. A root commit has no left side.

## History

`file_history` follows a file across renames with Git's `--follow`. Some merges can obscure a rename. File history includes combined changes introduced by merge resolutions and pages over commits that produced a path change. Folder history shows merge changes relative to the first parent. `folder_history` returns one entry per changed path in the folder, so its page limit counts commits and a page can contain several entries for one commit. Paths are relative to the worktree.

`range_history` takes a one-based inclusive range in the working file, maps the unchanged lines to HEAD, and uses `git log -L` to return historical hunks. Added and changed working lines set `uncommitted`. Deleted lines between surviving selected lines do not contribute their own history. An entirely uncommitted selection has no history entries. A merge emitted by Git without a patch still occupies one entry, with the requested path and no hunks. Git's line walk can be slow on long histories. [History API](../crates/fogbow-git/src/history.rs)

`range_history_contents` takes the same range in supplied buffer bytes and maps it against the HEAD commit captured at the start of the read. Mapping treats CRLF and LF as equivalent. A path absent from HEAD is entirely uncommitted. Buffer history, `file_history_cancellable`, and `folder_history_cancellable` take a `Cancel` and report cancellation as an interrupted I/O error.

## Blame

`blame` returns a commit table and one record per attributed line. A line refers to the table by index and stores its original line number, final line number and content. Pass a full commit ID for a historical view or supply bytes for an unsaved buffer. Combining both options returns a `GitError` before Git starts. Whitespace and move options correspond to Git's `-w`, `-M` and `-C`. Git's all-zero ID marks uncommitted lines. When present, the previous commit and path support a follow-up blame. Blame uses a 120-second timeout. [Blame API](../crates/fogbow-git/src/blame.rs)

`blame_cancellable` accepts the same options and a `Cancel`. Cancellation reaps the Git child and returns an interrupted I/O error.

In the editor, choose **Git → Annotate with Git Blame** to show the date and author at the left edge of the gutter. Hover a committed line for the message, or click it to reveal the commit in Git Log. Edits mark new and changed lines as **Not Committed Yet**. Annotations refresh on save or a repository change. Power Save pauses these refreshes and clears the lane after an edit until Power Save ends. Use **Git → Close Annotations** to hide the lane.

## Stashes

In the **Git** tool window, choose **Stash** to see stored changes. Use
**Stash Changes…** from the Command Palette to save a new entry.

The stack is shared across the repository's worktrees. `stash_save` saves changes across the entire worktree, including outside the opened project folder. With `include_untracked`, Git removes the saved untracked files and can remove directories that become empty. If this removes the opened project directory, the next trust check fails. Open the containing worktree to list and restore the saved entry. Concurrent saves can cause the returned entry to refer to another session's save.

Apply, pop and drop take a stash commit ID. Apply returns the conflicting paths when Git leaves conflicts. Pop leaves the entry on a conflict. After a clean apply with an unsuccessful drop, pop returns `dropped: false` and the reason in `drop_error`. A stale drop includes the dropped ID and restore status so callers can recover without applying again.

Drop re-reads the stack before dropping by index and checks Git's reported commit ID afterwards. If a concurrent change caused Git to drop a different entry, Fogbow attempts to restore it once and returns `StaleStash` with the dropped ID and restore status. A restored entry moves to `stash@{0}`. To recover a dropped commit after an unsuccessful restore, run `git stash store -m "<message>" <oid>` while the object is still available. [Stash API](../crates/fogbow-git/src/stash.rs)

`stash_push` takes `StashSaveOptions`. Set `keep_index` to retain staged changes in the index and worktree, and `include_untracked` to capture untracked files. `stash_changes(oid, cancel)` requires an ID on the stash stack. It returns tracked changes against the stash base and additions from the untracked parent. These additions have an empty left side and the untracked parent's full ID on the right.

## Parked changes

`ParkStore::open` uses a caller-supplied app-support directory. Entries are shared across worktrees under `<app-support>/parked-changes/<repo-key>/`, where the key is the SHA-256 digest of the canonical Git common directory path. The store uses private directories and one lock for the repository. Each entry includes `meta.json` with version, ID, name, creation time, optional base and branch, and file metadata, plus the Git-compatible `changes.patch`. The patch can include binary changes. Git stash commands leave this store intact.

`ParkStore::save` takes selected paths or selected text hunks in one modified file. It refuses a selected path when staged changes differ from the worktree, then checks that the patch can be reverse-applied before publishing it. After publishing, it reverse-applies the patch, verifies the resulting files and unstages the selected paths. If that reverse apply fails, the entry and patch remain available. Park records the combined worktree changes against HEAD. The original staging assignments are discarded. `ParkStore::list` returns entries newest first and `ParkStore::drop` removes the stored entry and patch.

`ParkStore::restore` checks whether the patch applies directly, then uses Git's three-way apply when needed. A direct restore writes to the worktree. A three-way restore can update the index and leaves unmerged stages for `conflict_three_way` when paths conflict. `RestoreOutcome` reports clean application, conflicting paths or failure. An entry is removed only after a clean restore when removal was requested. `ParkStore::import` checks an external patch against the current worktree and stores it without a base commit. [Parked changes API](../crates/fogbow-git/src/park.rs)

## Operations

`operations()` enumerates the stable IDs and English labels. Obtain a snapshot with `operation_context`, which reads worktree status, local branches, stashes and the current sequence. Commit is available during a merge even when the index matches HEAD, once all conflicts are resolved. `available` works entirely from that snapshot and spawns no Git process. Pass a typed `OperationRequest` to `execute` for the corresponding outcome. Park requests include the app-support path.

When reading the sequence fails with an I/O error, the snapshot still returns status, branches and stashes with `Sequence::Unreadable`. Sequence start and control actions are unavailable until the state can be read.

| ID | Label | Input |
| --- | --- | --- |
| `git.commit` | Commit | Message |
| `git.branch.switch` | Switch Branch | Branch |
| `git.stage` | Stage | Paths |
| `git.unstage` | Unstage | Paths |
| `git.stash.save` | Stash Changes | Message |
| `git.stash.apply` | Apply Stash | Stash |
| `git.stash.pop` | Pop Stash | Stash |
| `git.stash.drop` | Drop Stash | Stash |
| `git.merge` | Merge… | Revision and merge mode |
| `git.rebase` | Rebase… | Upstream and optional onto revision |
| `git.rebase.interactive` | Interactive Rebase… | Rebase plan |
| `git.cherry-pick` | Cherry-Pick… | Commits and whether to record their origins |
| `git.sequence.continue` | Continue | None |
| `git.sequence.abort` | Abort | None |
| `git.sequence.skip` | Skip | None |
| `git.park.save` | Park Changes… | Name and selection |
| `git.park.restore` | Unpark | Entry and optional removal |
| `git.park.drop` | Drop Parked Changes | Entry |
| `git.park.import` | Import Patch… | Name and patch |
| `git.log` | Show Log | None |
| `git.history.file` | Show File History | Path |
| `git.history.folder` | Show Folder History | Path |
| `git.history.selection` | Show History for Selection | Line range |
| `git.blame` | Annotate with Blame | Path |

[Operations API](../crates/fogbow-git/src/operation.rs)

## Watching the Git directory

`GitWatcher::new(git_dir, callback)` watches HEAD, the index, refs and merge, cherry-pick,
revert and rebase markers. Pass the Git directory returned by `discover`. Linked worktrees
also watch their shared refs and packed refs. Moving the checked-out branch tip reports
a HEAD change even when HEAD remains a symbolic ref.

The callback runs on the watcher's thread after a 200 ms quiet period. Continuous writes are
reported at least once per second. Keep the callback lightweight and refresh Git state on
receipt. Dropping the watcher stops delivery and requests thread shutdown.

## Reading blobs

`read_blob(Revision::Head, path)` reads the bytes stored in the current commit.
`Revision::Index` reads the stage-zero index entry. Paths can be relative to the
worktree or absolute within it. Git treats them literally. Missing paths,
unborn HEAD and unmerged index entries without stage zero return `None`.
An empty blob returns `Some(Vec::new())`.

`read_commit_blob(oid, path)` takes a full commit ID and uses the same literal path rules.
A path with no blob at that commit returns `None`.

## Resolving conflicts

`conflict_sides(entry)` reads the three optional stage blobs. `conflict_worktree_preview(entry)` returns a three-way model and the exact bytes it read. When those bytes differ from Git’s staged preview, complete markers and common text are taken from disk.

`resolve_conflict(entry, history, expected, result)` requires the same stage IDs and working bytes. It records the pre-write bytes in Local History, atomically replaces the regular file and stages the path. If external Git changes the index or file before the final comparison, reopen the file. An external writer can still race the separate file replacement and Git staging commands. If staging fails after replacement, the old working bytes remain in Local History.

## Branch management

`remote_branches()` lists remote-tracking names and tip IDs, excluding symbolic aliases such as
`origin/HEAD`. `check_branch_name(name)` validates a literal name for local use. It rejects Git
syntax that expands to a different name. `create_branch(name, start)` switches to a new branch at
HEAD or at the specified commit. `checkout_remote(remote, branch)` creates a local branch of the
same name and configures its upstream.

`delete_branch(name, false)` uses Git’s merged-branch check and returns `DeleteOutcome::NotMerged`
if the check refuses deletion. After confirmation, `delete_branch(name, true)` can remove that
reference. Git protects branches checked out in another worktree, and the core also refuses to
delete the current branch. [Branch API](../crates/fogbow-git/src/branch.rs)

## Clone

Choose **Clone Repository** on the welcome screen or **Clone Repository…**
from the Command Palette (⇧⌘P). Enter a repository URL or local path and a
destination whose parent directory already exists. Choose a new directory
or an empty one. Select **Clone** and follow the progress in the dialog. Use
**Cancel** to stop the clone. When it finishes, choose **Open** to go through the
[folder trust flow](getting-started.md#folder-trust-and-the-language-server)
or **Not Now** to stay in the current window.

`clone(url, destination, path_env, progress, cancel)` runs on a background thread before project
trust is established. Its parent directory must exist and the destination must be absent or empty.
Git resolves relative source paths from the destination's parent. Clone disables Git's `ext`
transport and uses the same progress, cancellation and credential handling as sync. On failure or
cancellation, cleanup waits for Git to exit, removes a directory the call created, and empties a
pre-existing destination while preserving the directory itself. Open the result through the normal
project trust flow. [Clone API](../crates/fogbow-git/src/clone.rs)

## Line staging

`stage_lines(file, hunk, lines)` accepts a fresh worktree-versus-index patch.
`unstage_lines(file, hunk, lines)` accepts an index-versus-HEAD patch. Each
line index refers to its position in the original hunk, including context
rows. The operation changes only the index of a modified regular text file
with unchanged mode. Refresh the patch after a write or if the index blob
has changed. When a partial selection moves an unterminated line away from
the end of the file, the constructed blob adds its required line terminator.

## Amend

`commit_amend(message)` rewrites HEAD with the staged tree and the supplied
message. Git runs commit hooks and keeps the original parents. A message-only
amend is allowed. `head_message()` returns the full message, including embedded
newlines and lines beginning with `#`, or `None` before the first commit.
`merge_message()` reads the per-worktree `MERGE_MSG` for use with a merge
sequence.

## Calling from the UI

Use `git_read_cancellable` for a cancellable background read and pass its
`Cancel` signal into the repository call. The function returns `None` when
there is no Git session. While the workbench exists, a registered read's
completion callback receives `ReadOutcome::Done`, `Dropped` or `Cancelled`.
Only `Done` carries a result. A write completing during the read can invalidate
the result. The caller clears its in-flight state for the completed request
and retries an invalidated read if the view still needs it.

Session teardown cancels registered reads. The shutdown future waits for the
write worker and the in-flight read guards for up to two seconds. Cmd-Q,
project switch and SIGTERM use this shutdown path.

## VCS Operations

⌃V opens the numbered Git action picker. **Pull** fetches the current branch’s
upstream remote and integrates by merging, including when `pull.rebase=true`.
**Update Project** fetches all eligible remotes before integrating. Both use
the Git sync progress, cancellation and conflict handling. **Rollback Hunk**
operates on the change at the caret and is disabled when there is no change.
