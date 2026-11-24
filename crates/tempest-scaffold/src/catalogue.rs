#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Template {
    React,
    Vite,
    Vue,
    Angular,
    SvelteKit,
    Playwright,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Language {
    TypeScript,
    JavaScript,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct TemplateInfo {
    pub template: Template,
    pub name: &'static str,
    pub languages: &'static [Language],
    pub package: &'static str,
    pub dev_script: Option<&'static str>,
    pub installs: bool,
}

pub fn catalogue() -> &'static [TemplateInfo] {
    const BOTH: &[Language] = &[Language::TypeScript, Language::JavaScript];
    &[
        TemplateInfo {
            template: Template::React,
            name: "React",
            languages: BOTH,
            package: "create-vite@9",
            dev_script: Some("dev"),
            installs: true,
        },
        TemplateInfo {
            template: Template::Vite,
            name: "Vite",
            languages: BOTH,
            package: "create-vite@9",
            dev_script: Some("dev"),
            installs: true,
        },
        TemplateInfo {
            template: Template::Vue,
            name: "Vue",
            languages: BOTH,
            package: "create-vue@3",
            dev_script: Some("dev"),
            installs: true,
        },
        TemplateInfo {
            template: Template::Angular,
            name: "Angular",
            languages: &[Language::TypeScript],
            package: "@angular/cli@22",
            dev_script: Some("start"),
            installs: true,
        },
        TemplateInfo {
            template: Template::SvelteKit,
            name: "SvelteKit",
            languages: BOTH,
            package: "sv@1",
            dev_script: Some("dev"),
            installs: true,
        },
        TemplateInfo {
            template: Template::Playwright,
            name: "Playwright",
            languages: BOTH,
            package: "create-playwright@1",
            dev_script: None,
            installs: false,
        },
    ]
}

#[cfg(unix)]
pub(crate) fn generator(template: Template, language: Language, name: &str) -> Vec<&str> {
    let ts = language == Language::TypeScript;
    match template {
        Template::React | Template::Vite => {
            let preset = match (template == Template::React, ts) {
                (true, true) => "react-ts",
                (true, false) => "react",
                (false, true) => "vanilla-ts",
                (false, false) => "vanilla",
            };
            vec![
                "create-vite",
                name,
                "--template",
                preset,
                "--no-interactive",
                "--no-immediate",
            ]
        }
        Template::Vue => vec!["create-vue", name, if ts { "--ts" } else { "--default" }],
        Template::Angular => vec![
            "ng",
            "new",
            name,
            "--defaults",
            "--interactive=false",
            "--skip-install",
            "--skip-git",
        ],
        Template::SvelteKit => {
            let mut args = vec!["sv", "create", name, "--template", "minimal"];
            args.extend(if ts {
                &["--types", "ts"][..]
            } else {
                &["--no-types"]
            });
            args.extend(["--no-add-ons", "--no-install"]);
            args
        }
        Template::Playwright => vec![
            "create-playwright",
            name,
            "--quiet",
            if ts { "--lang=TypeScript" } else { "--lang=js" },
            "--browser=chromium",
            "--no-browsers",
        ],
    }
}
