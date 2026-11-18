# Tempest TypeScript fixture

Run `./prepare.sh` locally. Dependencies are exact-pinned in package.json and package-lock.json; no global tools are installed. Generated performance files and stress entries are ignored. Every manual editor check uses a fresh copy with spaces and Vietnamese letters in its path.

`src/session/store.ts` is byte-for-byte the approved mock CODE constant, including its intentionally truncated ending. The two-diagnostic scene check is deferred to the diagnostics item; the incomplete mock excerpt also produces syntax diagnostics and needs a design ruling before that check can pass. Additional root files, `src/environment.d.ts`, `src/util/log.ts`, and `src/components/session-view.tsx` support fixture checks and differ from the illustrative mock tree.
