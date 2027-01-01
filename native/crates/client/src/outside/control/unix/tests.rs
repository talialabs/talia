use std::os::unix::fs::symlink;

use serde_json::Value;
use talia_prims::js;

use super::*;
use crate::outside::interrupted::{PATIENCE, interrupted};

fn upstream() -> Value {
    let text = include_str!("../../../../tests/upstream/expected/app-control.json");
    serde_json::from_str(text).expect("JSON")
}

fn text(value: &Value) -> &str {
    value.as_str().expect("a string")
}

/// A folder of the test's own, with a path a socket can have.
fn folder() -> tempfile::TempDir {
    tempfile::tempdir_in("/tmp").expect("a folder")
}

fn in_folder(folder: &tempfile::TempDir) -> Address {
    let directory = folder.path().join("d");
    Address {
        socket: directory.join("a.sock"),
        directory,
    }
}

fn line(changes: &str) -> String {
    format!(
        "{{\"version\":1,\"requestId\":\"r-1\",\"type\":\"open-workspace\",\
         \"workspaceRoot\":\"/srv/tower\",\"platform\":\"linux\"{changes}}}\n"
    )
}

fn send(address: &Address, bytes: &str) -> UnixStream {
    let mut stream = UnixStream::connect(&address.socket).expect("a socket");
    // The answer to what is too long can come before all of it is read.
    let _ = stream.write_all(bytes.as_bytes());
    stream
}

fn reply(mut stream: UnixStream) -> String {
    let mut reply = String::new();
    let _ = stream.read_to_string(&mut reply);
    reply
}

/// Serves until the test's process ends, handing every request to the test.
fn serving(control: Control) -> Receiver<(Request, Answer)> {
    let (taken, take) = mpsc::channel();
    std::thread::spawn(move || {
        control.serve(move |request, answer| drop(taken.send((request, answer))));
    });
    take
}

#[test]
fn the_address_is_upstreams() {
    for case in upstream()["addresses"].as_array().expect("addresses") {
        let longest = if case["platform"] == "darwin" {
            103
        } else {
            107
        };
        let user = u32::try_from(case["userId"].as_u64().expect("a number")).expect("a user");
        let found = address(
            "t3code",
            Path::new(text(&case["stateDir"])),
            Path::new(text(&case["tempDir"])),
            user,
            longest,
        );
        assert_eq!(found.socket, Path::new(text(&case["address"])), "{case}");
        assert_eq!(found.directory, Path::new(text(&case["directory"])));
    }
    // The command joins the parts of a path before it hashes it.
    let ours =
        |state: &str, temp: &str| address(NAME, Path::new(state), Path::new(temp), 7, LONGEST_PATH);
    assert_eq!(
        ours("/home/u//.talia/./userdata/", "/var/t/"),
        ours("/home/u/.talia/userdata", "/var/t")
    );
    assert_eq!(
        ours("/home/u/.talia/userdata", "/var/t").directory,
        Path::new("/var/t/talia-7")
    );
}

#[test]
fn the_temporary_directory_is_the_one_the_command_finds() {
    let with = |set: &[(&str, &str)]| {
        temp_dir(|name| {
            set.iter()
                .find(|(key, _)| *key == name)
                .map(|(_, value)| OsString::from(value))
        })
    };
    assert_eq!(with(&[("TMPDIR", "/a"), ("TMP", "/b")]), Path::new("/a"));
    assert_eq!(with(&[("TMPDIR", ""), ("TEMP", "/c")]), Path::new("/c"));
    assert_eq!(with(&[("TMPDIR", "tmp")]), Path::new("/tmp"));
    assert_eq!(with(&[]), Path::new("/tmp"));
}

#[test]
fn a_line_is_answered_as_upstream_answers_it() {
    let folder = folder();
    let address = in_folder(&folder);
    let control = listen(address.clone()).expect("a socket");
    let (seen, asked) = mpsc::channel();
    std::thread::spawn(move || {
        control.serve(move |request, answer| {
            drop(seen.send(request));
            answer.done("project-1", "thread-1");
        });
    });
    for case in upstream()["lines"].as_array().expect("lines") {
        let answered = reply(send(&address, text(&case["send"])));
        assert_eq!(answered, text(&case["reply"]), "{}", case["name"]);
        let received = &case["received"];
        match asked.try_recv() {
            Ok(request) => {
                assert_eq!(request.request_id, text(&received["requestId"]));
                assert_eq!(
                    request.workspace_root,
                    js::trim(text(&received["workspaceRoot"]))
                );
                let platform = text(&received["platform"]).replace("win32", "windows");
                assert_eq!(request.platform, platform);
            }
            Err(_) => assert!(received.is_null(), "{} was not taken", case["name"]),
        }
    }
}

/// What the command's tests recorded it sending (`talia-cli`, `tests/fixtures/app.json`), and
/// an answer it accepts.
#[test]
fn what_the_command_sends_is_taken() {
    let folder = folder();
    let address = in_folder(&folder);
    let asked = serving(listen(address.clone()).expect("a socket"));
    for (root, sent) in [
        ("/srv/project", r#""workspaceRoot":"/srv/project""#),
        ("/srv/some where", r#""workspaceRoot":"/srv/some where""#),
        (
            "/tmp/ünï \"quoted\"",
            r#""workspaceRoot":"/tmp/ünï \"quoted\"""#,
        ),
    ] {
        let id = "8a2f6d0e-0000-4000-8000-000000000000";
        let stream = send(
            &address,
            &format!(
                "{{\"version\":1,\"requestId\":\"{id}\",\"type\":\"open-workspace\",\
                 {sent},\"platform\":\"linux\"}}\n"
            ),
        );
        let (request, answer) = asked.recv().expect("taken");
        assert_eq!(request.workspace_root, root);
        answer.done("p", "t");
        assert_eq!(
            reply(stream),
            format!(
                "{{\"version\":1,\"requestId\":\"{id}\",\"ok\":true,\
                 \"projectId\":\"p\",\"threadId\":\"t\"}}\n"
            )
        );
    }
}

#[test]
fn a_request_ends_as_upstreams_broker_ends_it() {
    let ended = &upstream()["ended"];
    let said = |name: &str| talia_json::stringify(&ended[name]) + "\n";

    let folder = folder();
    let address = in_folder(&folder);
    let asked = serving(listen(address.clone()).expect("a socket"));
    let first = send(&address, &line(""));
    let (_, answer) = asked.recv().expect("taken");
    assert_eq!(reply(send(&address, &line(""))), said("twice"));
    // The caller goes away: the window is told that nothing more is wanted.
    assert!(!answer.gone());
    drop(first);
    while !answer.gone() {
        std::thread::yield_now();
    }
    // The id is free again. Dropped unanswered: there is no window any more.
    let again = send(&address, &line(""));
    drop(asked.recv().expect("taken"));
    assert_eq!(reply(again), said("cleared"));

    let folder = self::folder();
    let address = in_folder(&folder);
    let mut control = listen(address.clone()).expect("a socket");
    control.answer_within = Duration::from_millis(50);
    let asked = serving(control);
    let late = send(&address, &line(""));
    let (_, answer) = asked.recv().expect("taken");
    assert_eq!(reply(late), said("late"));
    assert!(answer.gone(), "nothing is opened for a caller told no");

    let folder = self::folder();
    let address = in_folder(&folder);
    let control = listen(address.clone()).expect("a socket");
    let socket = control.socket();
    let asked = serving(control);
    let waiting = send(&address, &line(""));
    let (_, _answer) = asked.recv().expect("taken");
    socket.close();
    assert_eq!(reply(waiting), said("closing"));
    assert!(!address.socket.exists());
}

#[test]
fn only_a_folder_of_this_users_own_holds_the_socket() {
    let mode = |path: &Path| path.metadata().expect("there").permissions().mode() & 0o777;
    let folder = folder();
    let address = in_folder(&folder);

    // Open to others, it is closed to them.
    std::fs::create_dir(&address.directory).expect("a folder");
    std::fs::set_permissions(&address.directory, std::fs::Permissions::from_mode(0o777))
        .expect("set");
    let control = listen(address.clone()).expect("a socket");
    assert_eq!(mode(&address.directory), 0o700);
    assert_eq!(mode(&address.socket), 0o600);
    assert_eq!(
        std::fs::read_dir(&address.directory)
            .expect("listed")
            .count(),
        1,
        "nothing but the socket"
    );
    drop(control);

    // Another user's.
    let Err(refused) = listen_as(address.clone(), user() + 1) else {
        panic!("another user's folder");
    };
    assert!(refused.to_string().contains("another user"), "{refused}");

    // A link to a folder, and a file, in place of the folder.
    let elsewhere = self::folder();
    for (name, place) in [("link", true), ("file", false)] {
        let directory = folder.path().join(name);
        if place {
            symlink(elsewhere.path(), &directory).expect("a link");
        } else {
            std::fs::write(&directory, "").expect("a file");
        }
        let address = Address {
            socket: directory.join("a.sock"),
            directory,
        };
        assert!(listen(address).is_err(), "{name}");
    }
    assert_eq!(
        std::fs::read_dir(elsewhere.path()).expect("listed").count(),
        0
    );
}

#[test]
fn what_lies_at_the_address_is_replaced_and_what_another_puts_there_is_left() {
    let folder = folder();
    let address = in_folder(&folder);
    std::fs::create_dir(&address.directory).expect("a folder");

    // A link in the socket's place: the link goes, not what it leads to.
    let kept = folder.path().join("kept");
    std::fs::write(&kept, "kept").expect("a file");
    symlink(&kept, &address.socket).expect("a link");
    let mut control = listen(address.clone()).expect("a socket");
    assert!(!address.socket.is_symlink());
    assert_eq!(std::fs::read_to_string(&kept).expect("there"), "kept");

    // The socket goes and is bound again, and callers reach it.
    std::fs::remove_file(&address.socket).expect("removed");
    control.reclaim();
    assert_eq!(
        inode_of(&address.socket).ok(),
        *control.socket.bound(),
        "bound again"
    );
    let socket = control.socket();
    let asked = serving(control);
    let caller = send(&address, &line(""));
    asked.recv().expect("taken").1.done("p", "t");
    assert!(reply(caller).contains("\"ok\":true"));

    // A second app takes the address; the first neither takes it back nor removes it.
    let mut second = listen(address.clone()).expect("a socket");
    let theirs = inode_of(&address.socket).expect("there");
    socket.close();
    assert_eq!(inode_of(&address.socket).ok(), Some(theirs));
    second.reclaim();
    assert_eq!(inode_of(&address.socket).ok(), Some(theirs));

    // One left behind by an app that was killed is taken over.
    drop(second);
    let control = listen(address.clone()).expect("a socket");
    assert_ne!(inode_of(&address.socket).ok(), None);
    control.socket().close();
    assert!(!address.socket.exists());
}

#[test]
fn a_socket_put_in_a_gone_ones_place_is_not_replaced() {
    let folder = folder();
    let address = in_folder(&folder);
    let mut control = listen(address.clone()).expect("a socket");
    std::fs::remove_file(&address.socket).expect("removed");
    std::fs::write(&address.socket, "another's").expect("a file");
    control.reclaim();
    assert_eq!(
        std::fs::read_to_string(&address.socket).expect("there"),
        "another's"
    );
    // Nor is it removed on the way out.
    control.socket().close();
    assert!(address.socket.exists());
}

/// A caller is not lost because a process that the app had started ends while it is heard.
#[test]
fn a_process_that_ends_cuts_no_caller_off() {
    let heard = interrupted(b"half a line", b" and the rest\n", |stream| {
        read_line(stream, Instant::now() + PATIENCE)
    });
    assert!(matches!(heard, Ok(Heard::Line(line)) if line == b"half a line and the rest"));
}

/// Review: callers that say nothing, or half of it, hold eight places for five seconds and no
/// more; the rest is hung up on, and what is asked afterwards is heard.
#[test]
fn many_silent_callers_are_bounded_and_let_go() {
    let folder = folder();
    let address = in_folder(&folder);
    let asked = serving(listen(address.clone()).expect("a socket"));
    let start = Instant::now();
    let silent: Vec<_> = (0..60)
        .map(|n| send(&address, if n % 2 == 0 { "" } else { "{\"version\":1," }))
        .collect();
    std::thread::sleep(Duration::from_millis(500));
    let hung_up = || {
        let hung_up = silent.iter().filter(|stream| {
            stream.set_nonblocking(true).expect("set");
            // A caller whose half line was never read is told so by a reset.
            match (&mut &**stream).read(&mut [0; 8]) {
                Ok(read) => read == 0,
                Err(error) => error.kind() == std::io::ErrorKind::ConnectionReset,
            }
        });
        hung_up.count()
    };
    // On a busy machine one is hung up on a little later, but before the eight are let go of.
    while hung_up() < 60 - CALLERS && start.elapsed() < REQUEST.mul_f32(0.9) {
        std::thread::yield_now();
    }
    assert_eq!(hung_up(), 60 - CALLERS);
    std::thread::sleep(REQUEST);
    // On a busy machine a place is free a little later, and until then a caller is hung up on.
    let mut tries = 0;
    let caller = loop {
        let caller = send(&address, &line(""));
        if let Ok((_, answer)) = asked.recv_timeout(Duration::from_secs(1)) {
            answer.done("p", "t");
            break caller;
        }
        tries += 1;
        assert!(tries < 20, "the places are never free again");
    };
    assert!(reply(caller).contains("\"ok\":true"));
}

/// Review: a caller that ends its side after the line, as `nc -N` does, and as Node treats it.
#[test]
fn a_caller_that_closes_its_side_is_taken_for_gone() {
    let folder = folder();
    let address = in_folder(&folder);
    let asked = serving(listen(address.clone()).expect("a socket"));
    let caller = send(&address, &line(""));
    let (_, answer) = asked.recv().expect("taken");
    caller.shutdown(std::net::Shutdown::Write).expect("closed");
    while !answer.gone() {
        std::thread::yield_now();
    }
    assert_eq!(reply(caller), "");
}

/// Review: deep and odd JSON ends in an answer, not in a stack that overflows.
#[test]
fn json_that_never_ends_its_brackets_is_refused() {
    let folder = folder();
    let address = in_folder(&folder);
    let _asked = serving(listen(address.clone()).expect("a socket"));
    let deep = "[".repeat(60_000) + "\n";
    assert!(reply(send(&address, &deep)).contains("not valid JSON"));
}
