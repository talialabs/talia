use std::os::unix::fs::PermissionsExt as _;

use talia_prims::ManualClock;

use super::*;

const NOW: i64 = 1_800_000_000_000;
const DAY: i64 = 24 * 60 * 60 * 1000;

fn job(folder: &Path, path: &Path, now: i64) -> Job {
    let info = fs::metadata(path).expect("the file");
    let name = path.file_name().expect("a name");
    Job {
        path: path.to_owned(),
        file: File::open(path).expect("the file"),
        revision: revision(&info),
        whole: info.len(),
        fit: Fit {
            width: 100,
            height: 100,
        },
        folder: folder.to_owned(),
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
    let making = Making::default();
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
    tidy(&making.0, &folder, at(NOW), true);
    assert_eq!(names(&folder), ["seen", "unseen"]);
    assert!(job(&folder, &seen, NOW + 5 * DAY).kept().is_some());
    tidy(&making.0, &folder, at(NOW + 8 * DAY), true);
    assert_eq!(names(&folder), ["seen"]);
}

#[test]
fn the_ones_seen_longest_ago_go_first() {
    let home = tempfile::tempdir().expect("a folder");
    let folder = home.path().join("kept");
    let making = Making::default();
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
    tidy(&making.0, &folder, at(NOW + 4), false);
    assert_eq!(names(&folder), ["a", "c"]);
    // Also while a file of one of them has not answered since it was looked what became of it.
    let looks = making.0.looking.lock().expect("nobody looks");
    file("d", NOW + 5);
    tidy(&making.0, &folder, at(NOW + 6), true);
    assert_eq!(names(&folder), ["c", "d"]);
    drop(looks);
}

/// A picture that is worth a copy: 300 pixels a side, of no colour.
fn picture(path: &Path) {
    let mut file = Vec::new();
    let mut encoder = png::Encoder::new(&mut file, 300, 300);
    encoder.set_depth(png::BitDepth::Eight);
    encoder.set_compression(png::Compression::NoCompression);
    let mut writer = encoder.write_header().expect("a header");
    writer
        .write_image_data(&vec![7; 90_000])
        .expect("its pixels");
    writer.finish().expect("its end");
    fs::write(path, file).expect("a picture");
}

#[test]
fn it_is_made_of_the_file_that_was_opened_from_its_start() {
    let home = tempfile::tempdir().expect("a folder");
    let (folder, path) = (home.path().join("kept"), home.path().join("one.png"));
    picture(&path);
    let mut asked = job(&folder, &path, NOW);
    // Where the whole file is being read from is another matter.
    asked.file.seek(SeekFrom::Start(50)).expect("moved");
    // And its name has another file by now, which is no picture.
    let other = home.path().join("other");
    fs::write(&other, "no picture").expect("a file");
    fs::rename(&other, &path).expect("in its place");
    // Its name was all that changed of it.
    asked.revision = revision(&asked.file.metadata().expect("the file"));
    assert!(!asked.make().is_empty());
    assert_eq!(asked.file.stream_position().expect("a place"), 50);
}

#[tokio::test]
async fn who_waits_too_long_for_a_place_gets_the_whole_file() {
    let home = tempfile::tempdir().expect("a folder");
    let (folder, path) = (home.path().join("kept"), home.path().join("one.png"));
    picture(&path);
    let clock = ManualClock::at(NOW);
    let shared: Arc<dyn Clock> = Arc::new(clock.clone());
    let making = Making::default();
    let places = Arc::clone(&making.0.places);
    let two = u32::try_from(AT_ONCE).expect("a few");
    let taken = places.try_acquire_many_owned(two).expect("all of them");
    let asked = making.make(&shared, job(&folder, &path, NOW));
    let (copy, ()) = tokio::join!(asked, clock.advance(WAIT));
    assert!(copy.is_none());
    assert!(!folder.exists(), "and it is not begun later");
    // The next one does not wait at all, as long as the places are taken.
    assert!(
        making
            .make(&shared, job(&folder, &path, NOW))
            .await
            .is_none()
    );
    assert!(!folder.exists());
    drop(taken);
}

#[tokio::test]
async fn on_a_slow_machine_nobody_waits_and_the_next_one_has_it() {
    let home = tempfile::tempdir().expect("a folder");
    let (folder, path) = (home.path().join("kept"), home.path().join("one.png"));
    picture(&path);
    let clock: Arc<dyn Clock> = Arc::new(ManualClock::at(NOW));
    let making = Making::default();
    making.0.slow.store(true, Ordering::Relaxed);
    let asked = job(&folder, &path, NOW);
    assert!(making.make(&clock, asked).await.is_none());
    // All places are free again when it is made.
    let two = u32::try_from(AT_ONCE).expect("a few");
    let all = Arc::clone(&making.0.places).acquire_many_owned(two).await;
    drop(all.expect("the places"));
    assert!(job(&folder, &path, NOW).kept().is_some());
    assert!(!making.0.slow.load(Ordering::Relaxed), "it was quick");
}
