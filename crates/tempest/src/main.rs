mod scene_driver;

use gpui::{App, AppContext, Bounds, TitlebarOptions, WindowBounds, WindowOptions};
use gpui_component::Root;
use tempest_ui::{assets::Assets, foundation::Foundation, theme_adapter};

fn main() {
    if std::env::args().nth(1).as_deref() == Some("--list-scenes") {
        println!("{}", tempest_ui::state::scenes::names().join("\n"));
        return;
    }
    let scene = std::env::var("TEMPEST_SCENE").ok().map(|name| {
        tempest_ui::state::scenes::find(&name).unwrap_or_else(|error| {
            eprintln!("{error}");
            std::process::exit(1);
        })
    });
    let appearance_override = std::env::var("TEMPEST_APPEARANCE").ok();
    if let Err(error) = theme_adapter::selected_appearance(
        tempest_ui::state::theme::Appearance::Light,
        appearance_override.as_deref(),
    ) {
        eprintln!("{error}");
        std::process::exit(1);
    }
    gpui_platform::application()
        .with_assets(Assets)
        .run(move |cx: &mut App| {
            gpui_component::init(cx);
            cx.bind_keys(tempest_ui::actions::key_bindings(cx));
            theme_adapter::register_fonts(cx);
            cx.on_window_closed(|cx, _| {
                if cx.windows().is_empty() {
                    cx.quit();
                }
            })
            .detach();
            cx.open_window(
                WindowOptions {
                    window_bounds: Some(WindowBounds::Windowed(Bounds::centered(
                        None,
                        theme_adapter::capture_size(),
                        cx,
                    ))),
                    titlebar: Some(TitlebarOptions {
                        title: Some("Tempest".into()),
                        appears_transparent: true,
                        traffic_light_position: None,
                    }),
                    ..Default::default()
                },
                |window, cx| {
                    theme_adapter::apply_appearance(
                        window.appearance(),
                        appearance_override.as_deref(),
                        cx,
                    );
                    let appearance_override = appearance_override.clone();
                    window
                        .observe_window_appearance(move |window, cx| {
                            theme_adapter::apply_appearance(
                                window.appearance(),
                                appearance_override.as_deref(),
                                cx,
                            )
                        })
                        .detach();
                    let view = cx.new(|cx| {
                        let mut view = Foundation::new(cx);
                        if let Some(scene) = scene {
                            for step in scene.steps {
                                match step {
                                    tempest_ui::state::scenes::Step::ShowSpecimen => {
                                        view.show_specimen(cx)
                                    }
                                }
                            }
                        }
                        view
                    });
                    if scene.is_some() {
                        scene_driver::start(window, cx);
                    }
                    cx.new(|cx| Root::new(view, window, cx))
                },
            )
            .expect("open native foundation window");
            cx.activate(true);
        });
}
