use crate::{
    foundation::Foundation,
    state::{
        status::{FileStatus, file_status},
        tooltip::Content,
    },
    theme_adapter::{ThemeAdapter, color, length},
};
use gpui::{prelude::*, *};

impl Foundation {
    pub(crate) fn file_status(&self) -> Option<FileStatus> {
        file_status(self.documents.active()?, &self.settings)
    }

    pub(crate) fn file_status_elements(&self, a: &ThemeAdapter) -> Vec<AnyElement> {
        let Some(status) = self.file_status() else {
            return Vec::new();
        };
        let encoding = segment("status-encoding")
            .id("status-encoding")
            .child(status.encoding);
        let encoding = if status.encoding == "Not UTF-8"
            && let Some(reason) = &status.read_only
        {
            self.tooltips.anchor(
                "status-encoding",
                Content::Text(reason.clone()),
                encoding,
                a,
            )
        } else {
            encoding
        };
        let mut elements = vec![
            segment("status-line-ending")
                .child(status.line_ending)
                .into_any_element(),
            encoding.into_any_element(),
            segment("status-indentation")
                .child(status.indentation)
                .into_any_element(),
        ];
        if let Some(reason) = status.read_only {
            elements.push(
                self.tooltips
                    .anchor(
                        "status-read-only",
                        Content::Text(reason),
                        segment("status-read-only")
                            .id("status-read-only")
                            .size(length(a.scales.metric.tab_lock))
                            .child(
                                svg()
                                    .path("icons/lock.svg")
                                    .size_full()
                                    .text_color(color(a.theme.color.text_muted)),
                            ),
                        a,
                    )
                    .into_any_element(),
            );
        }
        elements
    }
}

fn segment(id: &'static str) -> Div {
    div().debug_selector(move || id.into()).flex_shrink_0()
}
