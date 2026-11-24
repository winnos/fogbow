#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd, Hash)]
pub struct SessionId(pub u32);

impl SessionId {
    pub const ROOT: SessionId = SessionId(0);
}
