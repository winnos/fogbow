use std::path::Path;
use tempest_syntax::class_tokens::{dark_mode_markers, scan};
use tempest_text::Buffer;

const ATTRIBUTES: &[&str] = &["class", "className", "ngClass", "class:list"];

fn tokens<'a>(path: &str, source: &'a str) -> Vec<(&'a str, usize)> {
    scan(Path::new(path), &Buffer::new(source), ATTRIBUTES)
        .into_iter()
        .map(|range| (&source[range.clone()], range.start))
        .collect()
}

#[test]
fn html_only_scans_static_quoted_attributes() {
    let source = r#"<main CLASS="  flex  w-[3px]
        md:hover:bg-red-500" id="ignored" class:list='other'>
        <p class=unquoted></p>
        <i class="flex {{ value }}"></i>
        <i class="flex ${value}"></i>
        <i class="flex <% value %>"></i>
        <!-- <i class="comment"></i> -->
        <script>const markup = '<i class="inner"></i>'</script>
    </main>"#;
    assert_eq!(
        tokens("index.html", source),
        ["flex", "w-[3px]", "md:hover:bg-red-500", "other"]
            .map(|token| (token, source.find(token).unwrap()))
    );
}

#[test]
fn jsx_scans_string_values_and_skips_dynamic_expressions() {
    let source = r#"
        const outside = 'className="ignored"';
        const jsx = <>
          <div className="méthode bg-red-500/50" ngClass={'project-card'} />
          <div className={/* static */ "peer"} />
          <div className={x} />
          <div className={cn("call")} />
          <div className={clsx("arguments")} />
          <div className={"part" + x} />
          <div className={`template-${x}`} />
          <div className="quoted-${x}" />
          <div className='quoted-{{x}}' />
          <div className={"escaped\tclass"} />
          <div other="ignored" />
        </>;
    "#;
    for path in ["card.tsx", "card.jsx", "card.js"] {
        assert_eq!(
            tokens(path, source),
            ["méthode", "bg-red-500/50", "project-card", "peer"]
                .map(|token| (token, source.find(token).unwrap()))
        );
    }
    assert!(tokens("card.ts", source).is_empty());
}

#[test]
fn dark_mode_markers_come_from_static_config_selectors() {
    let path = Path::new("tailwind.config.ts");
    assert_eq!(
        dark_mode_markers(
            path,
            r#"export default { darkMode: "class", prefix: "tw-" };"#
        ),
        ["tw-dark"]
    );
    assert_eq!(
        dark_mode_markers(
            path,
            r#"export default { darkMode: ["selector", ".theme-dark"] };"#
        ),
        ["theme-dark"]
    );
    assert!(dark_mode_markers(path, r#"export default { darkMode: "media" };"#).is_empty());
    assert!(dark_mode_markers(path, r#"export default { darkMode: importedMode };"#).is_empty());
}
