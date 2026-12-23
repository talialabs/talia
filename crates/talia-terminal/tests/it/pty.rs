use std::sync::Arc;
use std::time::Duration;

use talia_prims::{Clock, SystemClock};
use talia_terminal::process::terminate;
use talia_terminal::pty::Utf8Decoder;

use crate::support::{alive, gone, kill, run};

const GRACE: Duration = Duration::from_millis(200);

fn clock() -> Arc<dyn Clock> {
    Arc::new(SystemClock::new())
}

#[test]
fn a_program_sees_its_terminal_folder_and_size() -> anyhow::Result<()> {
    let mut shell = run(r#"stty size; echo "$TERM in $PWD"; stty -a; exit 3"#)?;
    assert_eq!(shell.wait()?, (3, 0));
    let folder = shell.home.path().display().to_string();
    assert!(shell.output.contains("20 90\r\n"), "{}", shell.output);
    assert!(
        shell
            .output
            .contains(&format!("xterm-256color in {folder}"))
    );
    for setting in ["ixany", "imaxbel", "brkint", "iutf8"] {
        let on = shell.output.split_whitespace().any(|word| word == setting);
        assert!(on, "{setting} is off: {}", shell.output);
    }
    Ok(())
}

#[test]
fn input_reaches_the_program_and_resizing_is_seen() -> anyhow::Result<()> {
    let mut shell = run("read line; echo got=$line; stty size")?;
    shell.process.resize(40, 10)?;
    shell.process.write(b"hello\r".to_vec())?;
    shell.expect("got=hello")?;
    shell.expect("10 40")?;
    assert_eq!(shell.wait()?, (0, 0));
    Ok(())
}

#[test]
fn an_end_by_signal_is_told_from_an_exit() -> anyhow::Result<()> {
    let mut shell = run("kill -TERM $$")?;
    assert_eq!(shell.wait()?, (0, 15));
    Ok(())
}

#[test]
fn a_process_that_keeps_the_terminal_open_does_not_delay_the_end() -> anyhow::Result<()> {
    let mut shell = run("trap '' HUP; sleep 30 & echo held=$!")?;
    let held = shell.number("held")?;
    assert_eq!(shell.wait()?, (0, 0));
    assert!(alive(held));
    kill(held);
    gone(&[held])
}

#[tokio::test]
async fn closing_kills_the_whole_tree() -> anyhow::Result<()> {
    // An interactive-like shell with jobs, one of them in a group of its own,
    // and one that ignores the polite signals.
    let mut shell = run(r#"set -m
        sleep 30 & echo job=$!
        sh -c 'sleep 30 & echo grandchild=$!; wait' &
        sh -c 'trap "" TERM; echo stubborn=$$; while :; do read x </dev/null; sleep 1; done' &
        wait"#)?;
    let pids = [
        shell.number("job")?,
        shell.number("grandchild")?,
        shell.number("stubborn")?,
        shell.process.pid(),
    ];
    terminate(&shell.process, &clock(), GRACE).await;
    shell.wait()?;
    gone(&pids)
}

#[tokio::test]
async fn a_shell_that_ignores_hang_up_and_terminate_is_killed() -> anyhow::Result<()> {
    let mut shell =
        run("trap '' TERM; trap 'echo hung-up' HUP; echo ready; while :; do read x; done")?;
    shell.expect("ready")?;
    terminate(&shell.process, &clock(), GRACE).await;
    assert_eq!(shell.wait()?, (0, 9));
    Ok(())
}

#[tokio::test]
async fn what_asked_to_outlive_the_terminal_does() -> anyhow::Result<()> {
    let mut shell = run(r#"nohup sleep 30 >/dev/null 2>&1 & echo kept=$!; wait"#)?;
    let kept = shell.number("kept")?;
    // `nohup` ignores the signal before it runs `sleep`.
    while name_of(kept)? != "sleep" {
        std::thread::yield_now();
    }
    terminate(&shell.process, &clock(), GRACE).await;
    shell.wait()?;
    let survived = alive(kept);
    kill(kept);
    assert!(survived);
    gone(&[kept])
}

#[test]
fn characters_cut_by_a_read_are_put_together() {
    let text = "a€😀é";
    for cut in 0..=text.len() {
        let mut decoder = Utf8Decoder::default();
        let (first, second) = text.as_bytes().split_at(cut);
        let joined = decoder.decode(first) + &decoder.decode(second) + &decoder.finish();
        assert_eq!(joined, text, "cut at {cut}");
    }
    let mut decoder = Utf8Decoder::default();
    assert_eq!(decoder.decode(&[b'a', 0xff, 0xe2, 0x82]), "a\u{fffd}");
    assert_eq!(decoder.decode(b"b"), "\u{fffd}b");
    assert_eq!(decoder.decode(&[0xf0, 0x9f]), "");
    assert_eq!(decoder.finish(), "\u{fffd}");
}

/// The program a process runs.
fn name_of(pid: i32) -> anyhow::Result<String> {
    let said = std::process::Command::new("ps")
        .args(["-o", "comm=", "-p", &pid.to_string()])
        .output()?;
    let said = String::from_utf8_lossy(&said.stdout);
    Ok(said
        .trim()
        .rsplit('/')
        .next()
        .unwrap_or_default()
        .to_owned())
}
