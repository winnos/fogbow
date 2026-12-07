use crate::{
    foundation::Foundation,
    state::{
        json::SchemaStatus,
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
            if let Some(python) = self.python_status(a) {
                return self
                    .watcher_status(a)
                    .into_iter()
                    .chain(Some(python))
                    .map(IntoElement::into_any_element)
                    .collect();
            }
            if let Some(watcher) = self.watcher_status(a) {
                return vec![watcher.into_any_element()];
            }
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
        if let Some(schema) = self
            .documents
            .active
            .and_then(|id| self.json_status_for(id))
        {
            let label = segment("status-schema")
                .id("status-schema")
                .max_w(length(a.scales.metric.tab_max_width))
                .text_ellipsis()
                .when(matches!(schema, SchemaStatus::Offline { .. }), |label| {
                    label.text_color(color(a.theme.color.status_schema_unavailable))
                })
                .child(schema.label());
            let label = if let Some(tooltip) = schema.tooltip() {
                self.tooltips
                    .anchor("status-schema", Content::Text(tooltip), label, a)
            } else {
                label
            };
            elements.push(label.into_any_element());
        }
        elements.extend(self.web_server_status(a).map(IntoElement::into_any_element));
        elements.extend(self.watcher_status(a).map(IntoElement::into_any_element));
        elements.extend(self.python_status(a).map(IntoElement::into_any_element));
        elements
    }
}

fn segment(id: &'static str) -> Div {
    div().debug_selector(move || id.into()).flex_shrink_0()
}
