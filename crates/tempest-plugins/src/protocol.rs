pub const PROTOCOL_VERSION: u32 = 1;
pub const CAPABILITY_DENIED: i64 = -32010;
pub(crate) const HOST_BUSY: i64 = -32011;
pub(crate) const NOT_ADMITTED: i64 = -32012;

pub(crate) const INITIALIZE: &str = "initialize";
pub(crate) const INITIALIZED: &str = "initialized";
pub(crate) const SHUTDOWN: &str = "shutdown";
pub(crate) const EXIT: &str = "exit";
pub(crate) const SHOW_NOTIFICATION: &str = "host/showNotification";
pub(crate) const EXECUTE_COMMAND: &str = "command/execute";
