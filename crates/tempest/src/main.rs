use gpui::{
    App, AppContext, Bounds, Context, Entity, IntoElement, ParentElement, Render, Styled,
    TitlebarOptions, Window, WindowBounds, WindowOptions, div, px, size,
};
use gpui_component::{
    Root,
    list::ListItem,
    tree::{TreeItem, TreeState, tree},
};
use std::time::Instant;

struct Spike {
    tree: Entity<TreeState>,
    started: Instant,
    first: bool,
}

impl Render for Spike {
    fn render(&mut self, window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        if self.first {
            self.first = false;
            let started = self.started;
            window.on_next_frame(move |window, _| {
                eprintln!(
                    "spike-first-frame elapsed_ms={:.3} scale={} bounds={:?} appearance={:?}",
                    started.elapsed().as_secs_f64() * 1000.,
                    window.scale_factor(),
                    window.viewport_size(),
                    window.appearance()
                );
            });
        }
        div()
            .size_full()
            .flex()
            .flex_col()
            .bg(gpui::rgb(0x171c26))
            .text_color(gpui::rgb(0xe0e5ef))
            .font_family(".SystemUIFont")
            .child(
                div()
                    .h(px(48.))
                    .pl(px(90.))
                    .child("Tempest — native foundation probe"),
            )
            .child(
                div()
                    .h(px(200.))
                    .child(tree(&self.tree, |ix, entry, _, _, _| {
                        ListItem::new(ix).child(entry.item().label.clone())
                    })),
            )
            .child("Phiên đã hết hạn sẽ bị xoá khỏi bộ nhớ đệm")
    }
}

fn main() {
    let started = Instant::now();
    gpui_platform::application().run(move |cx: &mut App| {
        gpui_component::init(cx);
        gpui_component::Theme::change(gpui_component::ThemeMode::Dark, None, cx);
        cx.on_window_closed(|cx, _| {
            if cx.windows().is_empty() {
                cx.quit();
            }
        })
        .detach();
        let count = if std::env::var("TEMPEST_SPIKE").as_deref() == Ok("tree") {
            100_000
        } else {
            3
        };
        let items = (0..count)
            .map(|ix| TreeItem::new(format!("row-{ix}"), format!("Probe row {ix}")))
            .collect::<Vec<_>>();
        cx.open_window(
            WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(Bounds::centered(
                    None,
                    size(px(1440.), px(900.)),
                    cx,
                ))),
                titlebar: Some(TitlebarOptions {
                    title: Some("Tempest spike".into()),
                    appears_transparent: true,
                    traffic_light_position: None,
                }),
                ..Default::default()
            },
            |window, cx| {
                let tree = cx.new(|cx| TreeState::new(cx).items(items));
                let view = cx.new(|_| Spike {
                    tree,
                    started,
                    first: true,
                });
                cx.new(|cx| Root::new(view, window, cx))
            },
        )
        .expect("open native spike window");
        cx.activate(true);
    });
}
