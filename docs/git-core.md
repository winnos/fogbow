# Git core

`tempest-git` provides synchronous Git services for a background executor. It uses the system Git CLI for reads and writes. This reuses Git's index, hooks, filters and ownership checks and avoids a native Git library or a large new dependency tree. The read API could move selected operations to gix later. The core supports local worktrees and local branches. Submodule operations are outside its scope. [Public exports](../crates/tempest-git/src/lib.rs)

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

`stage()` and `unstage()` accept literal, worktree-relative or absolute paths. Pass both `orig_path` and the new path when unstaging a rename.

Pass a current `WorktreeVsIndex` diff to `stage_hunk`, or an `IndexVsHead` diff to `unstage_hunk`. Both use a zero-based hunk number and require a modified regular text file with unchanged mode. Use whole-file staging for additions, deletions, renames and binary or mode changes. The core compares the patch's base blob ID against the index before applying the hunk. On `GitError::StalePatch`, refresh the diff and let the caller select a hunk from the new result. Index comparison and patch application use separate Git commands, so an external writer can still race them. Git applies the patch to the index and keeps the working file intact. [Staging API](../crates/tempest-git/src/stage.rs)

## Commits and branches

`commit(message)` commits the index and runs configured hooks. It reports success from that command. Call `status()` to read the branch's current HEAD separately. It submits the message on stdin with verbatim cleanup. Signing and hooks run under the write timeout. A timed-out checkout can have updated files before Git stopped. Refresh status after a timeout. [Commit API](../crates/tempest-git/src/commit.rs)

`branches()` lists local names and object IDs and marks the current branch. None is marked under detached HEAD. An unborn branch has no ref to list. `switch(name)` accepts existing local branches and surfaces Git's refusal to overwrite local changes. [Branch API](../crates/tempest-git/src/branch.rs)

## Conflict views

`conflict_regions(path)` parses complete conflict blocks from the working file, so it reflects manual edits and partial resolutions. `parse_conflict_markers` recognizes merge, diff3 and zdiff3 markers, keeps LF and CRLF in the content, and returns unfinished blocks as common text. Conflict payloads omit the marker lines. For the working file, `conflict-marker-size` comes from Git attributes and defaults to seven.

`conflict_three_way(entry)` uses the object IDs from an `Entry::Conflicted` status entry. Stage 1 is the base, stage 2 is ours (HEAD), and stage 3 is theirs. During a rebase, ours refers to the upstream side onto which commits are being replayed. A both-modified conflict with three text blobs yields `ThreeWay::Regions` from a diff3 preview made in a temporary directory outside the worktree. Other conflict kinds and blobs containing NUL yield `ThreeWay::Sides` with the available whole-file contents. The preview leaves the working file and index intact. [Conflict API](../crates/tempest-git/src/conflict.rs)
