//! A macOS idle system sleep assertion scoped to its owner.

use std::io;

#[cfg(target_os = "macos")]
pub use macos::IdleSleepAssertion;

#[cfg(not(target_os = "macos"))]
pub struct IdleSleepAssertion {
    _private: (),
}

#[cfg(not(target_os = "macos"))]
impl IdleSleepAssertion {
    pub fn hold(_name: &str) -> io::Result<Self> {
        Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "Idle-sleep assertions are only available on macOS",
        ))
    }
}

#[cfg(target_os = "macos")]
mod macos {
    use super::io;
    use std::ffi::{CStr, CString, c_char, c_void};
    use std::ptr::{NonNull, null};

    #[link(name = "IOKit", kind = "framework")]
    unsafe extern "C" {
        fn IOPMAssertionCreateWithName(
            assertion_type: *const c_void,
            level: u32,
            name: *const c_void,
            id: *mut u32,
        ) -> i32;
        fn IOPMAssertionRelease(id: u32) -> i32;
    }

    #[link(name = "CoreFoundation", kind = "framework")]
    unsafe extern "C" {
        fn CFStringCreateWithCString(
            allocator: *const c_void,
            string: *const c_char,
            encoding: u32,
        ) -> *mut c_void;
        fn CFRelease(object: *const c_void);
    }

    struct CfString(NonNull<c_void>);

    impl CfString {
        fn new(value: &CStr) -> io::Result<Self> {
            const UTF8: u32 = 0x0800_0100;
            // SAFETY: The input is NUL-terminated and null selects the default allocator.
            let string = unsafe { CFStringCreateWithCString(null(), value.as_ptr(), UTF8) };
            NonNull::new(string)
                .map(Self)
                .ok_or_else(|| io::Error::other("Could not create a power assertion string"))
        }
    }

    impl Drop for CfString {
        fn drop(&mut self) {
            // SAFETY: The successful Create returned one owned reference.
            unsafe { CFRelease(self.0.as_ptr()) };
        }
    }

    /// Prevents idle system sleep while this value is alive.
    pub struct IdleSleepAssertion(u32);

    impl IdleSleepAssertion {
        pub fn hold(name: &str) -> io::Result<Self> {
            const ASSERTION_LEVEL_ON: u32 = 255;
            let name = CString::new(name)
                .map_err(|error| io::Error::new(io::ErrorKind::InvalidInput, error))?;
            let name = CfString::new(&name)?;
            let assertion_type = CfString::new(c"PreventUserIdleSystemSleep")?;
            let mut id = 0;
            // SAFETY: Both strings are live CFStrings and id is a writable assertion ID.
            let result = unsafe {
                IOPMAssertionCreateWithName(
                    assertion_type.0.as_ptr(),
                    ASSERTION_LEVEL_ON,
                    name.0.as_ptr(),
                    &mut id,
                )
            };
            if result == 0 {
                Ok(Self(id))
            } else {
                Err(io::Error::other(format!(
                    "Could not hold a power assertion (IOKit error {result:#010x})"
                )))
            }
        }
    }

    impl Drop for IdleSleepAssertion {
        fn drop(&mut self) {
            // SAFETY: This value owns the ID returned by a successful create.
            unsafe { IOPMAssertionRelease(self.0) };
        }
    }
}
