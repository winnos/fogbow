use super::{scan, texts};

#[test]
fn url_in_html_text_does_not_open_a_comment() {
    let source = "<p>See http://example.com — TODO list and /* FIXME */</p>";
    for path in ["a.html", "a.vue", "a.svelte", "a.astro"] {
        assert!(scan(path, source).is_empty(), "{path}");
    }
}

#[test]
fn apostrophe_in_html_text_does_not_hide_a_later_comment() {
    let source = "<p>Don't hide this <!-- TODO: implement -->.</p>";
    for path in ["a.html", "a.vue", "a.svelte", "a.astro"] {
        assert_eq!(texts(&scan(path, source)), ["TODO: implement"], "{path}");
    }
}

#[test]
fn script_region_uses_js_comment_rules() {
    let source = "<div title='<script>'> // TODO: text </div>\n\
                  <SCRIPT data-label='x>y'>\nconst s = '/* TODO */'; // FIXME: script\n\
                  </SCRIPT > // TODO: text\n<!-- TODO: markup -->";
    let items = scan("a.html", source);
    assert_eq!(texts(&items), ["FIXME: script", "TODO: markup"]);
    assert_eq!(items[0].line, 2);
}

#[test]
fn style_region_uses_css_comment_rules() {
    for (tag, expected) in [
        ("<style>", vec!["FIXME: block"]),
        ("<style lang='css'>", vec!["FIXME: block"]),
        (
            "<style scoped lang=\"scss\">",
            vec!["TODO: line", "FIXME: block"],
        ),
        ("<style lang='less'>", vec!["TODO: line", "FIXME: block"]),
    ] {
        let source = format!(
            "{tag}\n// TODO: line\na {{ content: '/* TODO */'; }}\n\
                              /* FIXME: block */\n</style> /* TODO: text */"
        );
        assert_eq!(texts(&scan("a.svelte", &source)), expected, "{tag}");
    }
}

#[test]
fn vue_single_file_component_finds_all_three_kinds() {
    let source = "<template><div><!-- TODO: view --></div></template>\n\
                  <script setup lang=\"ts\">\n// TODO: logic\n</script>\n\
                  <style scoped>\n/* FIXME: theme */\n</style>";
    assert_eq!(
        texts(&scan("a.vue", source)),
        ["TODO: view", "TODO: logic", "FIXME: theme"]
    );
}
