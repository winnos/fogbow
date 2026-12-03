#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FrameworksScene {
    VueSfcHighlight,
    SvelteHighlight,
}

impl FrameworksScene {
    pub fn file(self) -> &'static str {
        match self {
            Self::VueSfcHighlight => "src/App.vue",
            Self::SvelteHighlight => "src/lib/Counter.svelte",
        }
    }
}
