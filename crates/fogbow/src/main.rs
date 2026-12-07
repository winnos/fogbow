mod git_fixture;
mod menus;
mod perf_driver;
mod scene_driver;
mod search_fixture;

mod debug_fixture;

mod breakpoint_fixture;

mod json_fixture;

use fogbow_project::migration::{self, Outcome};
use fogbow_ui::{assets::Assets, project_switch, theme_adapter};
use gpui::{App, AppContext, Bounds, TitlebarOptions, WindowBounds, WindowOptions};
use gpui_component::Root;
use signal_hook::{
    consts::{SIGHUP, SIGINT, SIGTERM},
    iterator::Signals,
};

struct RuntimeTrust {
    _temporary: Option<tempfile::TempDir>,
}
impl gpui::Global for RuntimeTrust {}

fn main() {
    fogbow_project::set_current_thread_user_interactive_qos();
    fogbow_ui::measurement::init(std::time::Instant::now());
    if std::env::args_os().nth(1).as_deref() == Some(std::ffi::OsStr::new("--list-scenes")) {
        println!("{}", fogbow_ui::state::scenes::names().join("\n"));
        return;
    }
    let scene = std::env::var("FOGBOW_SCENE").ok().map(|name| {
        fogbow_ui::state::scenes::find(&name).unwrap_or_else(|error| {
            eprintln!("{error}");
            std::process::exit(1);
        })
    });
    let chrome = scene.and_then(scene_driver::chrome_kind);
    let welcome_scene = chrome.is_some_and(fogbow_ui::state::scenes::ChromeScene::is_welcome);
    let project = std::env::args_os()
        .nth(1)
        .filter(|_| !welcome_scene)
        .filter(|path| !is_process_serial_number(path))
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
            eprintln!("fogbow-scene-failed: chrome fixture: {error}");
            std::process::exit(1);
        })
    });
    let project = chrome_fixture
        .as_ref()
        .map(|(_, root)| root.clone())
        .or(project);
    let title = project
        .as_deref()
        .map_or_else(|| "Fogbow".to_owned(), project_switch::window_title);
    let temporary_trust = scene.map(|_| {
        tempfile::Builder::new()
            .prefix("fogbow-scene-")
            .tempdir()
            .expect("temporary scene trust store")
    });
    let trust_directory = temporary_trust
        .as_ref()
        .map(|temp| temp.path().to_owned())
        .unwrap_or_else(migrated_support_directory);
    let _session = temporary_trust
        .is_none()
        .then_some(&trust_directory)
        .and_then(|support| match migration::hold_session(support) {
            Ok(session) => Some(session),
            Err(error) => {
                eprintln!("fogbow-migration-session-lock-failed: {error}");
                None
            }
        });
    use fogbow_ui::state::scenes::ChromeScene;
    if matches!(
        chrome,
        Some(ChromeScene::HeaderProjectMenu | ChromeScene::Welcome | ChromeScene::WelcomeSearch)
    ) {
        fogbow_ui::chrome_scenes::seed_chrome_recents(&trust_directory).unwrap_or_else(|error| {
            eprintln!("fogbow-scene-failed: chrome recents: {error}");
            std::process::exit(1);
        });
    }
    if scene.is_some_and(|scene| scene.name == "perf-large-untracked") {
        let project = project.as_deref().expect("large untracked fixture root");
        fogbow_ui::measurement::seed_large_untracked(&trust_directory, project).unwrap_or_else(
            |error| {
                eprintln!("fogbow-perf-failed: seed large untracked fixture state: {error}");
                std::process::exit(1);
            },
        );
    }
    let settings = fogbow_ui::foundation::read_settings(&trust_directory);
    let keymap = fogbow_ui::foundation::read_keymap(&trust_directory);
    let appearance_override = std::env::var("FOGBOW_APPEARANCE").ok();
    if let Err(error) = theme_adapter::selected_appearance(
        fogbow_ui::state::theme::Appearance::Light,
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
    fogbow_ui::measurement::mark("before application");
    let application = gpui_platform::application();
    let (send_open_urls, mut open_urls) = futures::channel::mpsc::unbounded();
    application.on_open_urls(move |urls| {
        let _ = send_open_urls.unbounded_send(urls);
    });
    fogbow_ui::measurement::mark("application created");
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
        fogbow_ui::measurement::mark("app callback");
        cx.on_app_quit(|cx| {
            fogbow_ui::measurement::collect(cx);
            fogbow_ui::measurement::report();
            async {}
        })
        .detach();
        // Overlap the initial directory read with component/AppKit setup. Waiting
        // for the native window callback can defer adoption past its first draw.
        let project_tree = project.as_ref().map(|project| {
            let tree = cx.new(|cx| fogbow_ui::tree::ProjectTree::new(project.clone(), cx));
            fogbow_ui::measurement::mark("root listing started");
            tree
        });
        {
            let _span = fogbow_ui::measurement::WorkSpan::new("startup.components");
            gpui_component::init(cx);
        }
        fogbow_ui::measurement::mark("component init");
        {
            let _span = fogbow_ui::measurement::WorkSpan::new("startup.menus");
            project_switch::install_for_launch(
                trust_directory.clone(),
                project.as_deref(),
                menus::refresh,
                cx,
            );
            menus::install(cx);
        }
        fogbow_ui::measurement::mark("menus installed");
        fogbow_ui::actions::install_keymap(keymap, menus::refresh, cx);
        let probe = if scene.is_none() {
            fogbow_ui::clipboard_history::native_probe()
        } else {
            Box::new(fogbow_ui::clipboard_history::FixedProbe)
        };
        fogbow_ui::clipboard_history::install(
            probe,
            trust_directory.clone(),
            settings.as_ref().ok(),
            cx,
        );
        theme_adapter::register_fonts(cx);
        fogbow_ui::measurement::mark("fonts registered");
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
                        fogbow_ui::chrome_scenes::scene_capture_size(scene.name)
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
                fogbow_ui::measurement::mark("window callback");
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
                fogbow_ui::measurement::mark("appearance applied");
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
                fogbow_ui::measurement::mark("view created");
                fogbow_ui::measurement::start(window, cx);
                if scene.is_none() {
                    cx.set_global(fogbow_ui::install_notice::Armed);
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
        cx.spawn(async move |cx| {
            use futures::StreamExt;

            while let Some(urls) = open_urls.next().await {
                if let Some(path) = urls.iter().find_map(|url| folder_from_open_url(url)) {
                    cx.update(|app| open_folder_in_window(path, app));
                }
            }
        })
        .detach();
        cx.activate(true);
    });
    signal_handle.close();
    let _ = signal_thread.join();
}

fn migrated_support_directory() -> std::path::PathBuf {
    let home =
        std::path::PathBuf::from(std::env::var_os("HOME").expect("HOME for Fogbow app support"));
    migrated_support_directory_in(&home)
}

fn migrated_support_directory_in(home: &std::path::Path) -> std::path::PathBuf {
    let (support, outcomes) = migration::app_support(home);
    let caches = migration::caches(home);
    for (path, outcome) in [&support, &caches].into_iter().zip(outcomes) {
        match outcome {
            Outcome::Failed(error) => {
                eprintln!("fogbow-migration-failed: {}: {error}", path.display());
            }
            Outcome::Migrated(report) => {
                if let Some(name) = report.set_aside {
                    eprintln!(
                        "fogbow-migration-retried: {}: earlier data kept in {name}",
                        path.display()
                    );
                } else if report.elapsed > std::time::Duration::from_secs(2) {
                    eprintln!(
                        "fogbow-migration-slow: {}: {} ms, {} entries",
                        path.display(),
                        report.elapsed.as_millis(),
                        report.entries
                    );
                }
            }
            Outcome::Fresh | Outcome::AlreadyPresent => {}
        }
    }
    support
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
    use fogbow_ui::theme_adapter::length;
    use gpui::{point, size};

    #[gpui::test]
    fn first_launch_welcome_lists_the_migrated_recent_projects(cx: &mut gpui::TestAppContext) {
        use fogbow_project::TrustStore;
        use fogbow_ui::state::theme::Appearance;
        use gpui::VisualTestContext;
        use std::fs;

        cx.executor().allow_parking();
        let temp = tempfile::tempdir().unwrap();
        let home = temp.path().canonicalize().unwrap();
        let legacy = migration::legacy_support_root(&home);
        let expected = migration::support_root(&home);
        let projects = [home.join("a"), home.join("b")];
        let mut trust = TrustStore::load(&legacy);
        for project in &projects {
            fs::create_dir(project).unwrap();
            trust.trust(project).unwrap();
        }
        let recents = fs::read(legacy.join("trust.json")).unwrap();
        fs::write(legacy.join("recent-projects.json"), &recents).unwrap();
        assert!(!expected.exists());

        cx.update(|app| {
            gpui_component::init(app);
            app.set_global(theme_adapter::ThemeAdapter::new(Appearance::Dark));
            theme_adapter::register_fonts(app);
        });
        let marker = expected.join(".migration.json");
        let mut published = None;
        for _ in 0..2 {
            let support = migrated_support_directory_in(&home);
            let _session = migration::hold_session(&support).unwrap();
            assert_eq!(support, expected);
            cx.update(|app| {
                project_switch::install_for_launch(support.clone(), None, |_| {}, app);
            });
            let window = cx.add_window(|window, cx| {
                let view = project_switch::build_welcome_root(
                    window,
                    cx,
                    support.clone(),
                    Ok(Default::default()),
                );
                window.activate_window();
                Root::new(view, window, cx)
            });
            let mut visual = VisualTestContext::from_window(window.into(), cx);
            visual.run_until_parked();
            cx.read(|app| assert_eq!(project_switch::recent_projects(app), &projects));
            assert!(visual.debug_bounds("welcome-row-0").is_some());
            assert!(visual.debug_bounds("welcome-row-1").is_some());
            assert!(visual.debug_bounds("welcome-empty").is_none());
            assert_eq!(
                fs::read(support.join("recent-projects.json")).unwrap(),
                recents
            );
            let marker_bytes = fs::read(&marker).unwrap();
            if let Some(first) = &published {
                assert_eq!(first, &marker_bytes);
            }
            published = Some(marker_bytes);
            window
                .update(cx, |_, window, _| window.remove_window())
                .unwrap();
        }
    }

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

fn folder_from_open_url(url: &str) -> Option<std::path::PathBuf> {
    let path = url.strip_prefix("file://")?;
    let path = path.strip_prefix("localhost").unwrap_or(path);
    if !path.starts_with('/') || path.contains(['?', '#']) {
        return None;
    }

    let mut encoded = path.bytes();
    let mut decoded = Vec::with_capacity(path.len());
    while let Some(byte) = encoded.next() {
        if byte == b'%' {
            let high = char::from(encoded.next()?).to_digit(16)?;
            let low = char::from(encoded.next()?).to_digit(16)?;
            let byte = (high * 16 + low) as u8;
            if byte == b'/' {
                return None;
            }
            decoded.push(byte);
        } else {
            decoded.push(byte);
        }
    }
    let path = std::path::PathBuf::from(String::from_utf8(decoded).ok()?);
    path.is_dir().then_some(path)
}

fn open_folder_in_window(path: std::path::PathBuf, cx: &mut App) {
    use fogbow_ui::foundation::Foundation;

    let Some(window) = cx
        .windows()
        .into_iter()
        .find_map(|window| window.downcast::<Root>())
    else {
        return;
    };
    let _ = window.update(cx, |root, window, cx| {
        window.activate_window();
        // The current workbench owns project switching even when nothing has focus.
        if let Ok(view) = root.view().clone().downcast::<Foundation>() {
            view.update(cx, |view, cx| {
                view.request_opened_folder(path, window, cx);
            });
        }
    });
}

fn is_process_serial_number(argument: &std::ffi::OsStr) -> bool {
    let Some(serial) = argument.as_encoded_bytes().strip_prefix(b"-psn_") else {
        return false;
    };
    let mut parts = serial.splitn(2, |byte| *byte == b'_');
    let digits = |part: &[u8]| !part.is_empty() && part.iter().all(u8::is_ascii_digit);
    parts.next().is_some_and(digits) && parts.next().is_some_and(digits)
}

#[cfg(test)]
mod open_url_tests {
    use super::*;
    use fogbow_ui::{foundation::Foundation, state::theme::Appearance};
    use gpui::{Entity, TestAppContext, WindowHandle};
    use std::{fs, path::Path};

    #[test]
    fn launch_argument_only_filters_process_serial_numbers() {
        use std::ffi::OsStr;

        assert!(is_process_serial_number(OsStr::new("-psn_0_12345")));
        for folder in ["-psn_notes", "-psn_0_", "-psn__1", "-psn_0_1_2"] {
            assert!(!is_process_serial_number(OsStr::new(folder)), "{folder}");
        }
    }

    #[test]
    fn folder_from_open_url_rejects_encoded_path_separators() {
        let temp = tempfile::tempdir().unwrap();
        fs::create_dir_all(temp.path().join("one/two")).unwrap();
        for encoded in ["%2F", "%2f"] {
            let url = format!("file://{}/one{encoded}two", temp.path().display());
            assert_eq!(folder_from_open_url(&url), None, "{url}");
        }
    }

    #[test]
    fn folder_from_open_url_accepts_plain_spaces_and_vietnamese_paths() {
        let temp = tempfile::tempdir().unwrap();
        for (name, encoded) in [
            ("plain", "plain"),
            ("with spaces", "with%20spaces"),
            ("dự án", "d%E1%BB%B1%20%C3%A1n"),
        ] {
            let path = temp.path().join(name);
            fs::create_dir(&path).unwrap();
            let url = format!("file://{}/{encoded}", temp.path().display());
            assert_eq!(folder_from_open_url(&url), Some(path));
        }
    }

    #[test]
    fn folder_from_open_url_rejects_remote_malformed_and_non_directory_urls() {
        let temp = tempfile::tempdir().unwrap();
        fs::write(temp.path().join("regular.ts"), "").unwrap();
        let path = temp.path().display();
        for url in [
            format!("https://example.invalid{path}"),
            format!("file://remote{path}"),
            format!("file://{path}/bad%2"),
            format!("file://{path}/bad%FF"),
            format!("file://{path}/regular.ts"),
            format!("file://{path}/missing"),
        ] {
            assert_eq!(folder_from_open_url(&url), None, "{url}");
        }
    }

    fn workbench(window: WindowHandle<Root>, cx: &mut TestAppContext) -> Entity<Foundation> {
        window.root(cx).unwrap().read_with(cx, |root, _| {
            root.view().clone().downcast::<Foundation>().unwrap()
        })
    }

    fn assert_folder_is_waiting_for_trust(
        window: WindowHandle<Root>,
        expected: &Path,
        cx: &mut TestAppContext,
    ) {
        workbench(window, cx).read_with(cx, |view, cx| {
            assert!(view.trust_dialog_visible());
            assert_eq!(
                project_switch::recent_projects(cx)
                    .first()
                    .map(|path| path.as_path()),
                Some(expected)
            );
        });
    }

    #[gpui::test]
    fn open_folder_replays_only_the_latest_request_after_about_closes(cx: &mut TestAppContext) {
        cx.executor().allow_parking();
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().canonicalize().unwrap();
        let support = root.join("support");
        let first = root.join("first");
        let second = root.join("second");
        let third = root.join("third");
        fs::create_dir(&first).unwrap();
        fs::create_dir(&second).unwrap();
        fs::create_dir(&third).unwrap();
        cx.update(|app| {
            gpui_component::init(app);
            app.set_global(theme_adapter::ThemeAdapter::new(Appearance::Dark));
            theme_adapter::register_fonts(app);
            project_switch::install_for_launch(support.clone(), None, |_| {}, app);
        });
        let window = cx.add_window(|window, cx| {
            let view =
                project_switch::build_welcome_root(window, cx, support, Ok(Default::default()));
            Root::new(view, window, cx)
        });
        cx.run_until_parked();
        window
            .update(cx, |_, window, cx| {
                window.blur(cx);
                assert!(window.focused(cx).is_none());
            })
            .unwrap();

        let view = workbench(window, cx);
        view.update(cx, |view, cx| view.request_about(cx));
        cx.update(|app| open_folder_in_window(first.clone(), app));
        cx.update(|app| open_folder_in_window(second.clone(), app));
        cx.run_until_parked();
        view.read_with(cx, |view, app| {
            assert!(view.about_dialog_visible());
            assert!(project_switch::recent_projects(app).is_empty());
        });

        view.update(cx, |view, cx| view.dismiss_about(cx));
        cx.run_until_parked();
        assert_folder_is_waiting_for_trust(window, &second, cx);
        cx.read(|app| {
            assert_eq!(
                project_switch::recent_projects(app),
                std::slice::from_ref(&second)
            )
        });

        cx.update(|app| open_folder_in_window(first.clone(), app));
        cx.run_until_parked();
        assert_folder_is_waiting_for_trust(window, &second, cx);
        workbench(window, cx).update(cx, |view, cx| view.answer_folder_trust(false, cx));
        cx.run_until_parked();
        assert_folder_is_waiting_for_trust(window, &first, cx);

        workbench(window, cx).update(cx, |view, cx| view.answer_folder_trust(false, cx));
        cx.run_until_parked();
        cx.update(|app| {
            open_folder_in_window(second.clone(), app);
            open_folder_in_window(third.clone(), app);
        });
        cx.run_until_parked();
        if cx.read(|app| project_switch::recent_projects(app).first() == Some(&second)) {
            assert_folder_is_waiting_for_trust(window, &second, cx);
            workbench(window, cx).update(cx, |view, cx| view.answer_folder_trust(false, cx));
            cx.run_until_parked();
        }
        assert_folder_is_waiting_for_trust(window, &third, cx);
    }

    #[gpui::test]
    fn an_opened_folder_reached_through_a_symlink_opens_its_canonical_path(
        cx: &mut TestAppContext,
    ) {
        cx.executor().allow_parking();
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().canonicalize().unwrap();
        let support = root.join("support");
        let project = root.join("project");
        fs::create_dir(&project).unwrap();
        let alias = root.join("alias");
        std::os::unix::fs::symlink(&project, &alias).unwrap();
        let delivered = folder_from_open_url(&format!("file://{}", alias.display())).unwrap();
        assert_eq!(delivered, alias);
        cx.update(|app| {
            gpui_component::init(app);
            app.set_global(theme_adapter::ThemeAdapter::new(Appearance::Dark));
            theme_adapter::register_fonts(app);
            project_switch::install_for_launch(support.clone(), None, |_| {}, app);
        });
        let window = cx.add_window(|window, cx| {
            let view =
                project_switch::build_welcome_root(window, cx, support, Ok(Default::default()));
            Root::new(view, window, cx)
        });
        cx.run_until_parked();

        cx.update(|app| open_folder_in_window(delivered, app));
        cx.run_until_parked();
        assert_folder_is_waiting_for_trust(window, &project, cx);
    }
}

mod test_debug_fixture;

mod agent_fixture;
