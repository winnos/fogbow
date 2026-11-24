use tempest_scaffold::{Language, Template, catalogue};

#[test]
fn lists_six_templates_and_their_pinned_majors() {
    use Language::{JavaScript, TypeScript};
    let expected = [
        (Template::React, "React", "create-vite@9", Some("dev"), true),
        (Template::Vite, "Vite", "create-vite@9", Some("dev"), true),
        (Template::Vue, "Vue", "create-vue@3", Some("dev"), true),
        (
            Template::Angular,
            "Angular",
            "@angular/cli@22",
            Some("start"),
            true,
        ),
        (Template::SvelteKit, "SvelteKit", "sv@1", Some("dev"), true),
        (
            Template::Playwright,
            "Playwright",
            "create-playwright@1",
            None,
            false,
        ),
    ];
    assert_eq!(catalogue().len(), expected.len());
    for (info, (template, name, package, dev_script, installs)) in catalogue().iter().zip(expected)
    {
        assert_eq!(
            (
                info.template,
                info.name,
                info.package,
                info.dev_script,
                info.installs
            ),
            (template, name, package, dev_script, installs)
        );
        let languages = if template == Template::Angular {
            &[TypeScript][..]
        } else {
            &[TypeScript, JavaScript]
        };
        assert_eq!(info.languages, languages);
    }
}
