//! A machine of the account that this device is also paired with. The address it was paired at is a
//! door to the stand-in that a test opens and shuts.

use std::io::copy;
use std::net::{Shutdown, TcpListener, TcpStream};
use std::sync::Mutex;
use std::sync::atomic::AtomicBool;

use talia_native_client::first_run::Marker;

use super::*;

#[cfg(unix)]
mod add;
mod list;
#[cfg(unix)]
mod needed;
#[cfg(unix)]
mod shut;

const TOKEN: &str = "made-up token of the pairing";

/// Passes on what comes to it while it is open. Shut, it hangs up, also on who is inside.
struct Door {
    origin: String,
    open: Arc<AtomicBool>,
    inside: Arc<Mutex<Vec<TcpStream>>>,
}

impl Door {
    fn to(behind: &str) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").expect("a port");
        let port = listener.local_addr().expect("an address").port();
        let behind = behind.strip_prefix("http://").expect("plain").to_owned();
        let open = Arc::new(AtomicBool::new(false));
        let inside: Arc<Mutex<Vec<TcpStream>>> = Arc::default();
        let (is_open, streams) = (Arc::clone(&open), Arc::clone(&inside));
        std::thread::spawn(move || {
            for outer in listener.incoming().map_while(Result::ok) {
                if !is_open.load(Ordering::SeqCst) {
                    continue;
                }
                let inner = TcpStream::connect(&behind).expect("the machine");
                let mut streams = streams.lock().expect("the streams");
                for (from, to) in [(&outer, &inner), (&inner, &outer)] {
                    let mut from = from.try_clone().expect("a stream");
                    let mut to = to.try_clone().expect("a stream");
                    std::thread::spawn(move || {
                        // It ends when either side hangs up.
                        let _ = copy(&mut from, &mut to);
                        let _ = to.shutdown(Shutdown::Both);
                    });
                }
                streams.extend([outer, inner]);
            }
        });
        Self {
            origin: format!("http://127.0.0.1:{port}"),
            open,
            inside,
        }
    }

    fn opens(&self) {
        self.open.store(true, Ordering::SeqCst);
    }

    fn shuts(&self) {
        self.open.store(false, Ordering::SeqCst);
        for stream in self.inside.lock().expect("the streams").drain(..) {
            let _ = stream.shutdown(Shutdown::Both);
        }
    }
}

/// The machine is saved, paired at a door that is shut.
fn stage() -> (Stage, Door) {
    let stage = Stage::new();
    *stage.there.paired.lock().expect("the token") = Some(TOKEN.to_owned());
    let door = Door::to(&stage.there.machine);
    let session = Session {
        origin: door.origin.clone(),
        environment_id: MACHINE.to_owned(),
        label: "Workshop".to_owned(),
        token: TOKEN.into(),
    };
    stage.store().save(&session).expect("saved");
    (stage, door)
}

/// The addresses of the ways that are saved.
fn ways(stage: &Stage) -> Vec<String> {
    let (_, mut ways) = stage.store().machines_by_way();
    ways.remove(MACHINE).unwrap_or_default()
}

/// The address of the way that the shown machine is connected over.
fn over(runtime: &Runtime<App>) -> Option<String> {
    let view = &runtime.state.main()?.view;
    let connected = matches!(view.connection, Connection::Connected { .. });
    let way = view.way.as_ref().filter(|_| connected)?;
    Some(way.saved.clone())
}

fn is_over_account(runtime: &Runtime<App>) -> bool {
    over(runtime).is_some_and(|way| talia_native_client::connect::over_connect(&way))
}

fn page(runtime: &mut Runtime<App>, page: Page) {
    let main = runtime.state.main_mut().expect("its screen");
    main.open_settings(page);
    runtime.state.machines.map.as_list = true;
}

/// Signed in, "Add route" pressed, and connected over the account.
fn with_both(stage: &Stage) -> Runtime<App> {
    let mut runtime = signed_in(stage);
    add_route(stage, &mut runtime);
    runtime
}

fn add_route(stage: &Stage, runtime: &mut Runtime<App>) {
    until(runtime, "its screen", |runtime| {
        runtime.state.main().is_some()
    });
    page(runtime, Page::Environments);
    let add = format!("connect-add:{MACHINE}");
    until(runtime, "the button", |runtime| {
        runtime.find(&add).is_some()
    });
    assert_eq!(ways(stage).len(), 1, "nothing is added by itself");
    runtime.click(&add);
    until(runtime, "the way over the account", is_over_account);
    assert_eq!(ways(stage).len(), 2);
    assert!(runtime.find(&add).is_none());
}

fn signs_out(runtime: &mut Runtime<App>) {
    runtime.state.sign_out_of_connect();
    until(runtime, "the end", |runtime| {
        runtime.state.connect_who().is_none()
    });
}

fn token(stage: &Stage) -> bool {
    let opened = stage.store().open(MACHINE).expect("it is saved");
    opened.expect("its token")
        == Session {
            origin: stage.store().machines()[0].origin.clone(),
            environment_id: MACHINE.to_owned(),
            label: "Workshop".to_owned(),
            token: TOKEN.into(),
        }
}

#[test]
fn what_is_typed_stays_while_the_way_changes_and_the_sign_out_takes_that_one_way() {
    let (stage, door) = stage();
    let mut runtime = signed_in(&stage);
    heard_again(&stage, &mut runtime);
    assert_eq!(ways(&stage), [&*door.origin]);
    let main = runtime.state.main_mut().expect("its screen");
    main.draft.insert("half a message");
    write_on_an_issue(&mut runtime, "Half a comment");
    let typed = |runtime: &Runtime<App>| {
        let main = runtime.state.main().expect("its screen");
        (
            main.draft.text.to_string(),
            written_on_an_issue(runtime).expect("its screen"),
        )
    };
    let words = ("half a message".to_owned(), "Half a comment".to_owned());

    add_route(&stage, &mut runtime);
    let main = runtime.state.main().expect("its screen");
    assert_eq!(main.origin, stage.there.machine);
    assert_eq!(typed(&runtime), words);
    let state = format!("machine-state:{MACHINE}");
    let said = |runtime: &Runtime<App>| {
        let elements = runtime.elements();
        let found = elements
            .iter()
            .find(|one| one.key.as_deref() == Some(&state));
        found.and_then(|one| one.text.clone()).unwrap_or_default()
    };
    assert_eq!(said(&runtime), "Connected · via Talia Connect");

    // Its own address answers again.
    door.opens();
    runtime.state.retry_connection();
    let broke = Cell::new(false);
    until(&mut runtime, "its own way", |runtime| {
        let way = over(runtime);
        broke.set(broke.get() || way.is_none());
        way.as_ref() == Some(&door.origin)
    });
    assert!(!broke.get(), "it was connected all the while");
    let main = runtime.state.main().expect("its screen");
    assert_eq!(main.origin, door.origin);
    assert_eq!(said(&runtime), "Connected · via This device");
    assert_eq!(typed(&runtime), words);
    // And away.
    door.shuts();
    until(&mut runtime, "the way over the account", is_over_account);
    assert_eq!(typed(&runtime), words);

    // Nothing would be lost by it, so nothing is asked.
    runtime.state.ask_to_sign_out();
    until(&mut runtime, "the end", |runtime| {
        runtime.state.connect_who().is_none()
    });
    until(&mut runtime, "its own way alone", |_| {
        ways(&stage) == [&*door.origin]
    });
    assert!(token(&stage));
    door.opens();
    runtime.state.retry_connection();
    until(&mut runtime, "its own way", |runtime| {
        over(runtime).as_ref() == Some(&door.origin)
    });
    assert_eq!(typed(&runtime), words);

    // The next sign-in does not bring it back.
    let ended = ask(&mut runtime);
    stage.say_yes(&mut runtime);
    until(&mut runtime, "the end", |_| ended.get() == Some(true));
    heard_again(&stage, &mut runtime);
    assert_eq!(ways(&stage), [&*door.origin]);
}

#[test]
fn a_machine_that_is_taken_out_of_the_account_loses_that_way_alone() {
    let (stage, door) = stage();
    let mut runtime = with_both(&stage);
    page(&mut runtime, Page::Connect);
    let ask = format!("connect-deregister:{MACHINE}");
    until(&mut runtime, "the page", |runtime| {
        runtime.find(&ask).is_some()
    });
    runtime.click(&ask);
    crate::double_press::wait(&mut runtime, 0.6);
    runtime.click("connect-deregister-confirm");
    until(&mut runtime, "its own way alone", |_| {
        ways(&stage) == [&*door.origin]
    });
    assert!(token(&stage));
    assert!(runtime.state.connect_who().is_some());
    door.opens();
    runtime.state.retry_connection();
    until(&mut runtime, "its own way", |runtime| {
        over(runtime).as_ref() == Some(&door.origin)
    });
}

#[test]
fn a_machine_that_is_removed_goes_with_both_ways() {
    let (stage, _door) = stage();
    let mut runtime = with_both(&stage);
    runtime.update(|app, tx| app.remove_machine(MACHINE, tx));
    until(&mut runtime, "the end of it", |_| saved(&stage).is_empty());
    assert_eq!(ways(&stage), Vec::<String>::new());
    heard_again(&stage, &mut runtime);
    assert_eq!(saved(&stage), [], "it does not come by itself");
}

/// Two copies of the app run on the same files.
#[test]
fn another_copy_of_the_app_takes_the_way_only_from_its_own_sign_in() {
    let (stage, door) = stage();
    let mut out = stage.app();
    let mut runtime = with_both(&stage);
    // One that has not heard of the sign-in reads what is saved, and leaves it alone.
    out.state.add_machine();
    some_frames(&mut out);
    assert_eq!(ways(&stage).len(), 2);
    assert!(!is_over_account(&out));

    // Another one, that has.
    let mut other = stage.app();
    until(&mut other, "the way over the account", is_over_account);
    signs_out(&mut runtime);
    until(&mut runtime, "its own way alone", |_| {
        ways(&stage) == [&*door.origin]
    });
    // The other looks for the sign-in once each time that it asks.
    until_forgotten(&stage, &mut runtime);
    asks_again(&mut other);
    until(&mut other, "the end there", |runtime| {
        runtime.state.connect_who().is_none()
    });
    some_frames(&mut other);
    assert_eq!(ways(&stage), [&*door.origin]);
    assert!(token(&stage));
    door.opens();
    for runtime in [&mut runtime, &mut other] {
        runtime.state.retry_connection();
        until(runtime, "its own way", |runtime| {
            over(runtime).as_ref() == Some(&door.origin)
        });
    }
}

#[test]
fn a_sign_in_that_cannot_be_read_takes_no_way() {
    let (stage, door) = stage();
    drop(with_both(&stage));
    let file = stage.folder.path().join("app/connect.json");
    let good = std::fs::read(&file).expect("the sign-in");
    std::fs::write(&file, "{ no").expect("damaged");
    door.opens();
    let mut runtime = stage.app();
    until(&mut runtime, "its own way", |runtime| {
        over(runtime).as_ref() == Some(&door.origin)
    });
    some_frames(&mut runtime);
    assert_eq!(ways(&stage).len(), 2);
    // Also while its own way is away.
    door.shuts();
    until(&mut runtime, "the wait", |runtime| over(runtime).is_none());
    some_frames(&mut runtime);
    assert_eq!(ways(&stage).len(), 2);

    std::fs::write(&file, good).expect("whole again");
    until(&mut runtime, "the way over the account", is_over_account);
    assert!(token(&stage));
}

#[test]
fn the_server_of_this_computer_gets_no_way_over_the_account() {
    let (stage, door) = stage();
    let here = Marker {
        environment_id: Some(MACHINE.to_owned()),
        ..Marker::default()
    };
    here.write(&stage.store()).expect("written");
    let mut runtime = signed_in(&stage);
    until(&mut runtime, "its screen", |runtime| {
        runtime.state.main().is_some()
    });
    page(&mut runtime, Page::Environments);
    heard_again(&stage, &mut runtime);
    let add = format!("connect-add:{MACHINE}");
    assert!(runtime.find(&add).is_none());
    assert_eq!(ways(&stage), [&*door.origin]);
    drop(runtime);

    // One that got it before it was known to be this computer's does not use it.
    Marker::default().write(&stage.store()).expect("written");
    let mut runtime = stage.app();
    add_route(&stage, &mut runtime);
    drop(runtime);
    here.write(&stage.store()).expect("written");
    let mut runtime = stage.app();
    until(&mut runtime, "who it is", |runtime| {
        runtime.state.connect_who().is_some()
    });
    heard_again(&stage, &mut runtime);
    assert!(over(&runtime).is_none());
}
