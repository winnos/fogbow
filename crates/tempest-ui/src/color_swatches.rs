use crate::{
    foundation::Foundation,
    state::documents::DocumentId,
    theme_adapter::{ThemeAdapter, color, length},
};
use gpui::{BorderStyle, Bounds, Context, Pixels, Window, fill, point, quad, size};
use tempest_syntax::color::Rgba;

impl Foundation {
    pub fn swatches_settled(&self) -> bool {
        self.documents
            .active()
            .is_none_or(|doc| doc.syntax.swatches_settled(doc.version))
    }

    pub(crate) fn request_color_swatches(&mut self, id: DocumentId, cx: &mut Context<Self>) {
        let Some(doc) = self.documents.get_mut(id) else {
            return;
        };
        let Some(buffer) = doc
            .buffer
            .as_ref()
            .filter(|_| doc.mode.language_features_enabled())
        else {
            return;
        };
        let Some(scan) = doc.syntax.request_swatches(buffer, doc.version) else {
            return;
        };
        // Stylesheet highlighting can finish at its own pace while the swatch
        // scan follows the moving viewport on the shared tree.
        let task = cx.background_executor().spawn(async move {
            let _profile = crate::measurement::WorkSpan::new("syntax.swatches");
            scan.run()
        });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |this, cx| {
                let Some(doc) = this.documents.get_mut(id) else {
                    return;
                };
                if doc.syntax.swatches.finish(result, doc.version) {
                    cx.notify();
                }
                this.request_color_swatches(id, cx);
            });
        })
        .detach();
    }
}

pub(crate) fn paint(bounds: Bounds<Pixels>, rgba: Rgba, a: &ThemeAdapter, window: &mut Window) {
    let colors = &a.theme.color;
    if rgba.alpha < 1. {
        window.paint_quad(fill(bounds, color(colors.editor_swatch_checker_light)));
        let half = bounds.size.width / 2.;
        let dark = color(colors.editor_swatch_checker_dark);
        for offset in [(half, length(0.)), (length(0.), half)] {
            let origin = bounds.origin + point(offset.0, offset.1);
            window.paint_quad(fill(Bounds::new(origin, size(half, half)), dark));
        }
    }
    window.paint_quad(quad(
        bounds,
        length(0.),
        gpui::Rgba {
            r: rgba.red as f32,
            g: rgba.green as f32,
            b: rgba.blue as f32,
            a: rgba.alpha as f32,
        },
        length(a.scales.border.hairline),
        color(colors.editor_swatch_border),
        BorderStyle::Solid,
    ));
}

#[cfg(test)]
pub(crate) fn painted_bounds(window: &Window, a: &ThemeAdapter) -> Vec<Bounds<gpui::ScaledPixels>> {
    let border = color(a.theme.color.editor_swatch_border);
    let mut squares = Vec::new();
    for quad in window.painted_quads() {
        // GPUI clips a fully transparent fill's border into strips with the same full bounds.
        if quad.border_color == border && !squares.contains(&quad.bounds) {
            squares.push(quad.bounds);
        }
    }
    squares
}
