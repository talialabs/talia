use std::os::unix::fs::PermissionsExt as _;

use super::*;

const NOW: i64 = 1_800_000_000_000;
const DAY: i64 = 24 * 60 * 60 * 1000;

fn job(folder: &Path, path: &Path, now: i64) -> Job {
    let info = fs::metadata(path).expect("the file");
    let name = path.file_name().expect("a name");
    Job {
        path: path.to_owned(),
        revision: revision(&info),
        whole: info.len(),
        fit: Fit {
            width: 100,
            height: 100,
        },
        kept: folder.join(name),
        half: folder.join(".half"),
        now: at(now),
    }
}

/// The names of what is kept.
fn names(folder: &Path) -> Vec<String> {
    let entries = fs::read_dir(folder).expect("the folder").flatten();
    let mut names: Vec<String> = entries
        .map(|entry| entry.file_name().to_string_lossy().into_owned())
        .collect();
    names.sort_unstable();
    names
}

#[test]
fn a_copy_is_kept_for_one_state_of_its_file() {
    let home = tempfile::tempdir().expect("a folder");
    let (folder, path) = (home.path().join("kept"), home.path().join("one.png"));
    fs::write(&path, "first").expect("a file");
    let first = job(&folder, &path, NOW);
    assert!(first.kept().is_none());
    first.keep(b"small").expect("kept");
    assert_eq!(first.kept().as_deref(), Some(&b"small"[..]));
    let mode = |path: &Path| fs::metadata(path).expect("there").permissions().mode() & 0o777;
    assert_eq!((mode(&folder), mode(&first.kept)), (0o700, 0o600));
    fs::write(&path, "second, which is longer").expect("written");
    let second = job(&folder, &path, NOW);
    assert!(second.kept().is_none(), "of the file as it was");
    // It takes the place of the other one.
    second.keep(b"").expect("kept");
    assert_eq!(
        second.kept().as_deref(),
        Some(&b""[..]),
        "that there is none"
    );
    assert_eq!(names(&folder), ["one.png"]);
}

#[test]
fn a_file_that_is_another_by_now_is_not_read() {
    let home = tempfile::tempdir().expect("a folder");
    let (folder, path) = (home.path().join("kept"), home.path().join("one.png"));
    fs::write(&path, "first").expect("a file");
    let asked = job(&folder, &path, NOW);
    fs::write(&path, "second, which is longer").expect("written");
    assert!(asked.make().is_empty());
    assert!(!folder.exists(), "and nothing is kept of it");
}

#[test]
fn copies_go_with_their_files_and_with_time() {
    let home = tempfile::tempdir().expect("a folder");
    let folder = home.path().join("kept");
    let file = |name: &str| {
        let path = home.path().join(name);
        fs::write(&path, name).expect("a file");
        path
    };
    let (gone, changed, unseen, seen) =
        (file("gone"), file("changed"), file("unseen"), file("seen"));
    for (path, now) in [(&gone, NOW), (&changed, NOW), (&unseen, NOW), (&seen, NOW)] {
        job(&folder, path, now).keep(b"small").expect("kept");
    }
    fs::write(folder.join("broken"), "no copy").expect("a file");
    fs::remove_file(&gone).expect("removed");
    fs::write(&changed, "something else").expect("written");
    tidy(&folder, at(NOW));
    assert_eq!(names(&folder), ["seen", "unseen"]);
    assert!(job(&folder, &seen, NOW + 5 * DAY).kept().is_some());
    tidy(&folder, at(NOW + 8 * DAY));
    assert_eq!(names(&folder), ["seen"]);
}

#[test]
fn the_ones_seen_longest_ago_go_first() {
    let home = tempfile::tempdir().expect("a folder");
    let folder = home.path().join("kept");
    let file = |name: &str, now: i64| {
        let path = home.path().join(name);
        fs::write(&path, name).expect("a file");
        let job = job(&folder, &path, now);
        job.keep(b"small").expect("kept");
        // As large as nearly half of what all may take, with nothing on the disk.
        let kept = OpenOptions::new().write(true).open(&job.kept).expect("it");
        kept.set_len(MOST / 5 * 2).expect("longer");
        kept.set_modified(at(now)).expect("its time");
    };
    file("a", NOW + 2);
    file("b", NOW + 1);
    file("c", NOW + 3);
    tidy(&folder, at(NOW + 4));
    assert_eq!(names(&folder), ["a", "c"]);
}
