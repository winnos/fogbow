use std::{fs, path::Path};

use fogbow_resolve::{manual_config, write_manual_config};

use crate::Project;

#[test]
fn legacy_config_reads_and_preserves_comments_when_saving_to_the_current_path() {
    let project = Project::trusted();
    let source = "{\n  // Keep this choice\n  \"bundlerConfig\": \"vite.config.js\"\n}\n";
    let legacy = project.file(".tempest/resolve.json", source);
    project.file("vite.config.js", "");
    project.file("vite.config.ts", "");
    assert_eq!(
        manual_config(&project.root, &project.trust)
            .unwrap()
            .relative
            .as_deref(),
        Some(Path::new("vite.config.js")),
    );
    write_manual_config(
        &project.root,
        &project.trust,
        Some(Path::new("vite.config.ts")),
    )
    .unwrap();
    assert_eq!(fs::read_to_string(legacy).unwrap(), source);
    let current = fs::read_to_string(project.root.join(".fogbow/resolve.json")).unwrap();
    assert!(current.contains("// Keep this choice"));
    assert_eq!(
        manual_config(&project.root, &project.trust)
            .unwrap()
            .relative
            .as_deref(),
        Some(Path::new("vite.config.ts")),
    );
}
