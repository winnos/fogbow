use std::{path::Path, sync::Arc};

pub(crate) fn route_label(relative: &Path) -> Option<Arc<str>> {
    let route = relative.strip_prefix("src/routes").ok()?;
    if !matches!(
        route.file_name()?.to_str()?,
        "+page.svelte"
            | "+layout.svelte"
            | "+error.svelte"
            | "+page.ts"
            | "+page.js"
            | "+page.server.ts"
            | "+page.server.js"
            | "+layout.ts"
            | "+layout.js"
            | "+layout.server.ts"
            | "+layout.server.js"
            | "+server.ts"
            | "+server.js"
    ) {
        return None;
    }
    let mut label = String::new();
    for part in route.parent()?.iter() {
        let part = part.to_str()?;
        if !(part.starts_with('(') && part.ends_with(')')) {
            label.push('/');
            label.push_str(part);
        }
    }
    if label.is_empty() {
        label.push('/');
    }
    Some(label.into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn route_label_for_each_route_file_name() {
        for file in [
            "+page.svelte",
            "+layout.svelte",
            "+error.svelte",
            "+page.ts",
            "+page.js",
            "+page.server.ts",
            "+page.server.js",
            "+layout.ts",
            "+layout.js",
            "+layout.server.ts",
            "+layout.server.js",
            "+server.ts",
            "+server.js",
        ] {
            let path = Path::new("src/routes/api").join(file);
            assert_eq!(route_label(&path).as_deref(), Some("/api"), "{file}");
        }
    }

    #[test]
    fn groups_are_dropped_and_params_kept() {
        assert_eq!(
            route_label(Path::new(
                "src/routes/(marketing)/blog/(authors)/[slug]/+page.server.ts"
            ))
            .as_deref(),
            Some("/blog/[slug]"),
        );
    }

    #[test]
    fn the_root_page_is_slash() {
        assert_eq!(
            route_label(Path::new("src/routes/+page.svelte")).as_deref(),
            Some("/")
        );
    }

    #[test]
    fn files_outside_src_routes_have_no_label() {
        assert!(route_label(Path::new("src/custom/+page.svelte")).is_none());
    }

    #[test]
    fn a_file_named_like_a_route_but_not_exactly_has_no_label() {
        for file in [
            "page.svelte",
            "+page.svelte.bak",
            "+server.svelte",
            "+error.ts",
        ] {
            assert!(
                route_label(&Path::new("src/routes").join(file)).is_none(),
                "{file}"
            );
        }
    }
}
