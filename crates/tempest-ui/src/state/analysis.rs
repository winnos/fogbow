//! Per-project policy for passive analysis and visible diagnostics.
use super::{
    diagnostics::{Diagnostic, Diagnostics},
    documents::Document,
    eslint::ESLINT_SERVER,
    json::JSON_SERVER,
};
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, HashSet},
    path::Path,
    sync::Arc,
};
use tempest_lsp::lifecycle::ServerId;

pub const SYNTAX_SERVER: ServerId = ServerId(u64::MAX - 2);

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Level {
    None,
    Syntax,
    #[default]
    All,
}

#[derive(Clone, Copy, Debug)]
pub enum Passive {
    InlayHints,
    UsageHighlight,
    IntentionProbe,
    EslintLint,
    JsonSchema,
    AutoCompletion,
    PointerHover,
    AutoSignature,
    OutlineOnEdit,
    ProjectErrors,
    EslintConfigReload,
    FileWatchers,
    CodeStyle,
    GitBlame,
    TailwindUnknownClass,
    StylelintLint,
    TodoIndex,
    CodeVision,
    NpmHints,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Source {
    Server,
    Eslint,
    Json,
    Syntax,
}

pub fn source(server: ServerId) -> Source {
    match server {
        ESLINT_SERVER => Source::Eslint,
        JSON_SERVER => Source::Json,
        SYNTAX_SERVER => Source::Syntax,
        _ => Source::Server,
    }
}

pub fn covers(path: &Path) -> bool {
    tempest_syntax::language_for_path(path).is_some_and(|language| {
        matches!(language.id, "typescript" | "tsx" | "javascript")
            || tempest_syntax::is_json_family(language.id)
    })
}

#[derive(Default)]
pub struct AnalysisPolicy {
    power_save: bool,
    levels: BTreeMap<String, (Level, u64)>,
    revision: u64,
}

impl AnalysisPolicy {
    pub fn power_save(&self) -> bool {
        self.power_save
    }

    pub fn set_power_save(&mut self, on: bool) -> bool {
        if self.power_save == on {
            return false;
        }
        self.power_save = on;
        self.revision += 1;
        true
    }

    pub fn level(&self, relative: &str) -> Level {
        #[cfg(test)]
        POLICY_LEVEL_LOOKUPS.set(POLICY_LEVEL_LOOKUPS.get() + 1);
        self.levels
            .get(relative)
            .map_or(Level::All, |&(level, _)| level)
    }

    pub fn set_level(&mut self, relative: &str, level: Level) -> bool {
        if self.level(relative) == level {
            return false;
        }
        self.revision += 1;
        if level == Level::All {
            self.levels.remove(relative);
        } else {
            self.levels
                .insert(relative.to_owned(), (level, self.revision));
        }
        true
    }

    pub fn effective(&self, relative: &str) -> Level {
        let level = self.level(relative);
        if self.power_save {
            level.min(Level::Syntax)
        } else {
            level
        }
    }

    pub fn renamed(&mut self, from: &str, to: &str) {
        if from == to {
            return;
        }
        let mut moved = Vec::new();
        self.levels
            .retain(|key, &mut entry| match key.strip_prefix(from) {
                Some(suffix) if suffix.is_empty() || suffix.starts_with('/') => {
                    moved.push((format!("{to}{suffix}"), entry));
                    false
                }
                _ => true,
            });
        if !moved.is_empty() {
            self.levels.extend(moved);
            self.revision += 1;
        }
    }

    pub fn revision(&self) -> u64 {
        self.revision
    }

    /// Snapshot non-default levels from oldest to newest for persistence.
    pub fn levels(&self) -> Vec<(String, Level)> {
        let mut ordered: Vec<_> = self.levels.iter().collect();
        ordered.sort_unstable_by_key(|(_, (_, sequence))| *sequence);
        ordered
            .into_iter()
            .map(|(path, &(level, _))| (path.clone(), level))
            .collect()
    }
}

#[cfg(test)]
thread_local! {
    static POLICY_LEVEL_LOOKUPS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

#[cfg(test)]
pub(crate) fn policy_level_lookups() -> usize {
    POLICY_LEVEL_LOOKUPS.get()
}

pub fn allows(passive: Passive, effective: Level, power_save: bool) -> bool {
    match passive {
        Passive::InlayHints
        | Passive::UsageHighlight
        | Passive::IntentionProbe
        | Passive::EslintLint
        | Passive::JsonSchema => effective == Level::All,
        Passive::AutoCompletion
        | Passive::PointerHover
        | Passive::AutoSignature
        | Passive::OutlineOnEdit
        | Passive::ProjectErrors
        | Passive::EslintConfigReload
        | Passive::FileWatchers
        | Passive::CodeStyle => !power_save,
        Passive::GitBlame => !power_save,
        Passive::TailwindUnknownClass => effective == Level::All && !power_save,
        Passive::StylelintLint => effective == Level::All && !power_save,
        Passive::TodoIndex => !power_save,
        Passive::CodeVision => effective == Level::All,
        Passive::NpmHints => !power_save,
    }
}

pub fn shows(effective: Level, source: Source, typescript_published: bool) -> bool {
    match effective {
        Level::None => false,
        Level::Syntax => matches!(source, Source::Syntax | Source::Json),
        Level::All => source != Source::Syntax || !typescript_published,
    }
}

#[cfg(test)]
mod tests {
    use super::{
        AnalysisPolicy, Level, Passive, SYNTAX_SERVER, Source, allows, covers, shows, source,
    };
    use std::path::Path;
    use tempest_lsp::lifecycle::ServerId;

    #[test]
    fn effective_level_is_capped_by_power_save_and_never_raised() {
        let mut policy = AnalysisPolicy::default();
        assert_eq!(Level::default(), Level::All);
        assert!(!policy.power_save());
        assert!(policy.set_level("src/syntax.ts", Level::Syntax));
        assert!(policy.set_level("src/none.ts", Level::None));
        assert_eq!(policy.effective("src/all.ts"), Level::All);
        assert_eq!(policy.effective("src/syntax.ts"), Level::Syntax);
        assert_eq!(policy.effective("src/none.ts"), Level::None);

        let revision = policy.revision();
        assert!(policy.set_power_save(true));
        assert!(policy.power_save());
        assert_eq!(policy.revision(), revision + 1);
        assert!(!policy.set_power_save(true));
        assert_eq!(policy.revision(), revision + 1);
        assert_eq!(policy.effective("src/all.ts"), Level::Syntax);
        assert_eq!(policy.effective("src/syntax.ts"), Level::Syntax);
        assert_eq!(policy.effective("src/none.ts"), Level::None);
        assert!(policy.set_power_save(false));
        assert_eq!(policy.effective("src/all.ts"), Level::All);
    }

    #[test]
    fn every_passive_producer_follows_the_gating_table() {
        use Passive::*;
        // Columns are All, Syntax, None with Power Save off, then the same with it on.
        let states = [
            (Level::All, false),
            (Level::Syntax, false),
            (Level::None, false),
            (Level::All, true),
            (Level::Syntax, true),
            (Level::None, true),
        ];
        let table = [
            (InlayHints, [true, false, false, true, false, false]),
            (UsageHighlight, [true, false, false, true, false, false]),
            (IntentionProbe, [true, false, false, true, false, false]),
            (EslintLint, [true, false, false, true, false, false]),
            (JsonSchema, [true, false, false, true, false, false]),
            (AutoCompletion, [true, true, true, false, false, false]),
            (PointerHover, [true, true, true, false, false, false]),
            (AutoSignature, [true, true, true, false, false, false]),
            (OutlineOnEdit, [true, true, true, false, false, false]),
            (ProjectErrors, [true, true, true, false, false, false]),
            (EslintConfigReload, [true, true, true, false, false, false]),
            (FileWatchers, [true, true, true, false, false, false]),
            (CodeStyle, [true, true, true, false, false, false]),
            (
                TailwindUnknownClass,
                [true, false, false, false, false, false],
            ),
            (StylelintLint, [true, false, false, false, false, false]),
            (CodeVision, [true, false, false, true, false, false]),
        ];
        for (producer, expected) in table {
            for ((level, power_save), allowed) in states.into_iter().zip(expected) {
                assert_eq!(
                    allows(producer, level, power_save),
                    allowed,
                    "{producer:?} at {level:?}, power save {power_save}",
                );
            }
        }
    }

    #[test]
    fn each_source_is_shown_or_held_per_level() {
        assert_eq!(SYNTAX_SERVER, ServerId(u64::MAX - 2));
        // Columns are All, Syntax, None before the TypeScript publish, then after it.
        let states = [
            (Level::All, false),
            (Level::Syntax, false),
            (Level::None, false),
            (Level::All, true),
            (Level::Syntax, true),
            (Level::None, true),
        ];
        let table = [
            (
                ServerId(1),
                Source::Server,
                [true, false, false, true, false, false],
            ),
            (
                super::ESLINT_SERVER,
                Source::Eslint,
                [true, false, false, true, false, false],
            ),
            (
                crate::state::json::JSON_SERVER,
                Source::Json,
                [true, true, false, true, true, false],
            ),
            (
                SYNTAX_SERVER,
                Source::Syntax,
                [true, true, false, false, true, false],
            ),
        ];
        for (server, diagnostics, expected) in table {
            assert_eq!(source(server), diagnostics);
            for ((level, published), shown) in states.into_iter().zip(expected) {
                assert_eq!(
                    shows(level, diagnostics, published),
                    shown,
                    "{diagnostics:?} at {level:?}, TypeScript published {published}",
                );
            }
        }
    }

    #[test]
    fn a_level_set_back_to_all_problems_removes_its_entry() {
        let mut policy = AnalysisPolicy::default();
        assert!(policy.set_level("file.ts", Level::Syntax));
        assert!(!policy.set_level("file.ts", Level::Syntax));
        assert_eq!(policy.revision(), 1);
        assert_eq!(policy.levels(), [("file.ts".into(), Level::Syntax)]);
        assert!(policy.set_level("file.ts", Level::All));
        assert_eq!(policy.level("file.ts"), Level::All);
        assert!(policy.levels().is_empty());
        assert!(!policy.set_level("file.ts", Level::All));
        assert_eq!(policy.revision(), 2);
    }

    #[test]
    fn renaming_a_file_or_a_folder_moves_its_levels() {
        let mut policy = AnalysisPolicy::default();
        policy.set_level("src/a.ts", Level::Syntax);
        policy.set_level("src/sub/b.ts", Level::None);
        policy.set_level("src-old/c.ts", Level::Syntax);
        policy.set_level("dest/renamed.ts", Level::None);

        policy.renamed("src/a.ts", "src/renamed.ts");
        assert_eq!(policy.level("src/a.ts"), Level::All);
        assert_eq!(policy.level("src/renamed.ts"), Level::Syntax);
        policy.renamed("src", "dest");
        assert_eq!(policy.level("src/renamed.ts"), Level::All);
        assert_eq!(policy.level("src/sub/b.ts"), Level::All);
        assert_eq!(
            policy.levels(),
            [
                ("dest/renamed.ts".into(), Level::Syntax),
                ("dest/sub/b.ts".into(), Level::None),
                ("src-old/c.ts".into(), Level::Syntax),
            ]
        );
        assert_eq!(policy.revision(), 6);
        policy.renamed("missing", "new");
        policy.renamed("dest", "dest");
        assert_eq!(policy.revision(), 6);
    }

    #[test]
    fn only_script_and_json_files_are_covered() {
        for path in [
            "a.ts", "a.tsx", "a.mts", "a.cts", "a.js", "a.jsx", "a.mjs", "a.cjs", "a.json",
            "a.jsonc", "a.json5", ".babelrc",
        ] {
            assert!(covers(Path::new(path)), "{path}");
        }
        for path in [
            "a.rs", "a.md", "a.css", "a.html", "a.yaml", "a.ts.bak", "README",
        ] {
            assert!(!covers(Path::new(path)), "{path}");
        }
    }
}

#[derive(Default)]
pub struct Cached {
    pub effective: Level,
    pub power_save: bool,
    pub published: bool,
    pub revision: u64,
    pub(crate) path: Option<std::path::PathBuf>,
}

impl Cached {
    fn shows(&self, server: ServerId) -> bool {
        shows(self.effective, source(server), self.published)
    }
}

impl Document {
    pub(crate) fn diagnostic_store(&mut self, server: ServerId) -> &mut Diagnostics {
        if self.analysis.shows(server) {
            &mut self.diagnostics
        } else {
            &mut self.held
        }
    }

    pub(crate) fn redistribute_diagnostics(&mut self) {
        let servers: HashSet<_> = self
            .diagnostics
            .entries
            .iter()
            .chain(self.held.entries.iter())
            .map(|entry| entry.server)
            .collect();
        for server in servers {
            let (from, to) = if self.analysis.shows(server) {
                (&mut self.held, &mut self.diagnostics)
            } else {
                (&mut self.diagnostics, &mut self.held)
            };
            to.absorb(from.take_server(server));
        }
    }
}

impl Diagnostics {
    fn take_server(&mut self, server: ServerId) -> Vec<Diagnostic> {
        if !self.entries.iter().any(|entry| entry.server == server) {
            return Vec::new();
        }
        self.revision = self.revision.wrapping_add(1);
        Arc::make_mut(&mut self.entries)
            .extract_if(.., |entry| entry.server == server)
            .collect()
    }

    fn absorb(&mut self, entries: Vec<Diagnostic>) {
        if entries.is_empty() {
            return;
        }
        let combined = Arc::make_mut(&mut self.entries);
        combined.extend(entries);
        combined.sort_by_key(|entry| (entry.range.start, entry.severity, entry.server.0));
        self.revision = self.revision.wrapping_add(1);
    }
}

#[cfg(test)]
#[test]
fn git_blame_is_paused_by_power_save() {
    assert!(allows(Passive::GitBlame, Level::All, false));
    assert!(!allows(Passive::GitBlame, Level::All, true));
}
