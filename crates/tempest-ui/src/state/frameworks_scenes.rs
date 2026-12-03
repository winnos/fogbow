#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FrameworksScene {
    VueSfcHighlight,
    SvelteHighlight,
    VueStatusNotInstalled,
    VueStatusUntrusted,
    SettingsFrameworks,
    VueCompletion,
    VueDiagnostics,
    VueHover,
    AngularTemplateCompletion,
    AngularInlineTemplateDiagnostics,
    SvelteCompletion,
    SvelteDiagnostics,
    SvelteKitRouteMarkers,
    SvelteServerLive,
    VueStructure,
    WatchersRunConsole,
    WatchersLive,
    AngularRunConfigs,
    WatchersSettingsList,
    WatchersSettingsEditor,
    WatchersSettingsTelex,
    WatchersSettingsValidation,
    WatchersErrorStatus,
    WatchersPaused,
    AliasImportCompletion,
    SettingsManualAlias,
    AliasFindUsages,
    AliasProjectErrors,
    NpmHintsInlay,
    NpmHintsHover,
    NpmUpgradeIntention,
    NpmCandidateHover,
    NpmCandidateFix,
}

impl FrameworksScene {
    pub fn file(self) -> &'static str {
        match self {
            Self::VueSfcHighlight => "src/App.vue",
            Self::SvelteHighlight => "src/lib/Counter.svelte",
            Self::VueStatusNotInstalled | Self::VueStatusUntrusted => "src/App.vue",
            Self::VueCompletion | Self::VueDiagnostics | Self::VueHover => "src/App.vue",
            Self::AngularTemplateCompletion => "src/app/hero.component.html",
            Self::AngularInlineTemplateDiagnostics => "src/app/app.component.ts",
            Self::SvelteCompletion | Self::SvelteDiagnostics | Self::SvelteServerLive => {
                "src/lib/Counter.svelte"
            }
            Self::SvelteKitRouteMarkers => "src/routes/blog/[slug]/+page.svelte",
            Self::VueStructure => "src/App.vue",
            Self::WatchersRunConsole | Self::WatchersLive => "styles/app.scss",
            Self::AngularRunConfigs => "src/app/app.component.ts",
            Self::WatchersSettingsList
            | Self::WatchersSettingsEditor
            | Self::WatchersSettingsTelex
            | Self::WatchersSettingsValidation => "styles/app.scss",
            Self::WatchersErrorStatus | Self::WatchersPaused => "styles/app.scss",
            Self::SettingsFrameworks | Self::AliasImportCompletion | Self::SettingsManualAlias => {
                "src/main.ts"
            }
            Self::AliasFindUsages => "src/components/Button.ts",
            Self::AliasProjectErrors => "src/main.ts",
            Self::NpmHintsInlay | Self::NpmHintsHover | Self::NpmUpgradeIntention => "package.json",
            Self::NpmCandidateHover | Self::NpmCandidateFix => "package.json",
        }
    }

    pub fn watcher_settings(self) -> bool {
        matches!(
            self,
            Self::WatchersSettingsList
                | Self::WatchersSettingsEditor
                | Self::WatchersSettingsTelex
                | Self::WatchersSettingsValidation
        )
    }

    pub fn watcher_status(self) -> bool {
        matches!(self, Self::WatchersErrorStatus | Self::WatchersPaused)
    }

    pub fn requires_watcher_trust(self) -> bool {
        self.watcher_settings() || self.watcher_status()
    }

    pub fn alias_scene(self) -> bool {
        matches!(
            self,
            Self::SettingsFrameworks
                | Self::AliasImportCompletion
                | Self::SettingsManualAlias
                | Self::AliasFindUsages
                | Self::AliasProjectErrors
        )
    }

    pub fn npm_scene(self) -> bool {
        matches!(
            self,
            Self::NpmHintsInlay
                | Self::NpmHintsHover
                | Self::NpmUpgradeIntention
                | Self::NpmCandidateHover
                | Self::NpmCandidateFix
        )
    }
}
