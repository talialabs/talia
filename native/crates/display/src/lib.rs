//! A Wayland display for one program: talia gives it a socket, gets its window as a picture and
//! tells it of the pointer and the keys. So a program with a toolkit of its own (the web engine of
//! a Linux system) is seen inside the app's window, on X11 as on Wayland, and nothing of it is on
//! the person's desktop.
//!
//! It knows what GTK asks for, no more: windows, their menus, shared memory. See `protocol.rs`. A
//! window is told from another by its number, which the program puts into its title ([`TITLE`]). It is
//! seen once the app has said how large that one is.

#![cfg(target_os = "linux")]

pub mod boxed;
mod drag;
mod keys;
pub mod pixels;
pub mod program;
mod protocol;
mod seat;
mod state;

use std::ffi::OsString;
use std::io;
use std::os::unix::net::UnixStream;
use std::sync::mpsc::{Receiver, Sender, TryRecvError, channel};
use std::sync::{Arc, Mutex, PoisonError};
use std::thread;
use std::time::{Duration, Instant};

use rustix::event::{PollFd, PollFlags, Timespec, poll};
use wayland_server::backend::{ClientData, ClientId, DisconnectReason};
use wayland_server::{Display, ListeningSocket};

pub use keys::Held;
pub use pixels::Picture;
use state::State;

/// The time from one picture to the next.
const PACE: Duration = Duration::from_millis(16);

/// What stands before a window's number in its title. A window without such a title has the number 0.
pub const TITLE: &str = "talia ";

/// How large a window of the program's is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Size {
    /// In the units the app lays out in.
    pub width: i32,
    pub height: i32,
    /// Pixels to one of them, which GTK has only whole.
    pub scale: i32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Button {
    Left,
    Right,
    Middle,
    Back,
    Forward,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Press {
    /// By its name in the web's `KeyboardEvent.key`: `Enter`, `ArrowUp`, `F5`.
    Name(String),
    /// What it types.
    Text(String),
}

/// What the program is told about one of its windows.
#[derive(Clone, Debug, PartialEq)]
pub enum Tell {
    Size(Size),
    /// Where the pointer is, from the window's corner.
    Pointer(f64, f64, Held),
    PointerLeft,
    Button(Button, bool, Held),
    /// How many of the window's units the view is to go to the right and down.
    Wheel(f64, f64, Held),
    Key {
        press: Press,
        down: bool,
        held: Held,
    },
    /// What is dragged in it goes back, though the button is still down.
    DragOff,
    /// Whether the window has the keys. One at a time has them.
    Focus(bool),
    /// What there is to paste from now on, in every window.
    Clipboard(String),
    /// The window is not wanted any more: another one gets its number only after this.
    Closed,
}

/// What comes from the program.
#[derive(Debug)]
pub enum Heard {
    /// The window of this number as it is now.
    Shown(u32, Picture),
    /// The person copied this in it.
    Copied(String),
    /// It is gone, and nothing comes after this.
    Gone,
}

/// The display. When it is dropped the program loses its connection, and with that ends.
#[derive(Debug)]
pub struct Screen {
    tell: Sender<(u32, Tell)>,
    wake: UnixStream,
    /// The display of the helpers is there as long as this is.
    _helpers: Option<UnixStream>,
}

/// The program's way to it, for [`program::start`].
#[derive(Debug)]
pub struct Way {
    stream: UnixStream,
    /// The name of the display of its helpers.
    helpers: Option<OsString>,
}

struct Leaves(Arc<Mutex<bool>>);

impl ClientData for Leaves {
    fn disconnected(&self, _: ClientId, _: DisconnectReason) {
        *self.0.lock().unwrap_or_else(PoisonError::into_inner) = true;
    }
}

impl Screen {
    /// Opens it, on a thread of its own, which calls `heard`. A window is let in once
    /// [`Tell::Size`] was said for its number.
    ///
    /// # Errors
    /// When the system gives no sockets or no thread.
    pub fn open(heard: impl Fn(Heard) + Send + 'static) -> io::Result<(Self, Way)> {
        let (ours, theirs) = UnixStream::pair()?;
        let (wake, woken) = UnixStream::pair()?;
        wake.set_nonblocking(true)?;
        woken.set_nonblocking(true)?;
        let (tell, told) = channel();
        thread::Builder::new()
            .name("web-display".to_owned())
            .spawn(move || {
                let heard: Arc<dyn Fn(Heard) + Send + Sync> = {
                    let heard = Mutex::new(heard);
                    Arc::new(move |one| {
                        heard.lock().unwrap_or_else(PoisonError::into_inner)(one);
                    })
                };
                if let Err(error) = run(ours, &woken, &told, &heard) {
                    eprintln!("talia: the display of the web engine ended: {error}");
                }
                heard(Heard::Gone);
            })?;
        let (screen, helpers) = helpers().unzip();
        let screen = Self {
            tell,
            wake,
            _helpers: screen,
        };
        let way = Way {
            stream: theirs,
            helpers,
        };
        Ok((screen, way))
    }

    /// Says something about the window of this number. Nothing happens where the program is gone.
    pub fn tell(&self, window: u32, tell: Tell) {
        if self.tell.send((window, tell)).is_ok() {
            // Full means that it is awake.
            let _ = io::Write::write(&mut &self.wake, &[0]);
        }
    }
}

/// WebKitGTK up to 2.50 draws a page in a process that ends when it finds no display, though it
/// shows nothing on one. That one gets a display apart, with a name: what a page has taken over
/// there reaches nothing of the window. Newer ones never ask for it, and where it cannot be, they
/// run all the same. It ends with the stream.
fn helpers() -> Option<(UnixStream, OsString)> {
    let listens = ListeningSocket::bind_auto("talia-web", 0..64).ok()?;
    let name = listens.socket_name()?.to_owned();
    let (stays, ends) = UnixStream::pair().ok()?;
    thread::Builder::new()
        .name("web-helpers".to_owned())
        .spawn(move || {
            if let Err(error) = help(&listens, &ends) {
                eprintln!("talia: the display of the web engine's helpers ended: {error}");
            }
        })
        .ok()?;
    Some((stays, name))
}

fn help(listens: &ListeningSocket, ends: &UnixStream) -> io::Result<()> {
    let mut display = Display::<State>::new().map_err(io::Error::other)?;
    let mut handle = display.handle();
    protocol::offer(&handle);
    let mut state = State::new(handle.clone(), Arc::new(|_| {}));
    state.shows = false;
    loop {
        while let Some(stream) = listens.accept()? {
            handle.insert_client(stream, Arc::new(()))?;
        }
        display.dispatch_clients(&mut state)?;
        display.flush_clients()?;
        let backend = display.backend();
        let mut looked = [
            PollFd::from_borrowed_fd(backend.poll_fd(), PollFlags::IN),
            PollFd::new(listens, PollFlags::IN),
            PollFd::new(ends, PollFlags::IN),
        ];
        match poll(&mut looked, None) {
            Ok(_) if !looked[2].revents().is_empty() => return Ok(()),
            Ok(_) | Err(rustix::io::Errno::INTR) => {}
            Err(error) => return Err(error.into()),
        }
    }
}

fn run(
    ours: UnixStream,
    woken: &UnixStream,
    told: &Receiver<(u32, Tell)>,
    heard: &Arc<dyn Fn(Heard) + Send + Sync>,
) -> io::Result<()> {
    let mut display = Display::<State>::new().map_err(io::Error::other)?;
    let mut handle = display.handle();
    protocol::offer(&handle);
    // A program that is stuck for some seconds is not thrown out for what waits for it.
    handle.set_default_max_buffer_size(1 << 20);
    let is_gone = Arc::new(Mutex::new(false));
    handle.insert_client(ours, Arc::new(Leaves(Arc::clone(&is_gone))))?;
    let mut state = State::new(handle, Arc::clone(heard));
    let mut next = Instant::now();
    loop {
        display.dispatch_clients(&mut state)?;
        if *is_gone.lock().unwrap_or_else(PoisonError::into_inner) {
            return Ok(());
        }
        loop {
            match told.try_recv() {
                Ok((window, tell)) => state.told(window, tell),
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => return Ok(()),
            }
        }
        let now = Instant::now();
        if state.waits_for_picture() && now >= next {
            next = now + PACE;
            for (window, picture) in state.pictures() {
                heard(Heard::Shown(window, picture));
            }
        }
        display.flush_clients()?;
        let rest = state.waits_for_picture().then(|| {
            let rest = next.saturating_duration_since(Instant::now());
            Timespec {
                tv_sec: 0,
                tv_nsec: rest.min(PACE).subsec_nanos().into(),
            }
        });
        let backend = display.backend();
        let mut looked = [
            PollFd::from_borrowed_fd(backend.poll_fd(), PollFlags::IN),
            PollFd::new(woken, PollFlags::IN),
        ];
        match poll(&mut looked, rest.as_ref()) {
            Ok(_) | Err(rustix::io::Errno::INTR) => {}
            Err(error) => return Err(error.into()),
        }
        let mut bytes = [0; 64];
        while matches!(io::Read::read(&mut &*woken, &mut bytes), Ok(1..)) {}
    }
}
