mod git_fixture;
mod menus;
mod perf_driver;
mod scene_driver;
mod search_fixture;

mod debug_fixture;

mod breakpoint_fixture;

mod json_fixture;

use gpui::{App, AppContext, Bounds, TitlebarOptions, WindowBounds, WindowOptions};
use gpui_component::Root;
use signal_hook::{
    consts::{SIGHUP, SIGINT, SIGTERM},
    iterator::Signals,
};
use tempest_ui::{assets::Assets, project_switch, theme_adapter};

struct RuntimeTrust {
    _temporary: Option<tempfile::TempDir>,
}
impl gpui::Global for RuntimeTrust {}

fn main() {
    tempest_ui::measurement::init(std::time::Instant::now());
    if std::env::args_os().nth(1).as_deref() == Some(std::ffi::OsStr::new("--list-scenes")) {
        println!("{}", tempest_ui::state::scenes::names().join("\n"));
        return;
    }
    let scene = std::env::var("TEMPEST_SCENE").ok().map(|name| {
        tempest_ui::state::scenes::find(&name).unwrap_or_else(|error| {
            eprintln!("{error}");
            std::process::exit(1);
        })
    });
    let chrome = scene.and_then(scene_driver::chrome_kind);
    let welcome_scene = chrome.is_some_and(tempest_ui::state::scenes::ChromeScene::is_welcome);
    let project = std::env::args_os()
        .nth(1)
        .filter(|_| !welcome_scene)
        .map(|path| {
            let project = std::fs::canonicalize(path).unwrap_or_else(|error| {
                eprintln!("Cannot open project folder: {error}");
                std::process::exit(2);
            });
            if !project.is_dir() {
                eprintln!("Project path must be a folder");
                std::process::exit(2);
            }
            project
        });
    let chrome_fixture = chrome.and_then(|kind| {
        scene_driver::chrome_fixture(kind).unwrap_or_else(|error| {
            eprintln!("tempest-scene-failed: chrome fixture: {error}");
            std::process::exit(1);
        })
    });
    let project = chrome_fixture
        .as_ref()
        .map(|(_, root)| root.clone())
        .or(project);
    let title = project
        .as_deref()
        .map_or_else(|| "Tempest".to_owned(), project_switch::window_title);
    let temporary_trust = scene.map(|_| {
        tempfile::Builder::new()
            .prefix("tempest-scene-")
            .tempdir()
            .expect("temporary scene trust store")
    });
    let trust_directory = temporary_trust
        .as_ref()
        .map(|temp| temp.path().to_owned())
        .unwrap_or_else(|| {
            std::path::PathBuf::from(
                std::env::var_os("HOME").expect("HOME for Tempest app support"),
            )
            .join("Library/Application Support/Tempest")
        });
    use tempest_ui::state::scenes::ChromeScene;
    if matches!(
        chrome,
        Some(ChromeScene::HeaderProjectMenu | ChromeScene::Welcome | ChromeScene::WelcomeSearch)
    ) {
        tempest_ui::chrome_scenes::seed_chrome_recents(&trust_directory).unwrap_or_else(|error| {
            eprintln!("tempest-scene-failed: chrome recents: {error}");
            std::process::exit(1);
        });
    }
    if scene.is_some_and(|scene| scene.name == "perf-large-untracked") {
        let project = project.as_deref().expect("large untracked fixture root");
        tempest_ui::measurement::seed_large_untracked(&trust_directory, project).unwrap_or_else(
            |error| {
                eprintln!("tempest-perf-failed: seed large untracked fixture state: {error}");
                std::process::exit(1);
            },
        );
    }
    let settings = tempest_ui::foundation::read_settings(&trust_directory);
    let keymap = tempest_ui::foundation::read_keymap(&trust_directory);
    let appearance_override = std::env::var("TEMPEST_APPEARANCE").ok();
    if let Err(error) = theme_adapter::selected_appearance(
        tempest_ui::state::theme::Appearance::Light,
        appearance_override.as_deref(),
    ) {
        eprintln!("{error}");
        std::process::exit(1);
    }
    let mut signals = Signals::new([SIGTERM, SIGINT, SIGHUP]).expect("install quit signals");
    let signal_handle = signals.handle();
    let (request_quit, quit_requested) = futures::channel::oneshot::channel();
    let signal_thread = std::thread::spawn(move || {
        if signals.forever().next().is_some() {
            let _ = request_quit.send(());
        }
    });
    tempest_ui::measurement::mark("before application");
    let application = gpui_platform::application();
    tempest_ui::measurement::mark("application created");
    application.with_assets(Assets).run(move |cx: &mut App| {
        cx.spawn(async move |cx| {
            if quit_requested.await.is_ok() {
                // Signals cannot respond to the unsaved documents dialog.
                cx.update(|app| app.quit());
            }
        })
        .detach();
        cx.set_global(RuntimeTrust {
            _temporary: temporary_trust,
        });
        if let Some((temporary, _)) = chrome_fixture {
            scene_driver::keep_chrome_fixture(temporary, cx);
        }
        tempest_ui::measurement::mark("app callback");
        cx.on_app_quit(|cx| {
            tempest_ui::measurement::collect(cx);
            tempest_ui::measurement::report();
            async {}
        })
        .detach();
        // Overlap the initial directory read with component/AppKit setup. Waiting
        // for the native window callback can defer adoption past its first draw.
        let project_tree = project.as_ref().map(|project| {
            let tree = cx.new(|cx| tempest_ui::tree::ProjectTree::new(project.clone(), cx));
            tempest_ui::measurement::mark("root listing started");
            tree
        });
        {
            let _span = tempest_ui::measurement::WorkSpan::new("startup.components");
            gpui_component::init(cx);
        }
        tempest_ui::measurement::mark("component init");
        {
            let _span = tempest_ui::measurement::WorkSpan::new("startup.menus");
            project_switch::install_for_launch(
                trust_directory.clone(),
                project.as_deref(),
                menus::refresh,
                cx,
            );
            menus::install(cx);
        }
        tempest_ui::measurement::mark("menus installed");
        tempest_ui::actions::install_keymap(keymap, menus::refresh, cx);
        theme_adapter::register_fonts(cx);
        tempest_ui::measurement::mark("fonts registered");
        cx.on_window_closed(|cx, _| {
            if cx.windows().is_empty() {
                cx.quit();
            }
        })
        .detach();
        cx.open_window(
            WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(initial_window_bounds(
                    scene.map_or_else(theme_adapter::capture_size, |scene| {
                        tempest_ui::chrome_scenes::scene_capture_size(scene.name)
                    }),
                    cx,
                ))),
                titlebar: Some(TitlebarOptions {
                    title: Some(title.clone().into()),
                    appears_transparent: true,
                    traffic_light_position: None,
                }),
                ..Default::default()
            },
            |window, cx| {
                tempest_ui::measurement::mark("window callback");
                theme_adapter::apply_appearance_with_settings(
                    window.appearance(),
                    appearance_override.as_deref(),
                    settings.as_ref().unwrap_or(&Default::default()),
                    cx,
                );
                window
                    .observe_window_appearance(move |window, cx| {
                        theme_adapter::appearance_changed(window.appearance(), cx)
                    })
                    .detach();
                tempest_ui::measurement::mark("appearance applied");
                let has_project = project.is_some();
                let view = if let Some(project) = project {
                    project_switch::build_root(
                        window,
                        cx,
                        project,
                        project_tree,
                        trust_directory.clone(),
                        settings,
                    )
                } else {
                    project_switch::build_welcome_root(
                        window,
                        cx,
                        trust_directory.clone(),
                        settings,
                    )
                };
                tempest_ui::measurement::mark("view created");
                tempest_ui::measurement::start(window, cx);
                if scene.is_none() {
                    cx.set_global(tempest_ui::install_notice::Armed);
                }
                let scene = scene.filter(|_| has_project || welcome_scene);
                if let Some(scene) = scene.filter(|scene| !scene.name.starts_with("perf-")) {
                    scene_driver::start(window, view.clone(), scene, trust_directory, cx);
                }
                if let Some(scene) = scene.filter(|scene| scene.name.starts_with("perf-")) {
                    perf_driver::start(scene.name, window, view.clone(), cx);
                }
                cx.new(|cx| Root::new(view, window, cx))
            },
        )
        .expect("open native foundation window");
        cx.activate(true);
    });
    signal_handle.close();
    let _ = signal_thread.join();
}

fn initial_window_bounds(size: gpui::Size<gpui::Pixels>, cx: &App) -> Bounds<gpui::Pixels> {
    align_window_origin(Bounds::centered(None, size, cx))
}

fn align_window_origin(mut bounds: Bounds<gpui::Pixels>) -> Bounds<gpui::Pixels> {
    // AppKit expands a fractional initial content rectangle to whole points.
    bounds.origin.x = bounds.origin.x.floor();
    bounds.origin.y = bounds.origin.y.floor();
    bounds
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::{point, size};
    use tempest_ui::theme_adapter::length;

    #[gpui::test]
    fn centered_window_origins_use_whole_points_without_changing_size(
        cx: &mut gpui::TestAppContext,
    ) {
        cx.read(|app| {
            // Odd requested dimensions put the origin between whole points
            // on GPUI's 1920 × 1080 headless display.
            for (requested, x, y) in [
                (theme_adapter::capture_size(), 240., 90.),
                (size(length(1441.), length(899.)), 239., 90.),
                (size(length(1440.), length(901.)), 240., 89.),
            ] {
                let bounds = initial_window_bounds(requested, app);
                assert_eq!(bounds.origin, point(length(x), length(y)));
                assert_eq!(bounds.size, requested);
            }
        });
    }

    #[test]
    fn integer_window_origins_are_unchanged() {
        let bounds = Bounds::new(
            point(length(-4.), length(58.)),
            theme_adapter::capture_size(),
        );
        assert_eq!(align_window_origin(bounds), bounds);
    }
}
