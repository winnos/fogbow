use gpui::TestAppContext;

pub(crate) fn native_text_context() -> TestAppContext {
    // The default test text system gives every glyph a fixed width.
    TestAppContext::build_with_text_system(
        gpui::TestDispatcher::new(0),
        None,
        std::sync::Arc::new(gpui_apple::AppleTextSystem::new()),
    )
}
