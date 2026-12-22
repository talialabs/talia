//! The program as the command that `codex` runs for the token of an account
//! that the server keeps: it prints the token and nothing else, and starts no
//! server.

use std::io::{Read, Write};
use std::os::unix::net::UnixListener;
use std::process::Command;

use talia_sign_ins::chatgpt::token::COMMAND;

const KEY: &str = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";

#[test]
fn prints_the_token_or_one_sentence() {
    let folder = tempfile::tempdir_in("/tmp").expect("a folder");
    let endpoint = folder.path().join("s");
    let server = UnixListener::bind(&endpoint).expect("a socket");
    let run = || {
        let mut command = Command::new(env!("CARGO_BIN_EXE_talia"));
        command.arg(COMMAND).arg(&endpoint);
        command.args(["codex-work", "here", KEY]);
        // As from an agent's shell, whose variables make the server start anew.
        command.env("HOME", folder.path()).env("CLAUDECODE", "1");
        command.output().expect("the program runs")
    };
    let answers = std::thread::spawn(move || {
        for answer in ["{\"token\":\"a.b.c\"}\n", "no\n"] {
            let (mut asker, _) = server.accept().expect("it asks");
            let mut asked = [0; 1024];
            let length = asker.read(&mut asked).expect("a request");
            assert!(asked[..length].ends_with(b"\n"));
            asker.write_all(answer.as_bytes()).expect("it listens");
        }
    });
    let told = run();
    assert!(told.status.success());
    assert_eq!((&*told.stdout, &*told.stderr), (&b"a.b.c"[..], &b""[..]));
    let refused = run();
    answers.join().expect("both were answered");
    assert_eq!(refused.status.code(), Some(1));
    assert!(refused.stdout.is_empty());
    // The same sentence as upstream's.
    let sentence = "Could not access the managed ChatGPT connection. Reconnect in T3 Code.\n";
    assert_eq!(String::from_utf8_lossy(&refused.stderr), sentence);
    let left = std::fs::read_dir(folder.path()).expect("the folder");
    assert_eq!(left.count(), 1);
}
