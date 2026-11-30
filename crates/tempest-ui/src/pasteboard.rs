use objc2::rc::Retained;
use objc2_app_kit::NSPasteboard;
use objc2_foundation::NSString;

use crate::clipboard_history::{PRIVATE_PASTEBOARD_TYPES, PasteboardProbe};

struct NativeProbe(Retained<NSPasteboard>);

impl PasteboardProbe for NativeProbe {
    fn change_count(&self) -> Option<i64> {
        Some(self.0.changeCount() as i64)
    }

    fn private_marked(&self) -> bool {
        self.0.types().is_some_and(|types| {
            PRIVATE_PASTEBOARD_TYPES
                .iter()
                .any(|kind| types.containsObject(&NSString::from_str(kind)))
        })
    }
}

pub fn native() -> Box<dyn PasteboardProbe> {
    Box::new(NativeProbe(NSPasteboard::generalPasteboard()))
}
