# Git core

`tempest-git` provides synchronous Git services for a background executor. It uses the system Git CLI for reads and writes. This reuses Git's index, hooks, filters and ownership checks and avoids a native Git library or a large new dependency tree. The read API could move selected operations to gix later. The core supports local worktrees, local branch operations and reads across local branches, remote-tracking refs and tags. Submodule operations are outside its scope. [Public exports](../crates/tempest-git/src/lib.rs)

## Opening and trust

Call `discover(path)` to find the nearest worktree marker without starting Git. `Repository::open` requires an approved project and validates the canonical worktree and Git directory against Git's own output. The worktree can equal or enclose the opened project. A repository nested below it is rejected. The discovered worktree must be approved before the first Git spawn. The top level reported by Git must also be approved. `GitError::UntrustedWorktree` gives the path to show in the trust prompt. [Discovery](../crates/tempest-git/src/discover.rs) · [Repository validation](../crates/tempest-git/src/repo.rs)

Every Git spawn reloads the persisted project and worktree approvals. Git ownership failures surface as `GitError::UnsafeDirectory`. Tempest preserves Git's `safe.directory` checks. [Invocation](../crates/tempest-git/src/invoke.rs)

- Git receives literal pathspecs, the supplied `PATH`, the C locale, disabled terminal prompts, and `cat` as its pager.
- Inherited `GIT_*` variables are removed except `GIT_CONFIG_GLOBAL`, `GIT_CONFIG_SYSTEM`, `GIT_CONFIG_NOSYSTEM` and the `GIT_AUTHOR_*` and `GIT_COMMITTER_*` families.
- Read commands disable optional locks and have a 30-second timeout. Writes, including `commit`, have 120 seconds. On a write timeout the runner sends SIGTERM to the process group and allows two seconds for cleanup before SIGKILL.
- The runner cleans up the process group after the Git leader exits. Background work left in that group by hooks or fsmonitor can be terminated when the command returns. [Process runner](../crates/tempest-process/src/collect.rs)

## Status, diffs and staging

`status()` reports HEAD and tracked, untracked and conflicted paths relative to the worktree. Status and unfiltered diffs cover the opened folder when the worktree encloses it. [Status API](../crates/tempest-git/src/status.rs)

`diff(target, path)` returns `FileDiff` values with `Hunk`s from `tempest-diff`. Choose `WorktreeVsIndex` for unstaged edits, `IndexVsHead` for staged edits or `WorktreeVsHead` for their combined delta. The HEAD targets use the empty tree before the first commit. Untracked files appear in status and are omitted from diffs. The patch format uses full blob IDs and fixed prefixes and context formatting. Diff commands turn off external diff drivers and text conversion. [Diff API](../crates/tempest-git/src/diff.rs) · [Shared diff model](../crates/tempest-diff/src/lib.rs)

`stage()` and `unstage()` accept literal, worktree-relative or absolute paths. The Stage operation is available when the only worktree entries are conflicted files. Pass both `orig_path` and the new path when unstaging a rename.

Pass a current `WorktreeVsIndex` diff to `stage_hunk`, or an `IndexVsHead` diff to `unstage_hunk`. Both use a zero-based hunk number and require a modified regular text file with unchanged mode. Use whole-file staging for additions, deletions, renames and binary or mode changes. The core compares the patch's base blob ID against the index before applying the hunk. On `GitError::StalePatch`, refresh the diff and let the caller select a hunk from the new result. Index comparison and patch application use separate Git commands, so an external writer can still race them. Git applies the patch to the index and keeps the working file intact. [Staging API](../crates/tempest-git/src/stage.rs)

## Commits and branches

`commit(message)` commits the index and runs configured hooks. It reports success from that command. Call `status()` to read the branch's current HEAD separately. It submits the message on stdin with verbatim cleanup. Signing and hooks run under the write timeout. A timed-out checkout can have updated files before Git stopped. Refresh status after a timeout. [Commit API](../crates/tempest-git/src/commit.rs)

`branches()` lists local names and object IDs and marks the current branch. None is marked under detached HEAD. An unborn branch has no ref to list. `switch(name)` accepts existing local branches and surfaces Git's refusal to overwrite local changes. [Branch API](../crates/tempest-git/src/branch.rs)

## Conflict views

`conflict_regions(path)` parses complete conflict blocks from the working file, so it reflects manual edits and partial resolutions. `parse_conflict_markers` recognizes merge, diff3 and zdiff3 markers, keeps LF and CRLF in the content, and returns unfinished blocks as common text. Conflict payloads omit the marker lines. For the working file, `conflict-marker-size` comes from Git attributes and defaults to seven.

`conflict_three_way(entry)` uses the object IDs from an `Entry::Conflicted` status entry. Stage 1 is the base, stage 2 is ours (HEAD), and stage 3 is theirs. During a rebase, ours refers to the upstream side onto which commits are being replayed. A both-modified conflict with three text blobs yields `ThreeWay::Regions` from a diff3 preview made in a temporary directory outside the worktree. Other conflict kinds and blobs containing NUL yield `ThreeWay::Sides` with the available whole-file contents. The preview leaves the working file and index intact. [Conflict API](../crates/tempest-git/src/conflict.rs)

## Commit log

`log(LogQuery)` walks from HEAD, from HEAD plus all branch and tag refs, or from explicitly named refs. It returns commit summaries in topological order with a lane, row width and edges to parent and through lanes. `log_more` resumes from the opaque cursor, which keeps the original start commits and lane state. Git supplies the ref decorations when each page is read. Paging re-walks history, and later pages can get slower on repositories without a commit-graph file. Log reads use the 30-second timeout. [Commit log API](../crates/tempest-git/src/log.rs) · [Lane assignment](../crates/tempest-git/src/graph.rs)

## History

`file_history` follows a file across renames with Git's `--follow`. Some merges can obscure a rename. File history includes combined changes introduced by merge resolutions and pages over commits that produced a path change. Folder history shows merge changes relative to the first parent. `folder_history` returns one entry per changed path in the folder, so its page limit counts commits and a page can contain several entries for one commit. Paths are relative to the worktree.

`range_history` takes a one-based inclusive range in the working file, maps the unchanged lines to HEAD, and uses `git log -L` to return historical hunks. Added and changed working lines set `uncommitted`. Deleted lines between surviving selected lines do not contribute their own history. An entirely uncommitted selection has no history entries. A merge emitted by Git without a patch still occupies one entry, with the requested path and no hunks. Git's line walk can be slow on long histories. [History API](../crates/tempest-git/src/history.rs)

## Blame

`blame` returns a commit table and one record per attributed line. A line refers to the table by index and stores its original line number, final line number and content. Pass a full commit ID for a historical view or supply bytes for an unsaved buffer. Combining both options returns a `GitError` before Git starts. Whitespace and move options correspond to Git's `-w`, `-M` and `-C`. Git's all-zero ID marks uncommitted lines. When present, the previous commit and path support a follow-up blame. Blame uses a 120-second timeout. [Blame API](../crates/tempest-git/src/blame.rs)

## Stashes

The stack is shared across the repository's worktrees. `stash_save` saves changes across the entire worktree, including outside the opened project folder. With `include_untracked`, Git removes the saved untracked files and can remove directories that become empty. If this removes the opened project directory, the next trust check fails. Open the containing worktree to list and restore the saved entry. Concurrent saves can cause the returned entry to refer to another session's save.

Apply, pop and drop take a stash commit ID. Apply returns the conflicting paths when Git leaves conflicts. Pop leaves the entry on a conflict. After a clean apply with an unsuccessful drop, pop returns `dropped: false` and the reason in `drop_error`. A stale drop includes the dropped ID and restore status so callers can recover without applying again.

Drop re-reads the stack before dropping by index and checks Git's reported commit ID afterwards. If a concurrent change caused Git to drop a different entry, Tempest attempts to restore it once and returns `StaleStash` with the dropped ID and restore status. A restored entry moves to `stash@{0}`. To recover a dropped commit after an unsuccessful restore, run `git stash store -m "<message>" <oid>` while the object is still available. [Stash API](../crates/tempest-git/src/stash.rs)

## Operations

`operations()` enumerates the stable IDs and English labels. Obtain a snapshot with `operation_context`, which reads worktree status, local branches, stashes and whether a merge is in progress. Commit is available during a merge even when the index matches HEAD, once all conflicts are resolved. `available` works entirely from that snapshot and spawns no Git process. Pass a typed `OperationRequest` to `execute` for the corresponding outcome.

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
| `git.log` | Show Log | None |
| `git.history.file` | Show File History | Path |
| `git.history.folder` | Show Folder History | Path |
| `git.history.selection` | Show History for Selection | Line range |
| `git.blame` | Annotate with Blame | Path |

[Operations API](../crates/tempest-git/src/operation.rs)
