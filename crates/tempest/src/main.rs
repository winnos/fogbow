mod menus;
mod perf_driver;
mod scene_driver;

use gpui::{App, AppContext, Bounds, TitlebarOptions, WindowBounds, WindowOptions};
use gpui_component::Root;
use tempest_ui::{assets::Assets, foundation::Foundation, theme_adapter};

fn main() {
    tempest_ui::measurement::init(std::time::Instant::now());
    if std::env::args_os().nth(1).as_deref() == Some(std::ffi::OsStr::new("--list-scenes")) {
        println!("{}", tempest_ui::state::scenes::names().join("\n"));
        return;
    }
    let Some(project) = std::env::args_os().nth(1) else {
        eprintln!("Usage: tempest <folder>");
        std::process::exit(2);
    };
    let project = std::fs::canonicalize(&project).unwrap_or_else(|error| {
        eprintln!("Cannot open project folder: {error}");
        std::process::exit(2);
    });
    if !project.is_dir() {
        eprintln!("Project path must be a folder");
        std::process::exit(2);
    }
    let title = format!(
        "Tempest — {}",
        project
            .file_name()
            .unwrap_or(project.as_os_str())
            .to_string_lossy()
    );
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
    tempest_ui::measurement::mark("before application");
    let application = gpui_platform::application();
    tempest_ui::measurement::mark("application created");
    application.with_assets(Assets).run(move |cx: &mut App| {
        tempest_ui::measurement::mark("app callback");
        cx.on_app_quit(|cx| {
            tempest_ui::measurement::collect(cx);
            tempest_ui::measurement::report();
            async {}
        })
        .detach();
        // Overlap the initial directory read with component/AppKit setup. Waiting
        // for the native window callback can defer adoption past its first draw.
        let project_tree = cx.new(|cx| tempest_ui::tree::ProjectTree::new(project.clone(), cx));
        tempest_ui::measurement::mark("root listing started");
        {
            let _span = tempest_ui::measurement::WorkSpan::new("startup.components");
            gpui_component::init(cx);
        }
        tempest_ui::measurement::mark("component init");
        cx.bind_keys(tempest_ui::actions::key_bindings(cx));
        {
            let _span = tempest_ui::measurement::WorkSpan::new("startup.menus");
            menus::install(cx);
        }
        tempest_ui::measurement::mark("menus installed");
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
                window_bounds: Some(WindowBounds::Windowed(Bounds::centered(
                    None,
                    theme_adapter::capture_size(),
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
                tempest_ui::measurement::mark("appearance applied");
                let view = cx.new(|cx| {
                    let mut view = Foundation::new(window, cx);
                    view.attach_project(project.clone(), project_tree.clone(), cx);
                    if let Some(scene) = scene {
                        for step in scene.steps {
                            match step {
                                tempest_ui::state::scenes::Step::SyntaxTsx => {
                                    view.open_document(project.join("src/view.tsx"), cx)
                                }
                                tempest_ui::state::scenes::Step::LargeFile => {
                                    view.open_document(project.join("perf/huge.js"), cx)
                                }
                                tempest_ui::state::scenes::Step::ProjectMenu => {
                                    view.arrange_project_menu(cx)
                                }
                                tempest_ui::state::scenes::Step::HoverRun => {
                                    view.hover_tooltip_when_laid_out("toolbar-run", cx)
                                }
                                tempest_ui::state::scenes::Step::TreeMenu => {
                                    view.arrange_tree_menu(cx)
                                }
                                tempest_ui::state::scenes::Step::MainDocuments => {
                                    view.arrange_documents(false, cx)
                                }
                                tempest_ui::state::scenes::Step::DirtyClose => {
                                    view.arrange_documents(true, cx)
                                }
                                tempest_ui::state::scenes::Step::ToggleProject => {
                                    view.toggle_project(window, cx)
                                }
                                tempest_ui::state::scenes::Step::ShowShell => view.show_shell(cx),
                                tempest_ui::state::scenes::Step::MainTree => {
                                    view.arrange_tree(tempest_ui::tree::TreeScene::Main, cx)
                                }
                                tempest_ui::state::scenes::Step::StressTree => {
                                    view.arrange_tree(tempest_ui::tree::TreeScene::Stress, cx)
                                }
                                tempest_ui::state::scenes::Step::LongNameTree => {
                                    view.arrange_tree(tempest_ui::tree::TreeScene::LongName, cx)
                                }
                                tempest_ui::state::scenes::Step::FocusEditor => {
                                    view.focus_editor(window, cx)
                                }
                                tempest_ui::state::scenes::Step::HoverBack => {
                                    view.hover_tooltip_when_laid_out("back", cx)
                                }
                                tempest_ui::state::scenes::Step::ShowSpecimen => {
                                    view.show_specimen(cx)
                                }
                            }
                        }
                    }
                    view
                });
                tempest_ui::measurement::mark("view created");
                tempest_ui::measurement::start(window, cx);
                if let Some(scene) = scene.filter(|scene| !scene.name.starts_with("perf-")) {
                    scene_driver::start(
                        window,
                        view.clone(),
                        scene.tooltip_required,
                        scene.tree_required,
                        cx,
                    );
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
}
