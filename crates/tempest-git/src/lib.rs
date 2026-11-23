//! Git repository services for Tempest.

mod discover;

use std::path::PathBuf;

pub use discover::{Discovered, discover};

fn path_from_bytes(bytes: Vec<u8>) -> Result<PathBuf, std::string::FromUtf8Error> {
    #[cfg(unix)]
    {
        use std::{ffi::OsString, os::unix::ffi::OsStringExt};
        Ok(OsString::from_vec(bytes).into())
    }
    #[cfg(not(unix))]
    {
        String::from_utf8(bytes).map(PathBuf::from)
    }
}
