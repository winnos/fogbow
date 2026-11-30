use crate::{
    foundation::Foundation,
    state::{lsp::Environment, server_memory},
};

pub(crate) struct Host {
    pub(crate) override_mb: Option<u32>,
}

impl Host {
    pub(crate) fn new() -> Self {
        let value = std::env::var("TEMPEST_TSSERVER_MAX_MEMORY_MB").ok();
        Self {
            override_mb: server_memory::env_override(value.as_deref()),
        }
    }
}

impl Foundation {
    pub(crate) fn session_environment(&self) -> Environment {
        let mut environment = self.lsp_environment.clone();
        environment.memory_mb = server_memory::start_limit(
            self.server_memory.override_mb,
            self.settings.typescript_max_memory,
        );
        environment
    }
}
