//! What `docs/running.md` says to paste is run as it is written, on made-up
//! files in a home of the test's own.

use std::path::Path;
use std::process::Command;

/// The block that goes back to the copy of the database.
fn go_back() -> String {
    let guide = include_str!("../../../../docs/running.md");
    let block: Vec<&str> = guide
        .lines()
        .skip_while(|line| !line.contains("cd ~/.talia/userdata &&"))
        .map_while(|line| line.strip_prefix("    "))
        .collect();
    assert!(block.len() > 5, "the block is not found: {block:?}");
    block.join("\n")
}

fn paste(home: &Path, number: &str) -> (bool, String) {
    let ran = Command::new("sh")
        .args(["-c", &go_back().replace("NUMBER", number)])
        .env_clear()
        .env("HOME", home)
        .env("PATH", "/usr/bin:/bin")
        .output()
        .unwrap();
    let said = String::from_utf8_lossy(&ran.stdout).into_owned();
    (ran.status.success(), said)
}

/// Every file below `folder`, by its path from there.
fn files(folder: &Path) -> Vec<(String, String)> {
    let mut found = Vec::new();
    for entry in std::fs::read_dir(folder).unwrap() {
        let path = entry.unwrap().path();
        let name = path.file_name().unwrap().to_string_lossy().into_owned();
        if path.is_dir() {
            let below = files(&path).into_iter();
            found.extend(below.map(|(file, held)| (format!("{name}/{file}"), held)));
        } else {
            found.push((name, std::fs::read_to_string(path).unwrap()));
        }
    }
    found.sort();
    found
}

#[test]
fn going_back_to_the_copy_twice_loses_nothing() {
    let home = tempfile::tempdir().unwrap();
    let data = home.path().join(".talia/userdata");
    std::fs::create_dir_all(&data).unwrap();
    let write = |name: &str, held: &str| std::fs::write(data.join(name), held).unwrap();
    let read = |name: &str| std::fs::read_to_string(data.join(name)).ok();
    write("statev2.sqlite", "newer");
    write("statev2.sqlite-wal", "newer's log");
    write("statev2.sqlite.before-170", "copy");
    write("statev2.sqlite.failed-update", "of another time");

    // The wrong number, or none: nothing moves.
    let before = files(&data);
    for number in ["171", "NUMBER"] {
        let (worked, said) = paste(home.path(), number);
        assert!(!worked && said.contains("There is no"), "{said}");
        assert_eq!(files(&data), before);
    }

    let kept_in = |said: &str| {
        let line = said.lines().last().unwrap();
        let folder = line.rsplit('/').next().unwrap();
        folder.trim_end_matches('.').to_owned()
    };
    let (worked, said) = paste(home.path(), "170");
    assert!(worked, "{said}");
    let first = kept_in(&said);
    assert_eq!(read("statev2.sqlite").as_deref(), Some("copy"));
    assert_eq!(read("statev2.sqlite-wal"), None);

    // Work is done with the older one, and all is pasted once more.
    write("statev2.sqlite", "work since");
    write("statev2.sqlite-shm", "its index");
    let (worked, said) = paste(home.path(), "170");
    assert!(worked, "{said}");
    let second = kept_in(&said);
    assert_ne!(first, second);
    let held = |folder: &str, name: &str| read(&format!("{folder}/{name}"));
    assert_eq!(held(&first, "statev2.sqlite").as_deref(), Some("newer"));
    assert_eq!(
        held(&first, "statev2.sqlite-wal").as_deref(),
        Some("newer's log")
    );
    assert_eq!(
        held(&second, "statev2.sqlite").as_deref(),
        Some("work since")
    );
    assert_eq!(
        held(&second, "statev2.sqlite-shm").as_deref(),
        Some("its index")
    );
    for name in ["statev2.sqlite", "statev2.sqlite.before-170"] {
        assert_eq!(read(name).as_deref(), Some("copy"));
    }
    let other = read("statev2.sqlite.failed-update");
    assert_eq!(other.as_deref(), Some("of another time"));
}

/// On a full disk `cp` leaves an empty `statev2.sqlite`, over which talia would
/// start with nothing in it: the reader has to learn where the data is.
#[test]
fn going_back_without_room_says_where_the_data_is() {
    let home = tempfile::tempdir().unwrap();
    let data = home.path().join(".talia/userdata");
    std::fs::create_dir_all(&data).unwrap();
    std::fs::write(data.join("statev2.sqlite"), "all threads").unwrap();
    std::fs::write(data.join("statev2.sqlite.before-7"), "older threads").unwrap();
    // No file may get a single byte.
    let script = format!(
        "trap '' XFSZ; ulimit -f 0; {{ {}\n}} 2>&1 | cat",
        go_back().replace("NUMBER", "7")
    );
    let ran = Command::new("bash")
        .args(["-c", &script])
        .env_clear()
        .env("HOME", home.path())
        .env("PATH", "/usr/bin:/bin")
        .output()
        .unwrap();
    let said = String::from_utf8_lossy(&ran.stdout);
    let left = std::fs::read(data.join("statev2.sqlite")).ok();
    assert!(
        said.contains("newer-"),
        "it left {left:?} as the database and said only: {said:?}"
    );
}
