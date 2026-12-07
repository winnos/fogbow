# Strict theme schema and state guard conflict

Fogbow was formerly named Tempest.

The approved design data contains `font.ui.gpui` with value `.SystemUIFont`.
The theme item requires the JSON keys unchanged, with strict named fields,
inside `crates/tempest-ui/src/state/theme/`. The approved layering guard's
fourth rule rejects any file under `crates/tempest-ui/src/state/` containing
the substring `gpui`, including a field name or serde rename string.

A pure-data reproduction requires no toolkit dependency:

```rust
pub struct UiFont { pub gpui: String }
```

It compiled with rustc (exit 0). Placed temporarily at
`crates/tempest-ui/src/state/theme-schema-probe.rs`, the real guard returned:

```text
pure-data schema rustc exit=0
layering exit=1
crates/tempest-ui/src/state/theme-schema-probe.rs:1: forbidden GUI reference
```

The full attempted schema produced the same result at its actual field:

```text
crates/tempest-ui/src/state/theme/tokens.rs:217: forbidden GUI reference
```

The probe was removed; the incomplete theme implementation was archived under
`target/foundation-evidence/theme-attempt/`, then removed from the working tree.
The committed product retains the previous green native spike and fixtures.
No string escaping, relocated schema file, renamed token, or guard exception
was used to make this check pass. The dependency/layer boundary itself is not
violated by this data field; the conflicting requirement is the literal guard.

A user decision is needed before the theme adapter can follow the strict schema:
refine the state guard to allow the specific pure-data JSON key (while still
rejecting toolkit imports/types), or approve renaming/removing that source metadata
key and update the schema contract. The current dispatch may not change either
approved contract silently.
