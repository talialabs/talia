//! The scenes are compiled into the app that people get, and `scripts/release/check-private` refuses
//! a package with a path of anybody's home. The scenes have one made-up person: `keeper`.

use std::fs;
use std::path::Path;

#[test]
fn the_homes_of_the_scenes_are_keepers() {
    let folder = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../native/crates/app/src");
    let (mut homes, mut others) = (0, Vec::new());
    for entry in fs::read_dir(folder).expect("the folder of the sources") {
        let path = entry.expect("an entry").path();
        let name = path.file_name().unwrap_or_default().to_string_lossy();
        if !name.ends_with("scenes.rs") {
            continue;
        }
        let text = fs::read_to_string(&path).expect("a source file");
        for (number, line) in text.lines().enumerate() {
            for home in ["/home/", "/Users/"] {
                for after in line.split(home).skip(1) {
                    homes += 1;
                    // With the slash: what the compiler puts behind a text is not ours to choose.
                    if !after.starts_with("keeper/") {
                        others.push(format!("{name}:{}: {line}", number + 1));
                    }
                }
            }
        }
    }
    assert!(homes > 10, "the scenes were not found");
    assert!(others.is_empty(), "{others:#?}");
}
