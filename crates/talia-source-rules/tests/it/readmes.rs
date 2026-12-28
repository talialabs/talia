//! scripts/release/assemble refuses a README of more lines, which nobody saw before a version was out without its download.

use std::path::Path;

#[test]
fn the_readme_of_a_download_is_short_enough_to_be_packed() {
    let folder = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../scripts/release");
    let assemble = std::fs::read_to_string(folder.join("assemble")).unwrap();
    assert!(assemble.contains("-le 25 ]"), "assemble has another limit");
    let mut seen = 0;
    for entry in std::fs::read_dir(&folder).unwrap() {
        let path = entry.unwrap().path();
        let name = path.file_name().unwrap().to_string_lossy().into_owned();
        if name.starts_with("README-") {
            let lines = std::fs::read_to_string(&path)
                .unwrap()
                .matches('\n')
                .count();
            assert!(lines <= 25, "{name} has {lines} lines, 25 are allowed");
            seen += 1;
        }
    }
    assert!(seen >= 4, "only {seen} READMEs found");
}
