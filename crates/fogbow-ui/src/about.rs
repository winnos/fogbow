use crate::{foundation::Foundation, state::BRAND_MARK_PATH};

impl Foundation {
    pub fn about_dialog_visible(&self) -> bool {
        self.dialog
            .as_ref()
            .is_some_and(|dialog| dialog.glyph == BRAND_MARK_PATH)
    }
}
