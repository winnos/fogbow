#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FrameworksScene {
    VueSfcHighlight,
    SvelteHighlight,
    VueStatusNotInstalled,
    VueStatusUntrusted,
    SettingsFrameworks,
}

impl FrameworksScene {
    pub fn file(self) -> &'static str {
        match self {
            Self::VueSfcHighlight => "src/App.vue",
            Self::SvelteHighlight => "src/lib/Counter.svelte",
            Self::VueStatusNotInstalled | Self::VueStatusUntrusted | Self::SettingsFrameworks => {
                "src/App.vue"
            }
        }
    }
}
