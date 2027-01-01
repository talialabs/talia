//! A machine over SSH is tried again after its connection ended: when, for what reasons not, and what
//! the person is told and can press. The time stands still unless a test moves it on, and chance
//! gives the longest wait.

use std::cell::Cell;
use std::time::Duration;

use rune::{Key, KeyEvent, NetworkKind, NetworkStatus, Runtime};
use talia_native::app::App;
use talia_native_client::{Store, Wake};

use crate::FRAME;
use crate::connect::some_frames;
use crate::server::{now, until};
use crate::ssh::{Machines, added, answer, asked, connected};

const NO_ROUTE: &str = "ssh: connect to host devbox port 22: No route to host\n";
const HOUR: i64 = 3_600_000;

thread_local! {
    static BEGAN: i64 = now();
    static LATER: Cell<i64> = const { Cell::new(0) };
}

fn clock() -> i64 {
    BEGAN.with(|began| began + LATER.get())
}

fn passes(milliseconds: i64) {
    LATER.set(LATER.get() + milliseconds);
}

fn open(machines: &Machines) -> Runtime<App> {
    let mut runtime = machines.open_at(&machines.store(), clock);
    runtime.state.ssh.chance.0 = || 1.0;
    runtime
}

/// Added without a question, as with a key that needs none.
fn unasked() -> (Machines, Runtime<App>, String) {
    let machines = Machines::new();
    machines.asks(&[]);
    let mut runtime = open(&machines);
    runtime.click("ssh-open");
    runtime.frame(FRAME);
    runtime.click("ssh-host:devbox");
    until(&mut runtime, "the machine's screen", connected);
    let id = runtime.state.machines.current.clone().expect("shown");
    (machines, runtime, id)
}

/// The connection ends, and the first wait is over.
fn drops(machines: &Machines, runtime: &mut Runtime<App>, id: &str) {
    machines.break_off();
    until(runtime, "the end", |runtime| {
        !runtime.state.ssh.linked(id) && left(runtime, id).is_some()
    });
    until(runtime, "the client to notice", |runtime| {
        !connected(runtime)
    });
    assert_eq!(left(runtime, id), Some(250));
    passes(250);
}

/// Until the next try, while one is waited for.
fn left(runtime: &Runtime<App>, id: &str) -> Option<i64> {
    runtime.state.ssh.next_try(id).map(|at| at - clock())
}

fn until_waits(runtime: &mut Runtime<App>, id: &str) -> i64 {
    until(runtime, "the failure", |runtime| {
        !runtime.state.ssh.connecting(id) && left(runtime, id).is_some_and(|left| left > 0)
    });
    left(runtime, id).expect("a wait")
}

/// It is over with it: nothing is waited for or under way.
fn until_given_up(runtime: &mut Runtime<App>, id: &str) {
    until(runtime, "the end of trying", |runtime| {
        let ssh = &runtime.state.ssh;
        ssh.trouble(id).is_some() && !ssh.connecting(id) && ssh.next_try(id).is_none()
    });
}

/// Neither time nor a wake begins anything.
fn stays_given_up(machines: &Machines, runtime: &mut Runtime<App>) {
    let tries = machines.sign_ins();
    passes(HOUR);
    some_frames(runtime);
    for wake in [Wake::Seen, Wake::Slept, Wake::Network] {
        runtime.state.woke(wake);
    }
    some_frames(runtime);
    assert_eq!(machines.sign_ins(), tries, "it was tried by itself");
    assert!(!asked(runtime));
    let (title, _) = banner(runtime);
    assert!(title.ends_with("is offline"), "{title}");
}

/// What the banner says: its title, and all else.
fn banner(runtime: &Runtime<App>) -> (String, String) {
    let main = runtime.state.main().expect("a server is shown");
    let banner = main.connection_banner().expect("a banner");
    let more = [
        banner.countdown,
        banner.headline,
        banner.reason,
        banner.advice,
    ];
    let more: Vec<String> = more.into_iter().flatten().collect();
    (banner.title, more.join("\n"))
}

/// The notices of it that are still there: each goes after a while.
fn told(runtime: &Runtime<App>) -> usize {
    let main = runtime.state.main().expect("a server is shown");
    let said = main.notices_said().into_iter();
    said.filter(|(_, title, _)| title.ends_with("is not connected"))
        .count()
}

#[test]
fn a_try_that_failed_is_followed_by_another() {
    let (machines, mut runtime, id) = unasked();
    machines.fails(NO_ROUTE);
    let tries = machines.sign_ins();
    drops(&machines, &mut runtime, &id);
    assert_eq!(until_waits(&mut runtime, &id), 4_000);
    assert_eq!(machines.sign_ins(), tries + 1);

    passes(3_999);
    some_frames(&mut runtime);
    assert_eq!(machines.sign_ins(), tries + 1, "it is too soon");
    let (title, more) = banner(&runtime);
    assert!(title.ends_with("is reconnecting"), "{title}");
    assert!(more.contains("Trying again in 1s"), "{more}");
    assert!(more.contains("SSH could not reach"), "{more}");

    machines.asks(&[]);
    passes(1);
    until(&mut runtime, "the connection", connected);
    assert!(runtime.state.ssh.linked(&id));
    assert_eq!(runtime.state.ssh.trouble(&id), None);

    let log = machines.log();
    for part in [
        "ended after",
        "ssh_unreachable (no route to host), next try in 4 s",
        "connected",
    ] {
        assert!(log.contains(part), "{part}: {log}");
    }
    assert!(!log.contains("devbox"), "{log}");
}

#[test]
fn the_waits_grow_to_five_minutes_and_one_notice_is_shown() {
    let (machines, mut runtime, id) = unasked();
    machines.fails(NO_ROUTE);
    drops(&machines, &mut runtime, &id);
    let mut waits = Vec::new();
    until_waits(&mut runtime, &id);
    assert_eq!(told(&runtime), 1);
    for _ in 0..9 {
        let wait = until_waits(&mut runtime, &id);
        waits.push(wait / 1_000);
        passes(wait);
        // It is seen that the wait is over before the next one is looked for.
        until(&mut runtime, "the next try", |runtime| {
            runtime.state.ssh.next_try(&id) != Some(clock())
        });
    }
    assert_eq!(waits, [4, 8, 16, 32, 64, 128, 256, 300, 300]);
    until_waits(&mut runtime, &id);
    assert_eq!(told(&runtime), 0, "it was told again");
}

#[test]
fn without_a_network_nothing_is_tried_until_it_is_back() {
    let (machines, mut runtime, id) = unasked();
    runtime.state.network_changed(NetworkStatus::OFFLINE);
    let tries = machines.sign_ins();
    drops(&machines, &mut runtime, &id);
    for _ in 0..3 {
        passes(HOUR);
        some_frames(&mut runtime);
    }
    assert_eq!(machines.sign_ins(), tries, "there is no route");
    let (title, more) = banner(&runtime);
    assert!(title.ends_with("is reconnecting"), "{title}");
    assert!(more.contains("This device has no network"), "{more}");
    assert!(!more.contains("Trying again in"), "{more}");

    let wifi = NetworkStatus::new(true, false, false, NetworkKind::Wifi);
    runtime.state.network_changed(wifi);
    until(&mut runtime, "the connection", connected);
    assert_eq!(machines.sign_ins(), tries + 1);
}

/// The system may be wrong about the network, so a press is one all the same.
#[test]
fn a_press_tries_also_without_a_network() {
    let (machines, mut runtime, id) = unasked();
    runtime.state.network_changed(NetworkStatus::OFFLINE);
    drops(&machines, &mut runtime, &id);
    some_frames(&mut runtime);
    runtime.state.retry_connection();
    until(&mut runtime, "the connection", connected);
}

#[test]
fn a_network_that_is_back_is_not_waited_for_and_the_waits_begin_anew() {
    let (machines, mut runtime, id) = unasked();
    machines.fails(NO_ROUTE);
    drops(&machines, &mut runtime, &id);
    for wake in [Wake::Slept, Wake::Network] {
        for expected in [4_000, 8_000] {
            // After the first wake the first wait is one of two seconds.
            let wait = until_waits(&mut runtime, &id);
            assert!(wait <= expected, "{wait}");
            passes(wait);
            until(&mut runtime, "the next try", |runtime| {
                runtime.state.ssh.next_try(&id) != Some(clock())
            });
        }
        assert!(until_waits(&mut runtime, &id) >= 8_000);
        let tries = machines.sign_ins();
        runtime.state.woke(wake);
        until(&mut runtime, "a try at once", |_| {
            machines.sign_ins() > tries
        });
        assert_eq!(until_waits(&mut runtime, &id), 2_000);
    }
}

/// Lets so many tries fail. The wait after the last one.
fn fail(runtime: &mut Runtime<App>, id: &str, times: usize) -> i64 {
    for _ in 0..times {
        let wait = until_waits(runtime, id);
        passes(wait);
        until(runtime, "the next try", |runtime| {
            runtime.state.ssh.next_try(id) != Some(clock())
        });
    }
    until_waits(runtime, id)
}

/// A network that drops the connection and lets nobody in for a while.
#[test]
fn a_connection_that_is_closed_before_the_sign_in_is_tried_until_it_is_there() {
    let (machines, mut runtime, id) = unasked();
    machines.fails("Connection closed by 192.0.2.7 port 22\n");
    drops(&machines, &mut runtime, &id);
    assert_eq!(until_waits(&mut runtime, &id), 4_000);
    assert_eq!(told(&runtime), 1);
    // As over any connection, the banner is quiet for the first two seconds: most are back by then.
    let main = runtime.state.main().expect("a server is shown");
    assert!(main.connection_banner().is_none());
    passes(2_000);
    some_frames(&mut runtime);
    let (title, more) = banner(&runtime);
    assert!(title.ends_with("is reconnecting"), "{title}");
    assert!(more.contains("Trying again in 2s"), "{more}");
    let wait = fail(&mut runtime, &id, 6);
    assert_eq!(wait, 256_000);
    assert_eq!(told(&runtime), 0, "it was told again");
    machines.asks(&[]);
    passes(wait);
    until(&mut runtime, "the connection", connected);
}

/// Some servers refuse a sign-in in the words of a network that fails, and shut out who comes often.
#[test]
fn a_look_at_the_window_tries_at_most_every_half_minute_and_the_waits_go_on() {
    let (machines, mut runtime, id) = unasked();
    machines.fails(NO_ROUTE);
    drops(&machines, &mut runtime, &id);
    assert_eq!(fail(&mut runtime, &id, 4), 64_000);
    let tries = machines.sign_ins();
    for _ in 0..3 {
        passes(9_000);
        runtime.state.woke(Wake::Seen);
        some_frames(&mut runtime);
    }
    assert_eq!(machines.sign_ins(), tries);
    assert_eq!(left(&runtime, &id), Some(37_000));
    passes(3_000);
    runtime.state.woke(Wake::Seen);
    until(&mut runtime, "a try at once", |_| {
        machines.sign_ins() > tries
    });
    assert_eq!(until_waits(&mut runtime, &id), 128_000);
}

#[test]
fn a_network_that_changes_during_a_try_begins_another_one_and_the_waits() {
    let (machines, mut runtime, id) = unasked();
    machines.fails(NO_ROUTE);
    drops(&machines, &mut runtime, &id);
    let wait = fail(&mut runtime, &id, 4);
    let tries = machines.sign_ins();
    machines.hangs();
    passes(wait);
    until(&mut runtime, "the try", |_| machines.sign_ins() > tries);
    changes(&mut runtime, 3, 500);
    assert_eq!(machines.sign_ins(), tries + 1);
    assert!(runtime.state.ssh.connecting(&id));

    // The try has had its time when the network changes once more.
    passes(6_500);
    machines.fails(NO_ROUTE);
    runtime.state.woke(Wake::Network);
    assert_eq!(until_waits(&mut runtime, &id), 2_000);
    assert_eq!(machines.sign_ins(), tries + 2);
}

/// A connection that ended is tried again, and that try hangs. How many there were before it.
fn hanging(machines: &Machines, runtime: &mut Runtime<App>, id: &str) -> usize {
    drops(machines, runtime, id);
    let tries = machines.sign_ins();
    until(runtime, "the try", |_| machines.sign_ins() > tries);
    tries
}

/// Changes of the network, so many and so far apart.
fn changes(runtime: &mut Runtime<App>, times: usize, apart: i64) {
    for _ in 0..times {
        passes(apart);
        runtime.state.woke(Wake::Network);
        some_frames(runtime);
    }
}

/// The last of several changes came after the try began: that one may hang on the way of before, for
/// the ten seconds that `ssh` gives it, or longer.
#[test]
fn a_try_that_hangs_since_before_a_change_is_replaced_once_after_eight_seconds() {
    let (machines, mut runtime, id) = unasked();
    machines.hangs();
    let tries = hanging(&machines, &mut runtime, &id);
    changes(&mut runtime, 1, 1_900);
    passes(6_099);
    some_frames(&mut runtime);
    assert_eq!(machines.sign_ins(), tries + 1, "too soon");
    // The network changes once more, and goes on while the next one hangs as well.
    machines.hangs_and_fails(NO_ROUTE);
    changes(&mut runtime, 1, 0);
    passes(1);
    until(&mut runtime, "the next try", |_| {
        machines.sign_ins() > tries + 1
    });
    changes(&mut runtime, 12, 1_000);
    changes(&mut runtime, 1, 10_000);
    assert_eq!(machines.sign_ins(), tries + 2, "a second time");

    // That one ended by itself: what is tried after it can be replaced again.
    machines.goes_on();
    let wait = until_waits(&mut runtime, &id);
    machines.hangs();
    passes(wait);
    until(&mut runtime, "the try after it", |_| {
        machines.sign_ins() > tries + 2
    });
    machines.asks(&[]);
    changes(&mut runtime, 1, 1_000);
    passes(7_000);
    until(&mut runtime, "the connection", connected);
    assert_eq!(machines.sign_ins(), tries + 4);
}

/// Nobody knows from outside whether it hangs or is slow, or whether a key waits to be approved.
#[test]
fn a_slow_sign_in_gets_there_through_a_change_of_the_network() {
    let (machines, mut runtime, id) = unasked();
    machines.hangs();
    let tries = hanging(&machines, &mut runtime, &id);
    changes(&mut runtime, 1, 1_900);
    passes(1_100);
    some_frames(&mut runtime);
    assert_eq!(machines.sign_ins(), tries + 1);
    machines.goes_on();
    until(&mut runtime, "the connection", connected);
    assert_eq!(machines.sign_ins(), tries + 1);
}

/// One that takes less than eight seconds gets there at once, and a longer one with the second try.
#[test]
fn changes_that_keep_coming_do_not_stop_a_sign_in() {
    let (machines, mut runtime, id) = unasked();
    machines.hangs();
    let tries = hanging(&machines, &mut runtime, &id);
    changes(&mut runtime, 6, 500);
    changes(&mut runtime, 1, 3_000);
    assert_eq!(machines.sign_ins(), tries + 1);
    changes(&mut runtime, 1, 3_000);
    until(&mut runtime, "the second try", |_| {
        machines.sign_ins() > tries + 1
    });
    changes(&mut runtime, 5, 3_000);
    assert_eq!(machines.sign_ins(), tries + 2);
    machines.goes_on();
    until(&mut runtime, "the connection", connected);
    assert_eq!(machines.sign_ins(), tries + 2);
}

/// As upstream remembers a wake: the wait after it is the first one, not the next longer one.
#[test]
fn a_try_that_fails_by_itself_after_a_change_is_soon_followed_by_another() {
    for (times, wait) in [(0, 4_000), (1, 2_000)] {
        let (machines, mut runtime, id) = unasked();
        machines.hangs_and_fails(NO_ROUTE);
        let tries = hanging(&machines, &mut runtime, &id);
        changes(&mut runtime, times, 1_900);
        machines.goes_on();
        assert_eq!(until_waits(&mut runtime, &id), wait);
        assert_eq!(machines.sign_ins(), tries + 1);
    }
}

/// The system says nothing where only the router lost the internet.
#[test]
fn an_internet_that_is_back_has_it_tried_at_once() {
    let (machines, mut runtime, id) = unasked();
    machines.fails(NO_ROUTE);
    drops(&machines, &mut runtime, &id);
    fail(&mut runtime, &id, 4);
    let tries = machines.sign_ins();
    let heard = runtime.state.internet.heard.clone();
    heard.new_network();
    heard.lose();
    some_frames(&mut runtime);
    assert_eq!(machines.sign_ins(), tries);
    let place = url::Url::parse("https://service.example.com").expect("an address");
    heard.answered(&place);
    until(&mut runtime, "a try at once", |_| {
        machines.sign_ins() > tries
    });
}

#[test]
fn the_button_makes_a_new_connection_at_once() {
    let (machines, mut runtime, id) = unasked();
    machines.fails(NO_ROUTE);
    drops(&machines, &mut runtime, &id);
    for _ in 0..4 {
        let wait = until_waits(&mut runtime, &id);
        passes(wait);
        until(&mut runtime, "the next try", |runtime| {
            runtime.state.ssh.next_try(&id) != Some(clock())
        });
    }
    assert_eq!(until_waits(&mut runtime, &id), 64_000);
    let tries = machines.sign_ins();
    runtime.state.retry_connection();
    until(&mut runtime, "a try", |_| machines.sign_ins() > tries);
    assert_eq!(until_waits(&mut runtime, &id), 2_000, "the waits go on");

    machines.asks(&[]);
    runtime.state.ssh_connect_asked(&id);
    until(&mut runtime, "the connection", connected);
}

/// The server there has ended, and `ssh` still runs: nothing else would start it again.
#[test]
fn the_button_also_helps_where_only_the_server_has_gone() {
    let (machines, mut runtime, id) = unasked();
    passes(HOUR);
    some_frames(&mut runtime);
    let tries = machines.sign_ins();
    machines.stop_server();
    until(&mut runtime, "its end", |runtime| !connected(runtime));
    some_frames(&mut runtime);
    // It was there for an hour, and is away for a moment: nobody signs in for that.
    passes(3_000);
    runtime.state.retry_connection();
    some_frames(&mut runtime);
    assert!(runtime.state.ssh.linked(&id));
    assert_eq!(machines.sign_ins(), tries);
    passes(7_000);
    runtime.state.retry_connection();
    until(&mut runtime, "the connection", connected);
    assert_eq!(machines.sign_ins(), tries + 1);
}

/// Over the connection that is there, so nobody is asked for anything.
#[test]
fn a_server_that_crashed_is_started_again_without_a_press() {
    let (machines, mut runtime, id) = unasked();
    let tries = machines.sign_ins();
    machines.crash_server();
    until(&mut runtime, "its end", |runtime| !connected(runtime));
    some_frames(&mut runtime);
    passes(10_000);
    until(&mut runtime, "the connection", connected);
    assert!(runtime.state.ssh.linked(&id));
    assert_eq!(machines.sign_ins(), tries);
}

/// The client has noticed the end. When the machine is asked what became of its server.
fn until_noticed(runtime: &mut Runtime<App>, id: &str) -> Option<i64> {
    until(runtime, "the client to notice", |runtime| {
        !connected(runtime) && runtime.state.ssh.next_revival(id).is_some()
    });
    runtime.state.ssh.next_revival(id)
}

/// Until the machine has said what became of its server, and the next question waits.
fn until_heard(runtime: &mut Runtime<App>, id: &str, before: Option<i64>) -> i64 {
    until(runtime, "the machine's answer", |runtime| {
        let next = runtime.state.ssh.next_revival(id);
        next.is_some_and(|at| at > clock()) && next != before
    });
    runtime.state.ssh.next_revival(id).expect("a wait") - clock()
}

#[test]
fn a_server_that_was_stopped_is_left_so_until_a_press() {
    let (machines, mut runtime, id) = unasked();
    let tries = machines.sign_ins();
    machines.stop_server();
    let asks = until_noticed(&mut runtime, &id);
    until(&mut runtime, "its last word", |_| {
        machines.serving().is_none()
    });
    passes(5_000);
    // It may be on its way back.
    assert_eq!(until_heard(&mut runtime, &id, asks), 10_000);
    let (title, more) = banner(&runtime);
    assert!(title.ends_with("is reconnecting"), "{title}");
    assert!(!more.contains("has ended"), "{more}");
    let asks = runtime.state.ssh.next_revival(&id);
    passes(10_000);
    until_heard(&mut runtime, &id, asks);
    let (title, more) = banner(&runtime);
    assert!(title.ends_with("is offline"), "{title}");
    assert!(more.contains("has ended"), "{more}");
    for _ in 0..3 {
        let asks = runtime.state.ssh.next_revival(&id);
        passes(HOUR);
        until_heard(&mut runtime, &id, asks);
    }
    assert_eq!(machines.serving(), None, "it was started");
    assert_eq!(machines.sign_ins(), tries);
    assert!(
        machines
            .log()
            .contains("its server ended in order: left so")
    );

    runtime.state.retry_connection();
    until(&mut runtime, "the connection", connected);
    assert_eq!(machines.sign_ins(), tries + 1);
}

/// Whether the process is over, also where nobody has asked how it ended.
fn has_ended(pid: u32) -> bool {
    let asked = std::process::Command::new("ps")
        .args(["-o", "stat=", "-p", &pid.to_string()])
        .output();
    let state = asked.expect("ps").stdout;
    state.trim_ascii().is_empty() || state.trim_ascii().starts_with(b"Z")
}

/// As with a service that starts its server again.
#[test]
fn a_server_that_is_back_only_after_the_first_question_is_followed() {
    let (machines, mut runtime, id) = unasked();
    let tries = machines.sign_ins();
    let before = machines.serving().expect("a server there");
    machines.stop_server();
    let asks = until_noticed(&mut runtime, &id);
    until(&mut runtime, "its last word", |_| {
        machines.serving().is_none()
    });
    passes(5_000);
    until_heard(&mut runtime, &id, asks);
    // Its record goes before it lets go of its data, and a service waits for the end of the process.
    until(&mut runtime, "its end", |_| has_ended(before));
    let mut server = machines.serves_again();
    until(&mut runtime, "the new server", |_| {
        machines.serving() == Some(server.id())
    });
    passes(10_000);
    until(&mut runtime, "the connection", connected);
    assert!(runtime.state.ssh.linked(&id));
    assert_eq!(machines.sign_ins(), tries);
    assert_eq!(machines.serving(), Some(server.id()));
    server.kill().expect("its end");
    server.wait().expect("its end");
}

#[test]
fn a_press_before_the_machine_has_surely_answered_is_kept() {
    let (machines, mut runtime, id) = unasked();
    let tries = machines.sign_ins();
    machines.stop_server();
    let asks = until_noticed(&mut runtime, &id);
    until(&mut runtime, "its last word", |_| {
        machines.serving().is_none()
    });
    passes(5_000);
    until(&mut runtime, "the question", |runtime| {
        runtime.state.ssh.next_revival(&id) != asks
    });
    runtime.state.retry_connection();
    until_heard(&mut runtime, &id, asks);
    assert_eq!(machines.sign_ins(), tries, "it may be on its way back");
    passes(10_000);
    until(&mut runtime, "the connection", connected);
    assert_eq!(machines.sign_ins(), tries + 1);
}

/// A press that waits for the machine's word is when the person pressed: what they typed since
/// counts, and otherwise the question has the keyboard without a click.
#[test]
fn what_is_typed_while_a_press_waits_keeps_the_keyboard() {
    for has_typed in [false, true] {
        crate::still::forget();
        let (machines, mut runtime, id) = unasked();
        machines.stop_server();
        let asks = until_noticed(&mut runtime, &id);
        until(&mut runtime, "its last word", |_| {
            machines.serving().is_none()
        });
        passes(5_000);
        until(&mut runtime, "the question to the machine", |runtime| {
            runtime.state.ssh.next_revival(&id) != asks
        });
        machines.asks(&[["me@devbox's password: ", "a-password-of-the-test"]]);
        runtime.update(|app, tx| {
            app.retry_connection();
            tx.blur();
        });
        runtime.frame(FRAME);
        if has_typed {
            runtime.key(KeyEvent::from(Key::Text("x".to_owned())));
        }
        until_heard(&mut runtime, &id, asks);
        passes(10_000);
        until(&mut runtime, "the password's question", asked);
        let (question, _) = runtime.state.ssh.asked().expect("asked");
        assert_eq!(question.quiet, has_typed);
    }
}

/// Until the start that is held there runs. The number of its process.
fn until_begun(machines: &Machines, runtime: &mut Runtime<App>) -> String {
    let file = machines.there().join("begun");
    until(runtime, "the start", |_| file.exists());
    let pid = std::fs::read_to_string(file).expect("its number");
    pid.trim().to_owned()
}

#[test]
fn a_press_during_a_long_start_waits_for_that_start() {
    let (machines, mut runtime, id) = unasked();
    let tries = machines.sign_ins();
    machines.holds_starts();
    machines.crash_server();
    until_noticed(&mut runtime, &id);
    passes(5_000);
    let pid = until_begun(&machines, &mut runtime);
    passes(40_000);
    for _ in 0..2 {
        runtime.state.retry_connection();
        some_frames(&mut runtime);
    }
    assert!(runtime.state.ssh.linked(&id));
    let main = runtime.state.main().expect("a server is shown");
    let said = main.notices_said().into_iter();
    let said = said.filter(|(_, title, _)| title.starts_with("Looking after talia"));
    assert_eq!(said.count(), 1, "nobody was told why nothing begins");
    std::fs::write(machines.there().join("goes"), "").expect("a file");
    until(&mut runtime, "the connection", connected);
    assert_eq!(machines.sign_ins(), tries);
    assert_eq!(machines.serving().map(|it| it.to_string()), Some(pid));
}

/// The computer sleeps while the server starts, which then is there.
#[test]
fn a_press_does_not_run_out_while_its_question_is_under_way() {
    let (machines, mut runtime, id) = unasked();
    machines.holds_starts();
    machines.crash_server();
    until_noticed(&mut runtime, &id);
    passes(5_000);
    until_begun(&machines, &mut runtime);
    runtime.state.retry_connection();
    some_frames(&mut runtime);
    passes(6 * 60_000);
    some_frames(&mut runtime);
    assert_eq!(notices(&runtime, "was not started"), [""; 0]);
    std::fs::write(machines.there().join("goes"), "").expect("a file");
    until(&mut runtime, "the connection", connected);
    assert_eq!(notices(&runtime, "was not started"), [""; 0]);
}

/// The notices with this in their title: the words of each.
fn notices(runtime: &Runtime<App>, part: &str) -> Vec<String> {
    let main = runtime.state.main().expect("a server is shown");
    let said = main.notices_said().into_iter();
    said.filter(|(_, title, _)| title.contains(part))
        .map(|(_, title, words)| format!("{title}\n{words:?}"))
        .collect()
}

/// Nothing is asked then, and the server is not started hours later for that press.
#[test]
fn a_press_without_a_network_says_so_and_counts_for_five_minutes() {
    let (machines, mut runtime, id) = unasked();
    let tries = machines.sign_ins();
    machines.stop_server();
    let asks = until_noticed(&mut runtime, &id);
    until(&mut runtime, "its last word", |_| {
        machines.serving().is_none()
    });
    passes(5_000);
    until_heard(&mut runtime, &id, asks);
    runtime.state.network_changed(NetworkStatus::OFFLINE);
    some_frames(&mut runtime);
    runtime.state.retry_connection();
    some_frames(&mut runtime);
    let said = notices(&runtime, "is not started yet");
    assert!(
        said.len() == 1 && said[0].contains("no network"),
        "{said:?}"
    );
    assert_eq!(notices(&runtime, "Looking after talia"), [""; 0]);

    passes(5 * 60_000);
    some_frames(&mut runtime);
    assert_eq!(notices(&runtime, "was not started").len(), 1);
    let wifi = NetworkStatus::new(true, false, false, NetworkKind::Wifi);
    runtime.state.network_changed(wifi);
    for _ in 0..2 {
        let asks = runtime.state.ssh.next_revival(&id);
        passes(HOUR);
        until_heard(&mut runtime, &id, asks);
    }
    assert_eq!(machines.sign_ins(), tries, "the old press counted");
    assert_eq!(machines.serving(), None, "it was started");
    runtime.state.retry_connection();
    until(&mut runtime, "the connection", connected);
}

#[test]
fn a_press_whose_question_has_no_answer_in_time_is_not_dropped_without_a_word() {
    let machines = Machines::new();
    machines.asks(&[]);
    let mut runtime = open(&machines);
    // Longer than a server needs for its start, and shorter than the script waits for one.
    runtime.state.ssh.options.patience = Duration::from_secs(15);
    runtime.click("ssh-open");
    runtime.frame(FRAME);
    runtime.click("ssh-host:devbox");
    until(&mut runtime, "the machine's screen", connected);
    let id = runtime.state.machines.current.clone().expect("shown");
    let tries = machines.sign_ins();
    machines.holds_starts();
    machines.crash_server();
    until_noticed(&mut runtime, &id);
    passes(5_000);
    until_begun(&machines, &mut runtime);
    runtime.state.retry_connection();
    until(&mut runtime, "a word", |runtime| {
        !notices(runtime, "was not started").is_empty()
    });
    let said = notices(&runtime, "was not started");
    assert!(said[0].contains("did not answer"), "{said:?}");
    assert_eq!(machines.sign_ins(), tries);

    // The button works again.
    std::fs::write(machines.there().join("goes"), "").expect("a file");
    passes(10_000);
    runtime.state.retry_connection();
    until(&mut runtime, "the connection", connected);
}

#[test]
fn a_machine_that_is_removed_during_a_start_has_no_server_after_it() {
    let (machines, mut runtime, id) = unasked();
    machines.holds_starts();
    machines.crash_server();
    until_noticed(&mut runtime, &id);
    passes(5_000);
    let pid = until_begun(&machines, &mut runtime);
    runtime.update(|app, tx| app.remove_machine(&id, tx));
    until(&mut runtime, "the end of the start", |_| {
        let ps = std::process::Command::new("ps")
            .args(["-o", "stat=", "-p", &pid])
            .output()
            .expect("ps");
        let state = String::from_utf8_lossy(&ps.stdout).trim().to_owned();
        state.is_empty() || state.starts_with('Z')
    });
}

/// The one that had started the server starts it again, and the other one finds it.
#[test]
fn of_two_apps_one_starts_the_server_and_both_are_back() {
    let (machines, mut first, id) = unasked();
    let store = Store::new(machines.there().with_file_name("store2"));
    let mut second = machines.open_at(&store, clock);
    second.state.ssh.chance.0 = || 1.0;
    second.click("ssh-open");
    second.frame(FRAME);
    second.click("ssh-host:devbox");
    until(&mut second, "the machine's screen", connected);
    let tries = machines.sign_ins();
    let crashed = machines.serving();
    machines.crash_server();
    until_noticed(&mut first, &id);
    let asks = until_noticed(&mut second, &id);
    passes(5_000);
    // The other one asks first, when nothing runs yet.
    until_heard(&mut second, &id, asks);
    assert_eq!(machines.serving(), crashed, "the wrong one started it");
    until(&mut first, "the connection", connected);
    let started = machines.serving();
    assert_ne!(started, crashed);
    passes(10_000);
    until(&mut second, "the connection of the other", connected);
    assert_eq!(machines.serving(), started);
    assert_eq!(machines.sign_ins(), tries);
}

#[test]
fn a_server_that_crashed_stays_so_on_a_machine_that_is_switched_off() {
    let (machines, mut runtime, id) = unasked();
    machines.crash_server();
    let crashed = machines.serving();
    until_noticed(&mut runtime, &id);
    runtime.update(|app, tx| app.press_switch(&id, tx));
    until(&mut runtime, "it is off", |runtime| {
        runtime.state.is_switched_off(&id) && !runtime.state.ssh.linked(&id)
    });
    passes(HOUR);
    some_frames(&mut runtime);
    assert_eq!(runtime.state.ssh.next_revival(&id), None);
    assert_eq!(machines.serving(), crashed, "it was started");
}

#[test]
fn a_server_that_cannot_start_any_more_is_started_less_and_less() {
    let (machines, mut runtime, id) = unasked();
    // It was well for long, so the waits are from the beginning.
    passes(HOUR);
    some_frames(&mut runtime);
    machines.breaks_program("#!/bin/sh\necho 'No space left on device' >&2\nexit 1\n");
    machines.crash_server();
    let mut asks = until_noticed(&mut runtime, &id);
    passes(5_000);
    let mut waits = Vec::new();
    for _ in 0..4 {
        let wait = until_heard(&mut runtime, &id, asks);
        waits.push(wait);
        asks = runtime.state.ssh.next_revival(&id);
        passes(wait);
    }
    assert_eq!(waits, [2_000, 4_000, 8_000, 16_000]);
    let wait = until_heard(&mut runtime, &id, asks);
    let (title, more) = banner(&runtime);
    assert!(title.ends_with("is reconnecting"), "{title}");
    assert!(more.contains("crashed"), "{more}");

    machines.mends_program();
    passes(wait);
    until(&mut runtime, "the connection", connected);
    assert!(runtime.state.ssh.linked(&id));
}

/// `ssh` would notice it only after 45 seconds.
#[test]
fn a_connection_that_died_in_a_sleep_is_made_again_without_a_press() {
    let (machines, mut runtime, id) = unasked();
    // Longer than the client waits for its own answer after a sleep.
    runtime.state.ssh.silence = Some(Duration::from_secs(3));
    // A message from before that is still on its way would count as a sign of life.
    until(&mut runtime, "the machine's first messages", |runtime| {
        let shell = runtime.state.main().map(|main| &main.view.shell);
        shell.is_some_and(|shell| shell.loaded && !shell.copied)
    });
    let tries = machines.sign_ins();
    machines.goes_silent("all");
    some_frames(&mut runtime);
    runtime.state.woke(Wake::Slept);
    until(&mut runtime, "the end", |runtime| {
        !runtime.state.ssh.linked(&id)
    });
    assert_eq!(left(&runtime, &id), Some(250));
    passes(250);
    until(&mut runtime, "the connection", |runtime| {
        connected(runtime) && runtime.state.ssh.linked(&id)
    });
    assert_eq!(machines.sign_ins(), tries + 1);
    assert!(machines.log().contains("nothing comes through it"));
}

/// A message that comes more than half a second after the wake counts as a sign of life, so the
/// client still takes itself for connected when the question whether the server is there is answered.
#[test]
fn a_connection_that_died_after_one_more_message_is_made_again_too() {
    let (machines, mut runtime, id) = unasked();
    // Longer than the client waits for its own answer, so the message has come by then or never does.
    runtime.state.ssh.silence = Some(Duration::from_secs(5));
    // On a busy computer the message may come when the client has given up. That tells nothing of
    // what is tried here, and it is tried again.
    for _ in 0..3 {
        until(&mut runtime, "the machine's first messages", |runtime| {
            let shell = runtime.state.main().map(|main| &main.view.shell);
            shell.is_some_and(|shell| shell.loaded && !shell.copied)
        });
        let tries = machines.sign_ins();
        machines.goes_silent("late");
        // Not a sleep: after that the client waits half as long.
        runtime.state.woke(Wake::Network);
        until(&mut runtime, "the look", |runtime| {
            !runtime.state.ssh.is_looking()
        });
        let was_heard = connected(&runtime) && runtime.state.ssh.linked(&id);
        until(&mut runtime, "the end", |runtime| {
            !runtime.state.ssh.linked(&id)
        });
        passes(left(&runtime, &id).expect("it is tried again"));
        until(&mut runtime, "the connection", |runtime| {
            connected(runtime) && runtime.state.ssh.linked(&id)
        });
        assert_eq!(machines.sign_ins(), tries + 1);
        if was_heard {
            return;
        }
    }
    panic!("the message came too late each time");
}

/// The question whether it is there gets no answer in time, and the client still hears its server.
#[test]
fn a_slow_line_keeps_its_connection() {
    let (machines, mut runtime, id) = unasked();
    runtime.state.ssh.silence = Some(Duration::from_millis(50));
    let tries = machines.sign_ins();
    machines.goes_silent("new");
    for wake in [Wake::Network, Wake::Slept] {
        runtime.state.woke(wake);
        assert!(runtime.state.ssh.is_looking());
        until(&mut runtime, "the look", |runtime| {
            !runtime.state.ssh.is_looking()
        });
        assert!(runtime.state.ssh.linked(&id));
    }
    assert!(connected(&runtime));

    // Nor is it ended because the client is away for another reason than silence.
    machines.stop_server();
    until(&mut runtime, "the server's end", |runtime| {
        !connected(runtime)
    });
    some_frames(&mut runtime);
    assert!(runtime.state.ssh.linked(&id));
    assert_eq!(machines.sign_ins(), tries);
}

/// The answer comes, only later than the question waits for it.
#[test]
fn a_machine_that_answers_late_is_left_alone() {
    let (machines, mut runtime, id) = unasked();
    runtime.state.ssh.silence = Some(Duration::from_millis(100));
    let tries = machines.sign_ins();
    machines.goes_silent("all");
    runtime.state.woke(Wake::Network);
    until(&mut runtime, "the doubt", |runtime| {
        runtime.state.ssh.is_doubted(&id)
    });
    assert!(connected(&runtime));
    // What was held up comes through now.
    machines.goes_silent("none");
    until(&mut runtime, "a sign of life", |runtime| {
        !runtime.state.ssh.is_doubted(&id)
    });
    some_frames(&mut runtime);
    assert!(connected(&runtime));
    assert!(runtime.state.ssh.linked(&id));
    assert_eq!(machines.sign_ins(), tries);
}

/// What was found out before the second wake says nothing of the line after it.
#[test]
fn a_second_wake_asks_again_and_forgets_the_first_answer() {
    let (machines, mut runtime, id) = unasked();
    runtime.state.ssh.silence = Some(Duration::from_millis(100));
    let tries = machines.sign_ins();
    machines.goes_silent("all");
    runtime.state.woke(Wake::Network);
    until(&mut runtime, "the doubt", |runtime| {
        runtime.state.ssh.is_doubted(&id)
    });
    // This question is still open when the client gives up.
    runtime.state.ssh.silence = Some(Duration::from_secs(60));
    machines.goes_silent("all");
    runtime.state.woke(Wake::Slept);
    assert!(!runtime.state.ssh.is_doubted(&id));
    until(&mut runtime, "the client to notice", |runtime| {
        !connected(runtime)
    });
    some_frames(&mut runtime);
    assert!(runtime.state.ssh.is_looking());
    assert!(runtime.state.ssh.linked(&id));
    assert_eq!(machines.sign_ins(), tries);
}

/// A new connection would ask for the password, with nobody there.
#[test]
fn a_connection_that_asked_for_a_password_is_left_to_ssh() {
    let machines = Machines::new();
    let mut runtime = open(&machines);
    let id = added(&mut runtime);
    machines.goes_silent("all");
    runtime.state.woke(Wake::Slept);
    assert!(!runtime.state.ssh.is_looking());
    until(&mut runtime, "the client to notice", |runtime| {
        !connected(runtime)
    });
    assert!(runtime.state.ssh.linked(&id));
    assert!(!asked(&runtime));
}

#[test]
fn what_another_try_cannot_mend_waits_for_the_person() {
    let (machines, mut runtime, id) = unasked();
    for (words, expected) in [
        (
            "me@devbox: Permission denied (publickey).\n",
            "refused the SSH sign-in",
        ),
        (
            "Host key verification failed.\n",
            "could not verify the host key",
        ),
        (
            "@ WARNING: REMOTE HOST IDENTIFICATION HAS CHANGED! @\nHost key verification failed.\n",
            "could not verify the host key",
        ),
    ] {
        machines.fails(words);
        drops(&machines, &mut runtime, &id);
        until_given_up(&mut runtime, &id);
        stays_given_up(&machines, &mut runtime);
        let (_, more) = banner(&runtime);
        assert!(more.contains(expected), "{more}");
        assert!(
            more.contains("press Reconnect") || more.contains("Press Reconnect"),
            "{more}"
        );
        assert!(machines.log().contains("not tried again by itself"));

        machines.asks(&[]);
        runtime.state.retry_connection();
        until(&mut runtime, "the connection", connected);
    }
}

/// A password is asked for once, however often the machine was not there before.
#[test]
fn a_question_is_shown_once_and_cancelled_it_is_the_last() {
    let machines = Machines::new();
    let mut runtime = open(&machines);
    let id = added(&mut runtime);
    machines.fails(NO_ROUTE);
    drops(&machines, &mut runtime, &id);
    let wait = until_waits(&mut runtime, &id);
    machines.asks(&[["me@devbox's password: ", "a-password-of-the-test"]]);
    passes(wait);
    until(&mut runtime, "the question", asked);
    runtime.frame(FRAME);
    runtime.click("ssh-cancel");
    until_given_up(&mut runtime, &id);
    stays_given_up(&machines, &mut runtime);
    let (_, more) = banner(&runtime);
    assert!(more.contains("was cancelled"), "{more}");

    runtime.state.retry_connection();
    until(&mut runtime, "the question again", asked);
    answer(&mut runtime);
    until(&mut runtime, "the connection", connected);
}

/// Of a failure that nobody knows, it is not known either whether the next try would ask.
#[test]
fn an_unknown_failure_is_tried_again_only_where_nothing_was_asked() {
    const UNKNOWN: &str = "Unable to negotiate with 192.0.2.7 port 22: no matching cipher found.\n";
    let (machines, mut runtime, id) = unasked();
    machines.fails(UNKNOWN);
    drops(&machines, &mut runtime, &id);
    assert_eq!(until_waits(&mut runtime, &id), 4_000);

    let machines = Machines::new();
    let mut runtime = open(&machines);
    let id = added(&mut runtime);
    machines.fails(UNKNOWN);
    drops(&machines, &mut runtime, &id);
    until_given_up(&mut runtime, &id);
    stays_given_up(&machines, &mut runtime);
}

#[test]
fn each_machine_has_its_own_waits_and_one_that_is_switched_off_none() {
    let (machines, mut runtime, first) = unasked();
    machines.beside(None);
    runtime.update(|app, _| app.add_machine());
    runtime.frame(FRAME);
    runtime.click("ssh-open");
    runtime.frame(FRAME);
    runtime.click("ssh-host");
    crate::enter(&mut runtime, "box2");
    until(&mut runtime, "the second machine", |runtime| {
        let shown = runtime.state.machines.current.clone();
        connected(runtime) && shown.is_some_and(|id| id != first)
    });
    let second = runtime.state.machines.current.clone().expect("shown");

    machines.beside(Some(NO_ROUTE));
    drops(&machines, &mut runtime, &second);
    until_waits(&mut runtime, &second);
    assert!(runtime.state.ssh.linked(&first));
    assert_eq!(runtime.state.ssh.next_try(&first), None);

    let tries = machines.sign_ins();
    runtime.update(|app, tx| app.press_switch(&second, tx));
    until(&mut runtime, "it is off", |runtime| {
        runtime.state.is_switched_off(&second)
    });
    passes(HOUR);
    some_frames(&mut runtime);
    assert_eq!(runtime.state.ssh.next_try(&second), None);
    assert_eq!(machines.sign_ins(), tries);
}

/// Started where nobody gets to the machine, the app goes on until somebody does.
#[test]
fn a_start_without_a_way_there_is_made_up_for() {
    let (machines, runtime, id) = unasked();
    machines.break_off();
    drop(runtime);
    machines
        .fails("ssh: Could not resolve hostname devbox: Temporary failure in name resolution\n");
    let mut runtime = open(&machines);
    let wait = until_waits(&mut runtime, &id);
    machines.asks(&[]);
    passes(wait);
    until(&mut runtime, "the connection", connected);
}
