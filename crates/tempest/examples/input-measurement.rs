//! Native functional check, not a physical-key latency benchmark.
use gpui::{App, AppContext, EntityInputHandler};
use gpui_component::Root;
use std::time::{Duration, Instant};
use tempest_ui::{
    assets::Assets,
    foundation::Foundation,
    measurement,
    state::theme::Appearance,
    theme_adapter::{self, ThemeAdapter},
};

fn main() {
    let fixture = tempfile::Builder::new()
        .prefix("Dự án thử ")
        .tempdir()
        .unwrap();
    let path = fixture.path().join("a.ts");
    std::fs::write(&path, "").unwrap();
    measurement::init(Instant::now());
    gpui_platform::application()
        .with_assets(Assets)
        .run(move |cx: &mut App| {
            cx.on_app_quit(|cx| {
                measurement::collect(cx);
                measurement::report();
                async {}
            })
            .detach();
            gpui_component::init(cx);
            cx.set_global(ThemeAdapter::new(Appearance::Dark));
            theme_adapter::register_fonts(cx);
            cx.bind_keys(tempest_ui::actions::key_bindings(cx));
            cx.open_window(Default::default(), move |window, cx| {
                let view = cx.new(|cx| {
                    let mut view = Foundation::new(window, cx);
                    view.open_document(path, cx);
                    view.focus_editor(window, cx);
                    view
                });
                measurement::start(window, cx);
                let editor = view.clone();
                window
                    .spawn(cx, async move |cx| {
                        let deadline = Instant::now() + Duration::from_secs(10);
                        loop {
                            cx.background_executor()
                                .timer(Duration::from_millis(20))
                                .await;
                            if cx
                                .update(|_, cx| editor.read(cx).documents_ready())
                                .unwrap()
                            {
                                break;
                            }
                            assert!(Instant::now() < deadline, "native input fixture must load");
                        }
                        for _ in 0..20 {
                            cx.update(|window, cx| {
                                window.dispatch_keystroke(gpui::Keystroke::parse("a").unwrap(), cx);
                            })
                            .unwrap();
                            cx.background_executor()
                                .timer(Duration::from_millis(30))
                                .await;
                        }
                        // Native text services can also deliver text without a raw key event.
                        cx.update(|window, cx| {
                            window.dispatch_event(
                                gpui::PlatformInput::KeyUp(gpui::KeyUpEvent {
                                    keystroke: gpui::Keystroke::parse("a").unwrap(),
                                }),
                                cx,
                            );
                            editor.update(cx, |view, cx| {
                                view.replace_text_in_range(None, "ế", window, cx)
                            });
                        })
                        .unwrap();
                        cx.background_executor()
                            .timer(Duration::from_millis(100))
                            .await;
                        cx.update(|_, cx| {
                            measurement::collect(cx);
                            if measurement::enabled() {
                                measurement::record(|m| {
                                    assert_eq!(
                                        m.keystroke_samples.len(),
                                        21,
                                        "twenty keys plus one native-only text callback"
                                    )
                                });
                            }
                            println!("native input functional check complete");
                            cx.quit();
                        })
                        .unwrap();
                    })
                    .detach();
                cx.new(|cx| Root::new(view, window, cx))
            })
            .unwrap();
            cx.activate(true);
        });
}
