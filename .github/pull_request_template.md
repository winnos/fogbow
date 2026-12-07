## What and why

<!-- What does this change do, and why is it needed? Link the issue if there is one. -->

## Checks run locally

- [ ] `cargo fmt --all -- --check`
- [ ] `cargo clippy --workspace -- -D clippy::disallowed_methods`
- [ ] `cargo test --offline --workspace`
- [ ] `cargo deny check licenses`
- [ ] `scripts/check-layering.sh` and `scripts/check-tokens.sh`
- [ ] `python3 scripts/test-perf.py`

## UI changes

- [ ] This is not a UI change.
- [ ] Screenshots in Squall Dark and Squall Light are attached (`scripts/shots.sh <label> <scene>`).
- [ ] Changed text fields were checked with native IME input.

## Contribution terms

- [ ] Every commit is a single-line conventional commit. If this pull request comes from a fork, every non-merge commit is signed off (`git commit -s`).
- [ ] The change contains no code copied from GPL projects and no JetBrains assets, icons or wording.
