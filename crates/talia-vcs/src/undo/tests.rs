//! What a merge does to the disk, step by step.

use super::*;

/// A worktree and what was set aside for it.
struct Beside {
    _root: tempfile::TempDir,
    worktree: PathBuf,
    aside: Aside,
}

/// `files` with their contents are in the folder set aside.
fn beside(files: &[(&str, &str)]) -> Beside {
    let root = tempfile::tempdir().unwrap();
    let worktree = root.path().join("one");
    fs::create_dir(&worktree).unwrap();
    for (name, contents) in files {
        write(&worktree, name, contents);
    }
    let (thread, request) = ("thread:t".to_owned(), "command:undo".to_owned());
    let (thread, request) = (ThreadId::new(thread), CommandId::new(request));
    let aside = Aside::set(&worktree, &thread.unwrap(), &request.unwrap(), "abcd").unwrap();
    fs::create_dir(&worktree).unwrap();
    Beside {
        _root: root,
        worktree,
        aside,
    }
}

fn write(folder: &Path, name: &str, contents: &str) {
    let file = folder.join(name);
    fs::create_dir_all(file.parent().unwrap()).unwrap();
    fs::write(file, contents).unwrap();
}

/// Earlier versions did not say in the lock which one made it.
#[test]
fn a_lock_goes_only_with_the_one_that_made_it() {
    let it = beside(&[("a.txt", "mine")]);
    let record = it.worktree.with_file_name("record of git");
    let lock = record.join("locked");
    let other = it.aside.0.with_file_name(".replaced-one-efgh");
    fs::create_dir_all(&other).unwrap();
    for (says, has_other, goes) in [
        (format!("{LOCK} abcd"), true, true),
        (format!("{LOCK} efgh"), false, false),
        (LOCK.to_owned(), false, true),
        (LOCK.to_owned(), true, false),
        ("mine".to_owned(), false, false),
    ] {
        write(&record, "locked", &says);
        symlink(&record, it.aside.0.join(RECORD)).unwrap();
        if has_other {
            symlink(&record, other.join(RECORD)).unwrap();
        }
        it.aside.unlock().unwrap();
        assert_eq!(!lock.exists(), goes, "{says} {has_other}");
        // It can be in a clone, in the place of a repository that is away.
        assert_eq!(it.aside.has(RECORD), says.ends_with("efgh"));
        unless_gone(fs::remove_file(it.aside.0.join(RECORD))).unwrap();
        unless_gone(fs::remove_file(other.join(RECORD))).unwrap();
    }
}

#[test]
fn an_older_git_repeats_the_option_that_it_does_not_know() {
    let repository = Path::new("/a/repo/sub");
    for (said, folder) in [
        ("/real/repo/.git\n", "/real/repo/.git"),
        ("--path-format=absolute\n../.git\n", "/a/repo/.git"),
        ("--path-format=absolute\n/a/repo/.git\n", "/a/repo/.git"),
    ] {
        assert_eq!(common_dir_in(said, repository), Path::new(folder), "{said}");
    }
}

#[test]
fn a_path_is_one_word_for_a_shell() {
    let path = "/it's $HOME `x`/a b";
    let command = format!("printf %s {}", quoted(Path::new(path)));
    let ran = std::process::Command::new("sh")
        .args(["-c", &command])
        .output();
    assert_eq!(ran.unwrap().stdout, path.as_bytes());
}

/// The time of a file has steps. What is written from now on is a step later.
fn next_step(it: &Beside) {
    let probe = it.worktree.with_file_name("probe");
    let now = || {
        fs::write(&probe, "").unwrap();
        fs::metadata(&probe).unwrap().modified().unwrap()
    };
    let before = now();
    while now() == before {}
}

/// Killed in the middle of the moves, the next merge would bring back what the undo
/// deleted since.
#[test]
fn what_must_not_come_back_is_on_disk_before_anything_moves() {
    let it = beside(&[("a.txt", "mine"), ("b.txt", "mine"), ("new", "new")]);
    write(&it.worktree, "a.txt", "theirs");
    let superseded = it.aside.note_superseded(&it.worktree).unwrap();
    assert_eq!(superseded, BTreeSet::from(["a.txt".into()]));
    // Nothing has moved, and what decides is already there.
    assert_eq!(fs::read_dir(&it.worktree).unwrap().count(), 1);
    assert_eq!(fs::read(it.aside.0.join(SUPERSEDED)).unwrap(), b"a.txt\0");

    fs::rename(it.aside.0.join("folder/new"), it.worktree.join("new")).unwrap();
    fs::remove_file(it.worktree.join("a.txt")).unwrap();
    it.aside.merge(&it.worktree).unwrap();
    assert!(!it.worktree.join("a.txt").exists());
    assert_eq!(fs::read(it.worktree.join("b.txt")).unwrap(), b"mine");
}

/// The first merge was cut off, and the list of the next one is newer than the write.
#[test]
fn what_is_written_between_two_merges_is_kept() {
    for written in ["a.txt", "new"] {
        let it = beside(&[("a.txt", "mine"), ("new", "new")]);
        let folder = it.aside.0.join("folder");
        write(&it.worktree, "a.txt", "theirs");
        it.aside.note_superseded(&it.worktree).unwrap();
        assert!(!it.aside.has(UNSURE));
        fs::rename(folder.join("new"), it.worktree.join("new")).unwrap();
        write(&folder, written, "since");
        it.aside.merge(&it.worktree).unwrap();
        let others = it.aside.others(&it.worktree).unwrap();
        assert!(others.is_none(), "{written}");
        // One that was not there before says so itself.
        assert_eq!(it.aside.is_spared(), written == "new");
        assert_eq!(fs::read(folder.join(written)).unwrap(), b"since");
    }
}

/// Only the folder itself is in the list, which says nothing of what is written below.
#[test]
fn what_is_written_into_a_folder_that_became_a_file_is_kept() {
    for (how, is_kept) in [("", false), ("write", true), ("move", true)] {
        let it = beside(&[("sub/x", "mine"), ("new", "new")]);
        let sub = it.aside.0.join("folder/sub");
        // Older than everything here, as a rename leaves it.
        write(&it.worktree, "../old/y", "since");
        write(&it.worktree, "sub", "theirs");
        next_step(&it);
        it.aside.note_superseded(&it.worktree).unwrap();
        assert_eq!(fs::read(it.aside.0.join(SUPERSEDED)).unwrap(), b"sub\0");
        match how {
            "write" => fs::write(sub.join("x"), "since").unwrap(),
            "move" => fs::rename(it.worktree.with_file_name("old"), sub.join("old")).unwrap(),
            _ => {}
        }
        next_step(&it);
        it.aside.merge(&it.worktree).unwrap();
        let others = it.aside.others(&it.worktree).unwrap();
        assert_eq!(others.is_none(), is_kept, "{how}");
    }
}

/// The mark that keeps the rest comes no later than the list that leaves it out.
#[test]
fn a_folder_left_out_is_marked_with_the_list() {
    let it = beside(&[("vendor/.git/HEAD", "mine")]);
    write(&it.worktree, "vendor/.git/HEAD", "theirs");
    it.aside.note_superseded(&it.worktree).unwrap();
    assert!(it.aside.has(UNSURE) && it.aside.is_spared());
}

#[test]
fn a_folder_that_the_undo_deleted_comes_back_only_for_what_is_new() {
    let it = beside(&[("sub/x", "mine"), ("other/x", "mine"), ("other/new", "new")]);
    for name in ["sub/x", "other/x"] {
        write(&it.worktree, name, "theirs");
    }
    let mode = |mode| fs::Permissions::from_mode(mode);
    fs::set_permissions(it.aside.0.join("folder/other"), mode(0o751)).unwrap();
    it.aside.note_superseded(&it.worktree).unwrap();
    for name in ["sub", "other"] {
        fs::remove_dir_all(it.worktree.join(name)).unwrap();
    }
    it.aside.merge(&it.worktree).unwrap();
    assert!(!it.worktree.join("sub").exists());
    let other = it.worktree.join("other");
    assert_eq!(fs::read_dir(&other).unwrap().count(), 1);
    assert!(other.join("new").exists());
    let kind = fs::metadata(other).unwrap();
    assert_eq!(kind.permissions().mode() & 0o777, 0o751);
}

/// Neither it nor what is in it stops the merge of the rest.
#[test]
fn a_folder_that_neither_side_can_read_in_full_is_left_out() {
    let it = beside(&[("sub/mine", "mine"), ("new", "new")]);
    write(&it.worktree, "sub/x", "theirs");
    write(&it.worktree, "sub/deep/x", "theirs");
    let mode = |mode| fs::Permissions::from_mode(mode);
    let closed = [it.aside.0.join("folder/sub"), it.worktree.join("sub/deep")];
    for folder in &closed {
        fs::set_permissions(folder, mode(0o000)).unwrap();
    }
    let _ = it.aside.merge(&it.worktree);
    let superseded = fs::read(it.aside.0.join(SUPERSEDED));
    for folder in &closed {
        fs::set_permissions(folder, mode(0o700)).unwrap();
    }
    assert_eq!(superseded.unwrap(), b"sub/deep\0sub/x\0");
    assert!(it.worktree.join("new").exists());
    assert!(it.aside.is_spared());
    assert!(it.aside.0.join("folder/sub/mine").exists());
}

/// Two folders can go back to one worktree, and those of others are no reason to wait.
#[test]
fn a_worktree_is_waited_for_until_its_last_folder_is_back() {
    let all = GivingBack::default();
    let is_waited_for = |name: &str| all.borrow().iter().any(|it| it == Path::new(name));
    let (one, again) = (
        GoingBack::new(&all, Path::new("one")),
        GoingBack::new(&all, Path::new("one")),
    );
    drop(one);
    assert!(is_waited_for("one") && !is_waited_for("two"));
    drop(again);
    assert!(!is_waited_for("one"));
}

/// The agent is there by then, and has a file where nothing was a moment ago.
#[test]
fn a_file_that_the_agent_makes_meanwhile_is_not_replaced() {
    let it = beside(&[("x", "mine"), ("sub/x", "mine"), ("sub/new", "new")]);
    let folder = it.aside.0.join("folder");
    it.aside.note_superseded(&it.worktree).unwrap();
    let superseded = it.aside.superseded().unwrap();
    write(&it.worktree, "x", "theirs");
    write(&it.worktree, "sub/x", "theirs");
    for (name, is_dir) in [("x", false), ("sub", true)] {
        let path = Path::new(name);
        move_new(&folder, &it.worktree, path, is_dir, &superseded).unwrap();
    }
    for name in ["x", "sub/x"] {
        assert_eq!(fs::read(it.worktree.join(name)).unwrap(), b"theirs");
        assert_eq!(fs::read(folder.join(name)).unwrap(), b"mine");
    }
    assert!(it.worktree.join("sub/new").exists());
    // Nothing else has this version.
    assert_eq!(it.aside.others(&it.worktree).unwrap(), None);
}

/// Where the filesystem has no rename that refuses.
#[test]
fn a_link_replaces_nothing_either() {
    let it = beside(&[("x", "mine"), ("new", "new")]);
    let folder = it.aside.0.join("folder");
    symlink("nowhere", folder.join("link")).unwrap();
    write(&it.worktree, "x", "theirs");
    let link = |name| link_new(&folder.join(name), &it.worktree.join(name));
    assert_eq!(link("x").unwrap_err().kind(), ErrorKind::AlreadyExists);
    assert_eq!(fs::read(it.worktree.join("x")).unwrap(), b"theirs");
    link("new").unwrap();
    link("link").unwrap();
    assert!(fs::read_link(it.worktree.join("link")).is_ok());
    assert_eq!(all_in(&folder).unwrap().len(), 1);
}

/// Between the look at a checkout and its removal somebody can work in it.
#[test]
fn a_checkout_worked_in_since_it_was_looked_at_stays() {
    type Work = fn(&Path);
    let works: [(&str, Work); 4] = [
        (CHECKOUT, |_| ()),
        (CHANGED, |it| write(it, "sub/new", "work")),
        // As long as before.
        (CHANGED, |it| write(it, "sub/x", "mint")),
        (CHANGED, |it| fs::create_dir(it.join("empty")).unwrap()),
    ];
    for (expected, work) in works {
        let it = beside(&[]);
        write(&it.worktree, "sub/x", "mine");
        // Git takes longer than the clock of the filesystem has steps; this does not.
        let file = fs::File::open(it.worktree.join("sub/x")).unwrap();
        file.set_modified(std::time::SystemTime::UNIX_EPOCH)
            .unwrap();
        let clean = listing(&it.worktree).unwrap();
        work(&it.worktree);
        it.aside.take_checkout(&it.worktree, Some(&clean)).unwrap();
        assert!(it.aside.has(expected));
        assert!(!it.worktree.exists());
    }
}

/// As when git deletes one of the files while they are copied: the rest is still there.
#[test]
fn only_modules_that_are_gone_are_nothing_to_save() {
    let it = beside(&[]);
    let from = it.worktree.with_file_name("from");
    let save = || {
        let attached = Attached {
            git: None,
            named: None,
            was_at: it.worktree.clone(),
            record: Some(from.clone()),
        };
        it.aside.detach(attached)
    };
    save().unwrap();
    write(&from, "modules/sub/HEAD", "x");
    fs::remove_dir_all(&it.aside.0).unwrap();
    assert_eq!(save().unwrap_err().kind(), ErrorKind::NotFound);
    assert!(from.join("modules/sub/HEAD").exists());
}

/// Of a repository on another disk.
#[test]
fn a_copy_has_its_name_once_it_is_whole() {
    let root = tempfile::tempdir().unwrap();
    let (from, to) = (root.path().join("from"), root.path().join("modules"));
    write(&from, "sub/HEAD", "x");
    symlink("sub/HEAD", from.join("link")).unwrap();
    // Of a copy that was cut off.
    write(&root.path().join("modules.part"), "old", "old");
    copy_whole(&from, &to).unwrap();
    assert_eq!(fs::read(to.join("link")).unwrap(), b"x");
    assert!(!to.join("old").exists());
    assert_eq!(all_in(root.path()).unwrap().len(), 1);
}

/// The server ended while it removed the source. What is there is whole, unless it is of
/// another record: that one has something else, or something more.
#[test]
fn a_copy_that_is_there_is_not_made_again() {
    let it = beside(&[]);
    let from = it.worktree.with_file_name("from");
    let to = it.aside.0.join(MODULES);
    write(&from, "sub/HEAD", "x");
    write(&from, "other/HEAD", "x");
    // What git's file monitor leaves has nothing to copy.
    let _socket = std::os::unix::net::UnixListener::bind(from.join("socket")).unwrap();
    copy_folder(&from, &to).unwrap();
    fs::remove_dir_all(from.join("sub")).unwrap();
    it.aside.save_modules(&from).unwrap();
    assert!(to.join("sub/HEAD").exists() && !to.join("socket").exists());
    assert!(!from.exists() && !it.aside.0.join("modules-2").exists());

    for (name, contents, saved) in [
        ("sub/HEAD", "y", "modules-2"),
        ("sub/new", "x", "modules-3"),
    ] {
        write(&from, "other/HEAD", "x");
        write(&from, name, contents);
        it.aside.save_modules(&from).unwrap();
        assert!(!from.exists());
        let saved = it.aside.0.join(saved).join(name);
        assert_eq!(fs::read(saved).unwrap(), contents.as_bytes());
    }
    assert_eq!(fs::read(to.join("sub/HEAD")).unwrap(), b"x");
}
