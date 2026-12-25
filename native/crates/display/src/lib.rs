//! A Wayland display for one program: talia gives it a socket, gets its window as a picture and
//! tells it of the pointer and the keys. So a program with a toolkit of its own (the web engine of
//! a Linux system) is seen inside the app's window, on X11 as on Wayland, and nothing of it is on
//! the person's desktop.
//!
//! It knows what GTK asks for, no more: one window, its menus, shared memory. See `protocol.rs`.

#![cfg(target_os = "linux")]

mod keys;
pub mod pixels;
pub mod program;
mod protocol;
mod seat;
mod state;

use std::io;
use std::os::unix::net::UnixStream;
use std::sync::mpsc::{Receiver, Sender, TryRecvError, channel};
use std::sync::{Arc, Mutex, PoisonError};
use std::thread;
use std::time::{Duration, Instant};

use rustix::event::{PollFd, PollFlags, Timespec, poll};
use wayland_server::Display;
use wayland_server::backend::{ClientData, ClientId, DisconnectReason};

pub use keys::Held;
pub use pixels::Picture;
use state::State;

/// The time from one picture to the next.
const PACE: Duration = Duration::from_millis(16);

/// How large the program's window is.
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

/// What the program is told.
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
    /// Whether the window has the keys.
    Focus(bool),
    /// What there is to paste from now on.
    Clipboard(String),
}

/// What comes from the program.
#[derive(Debug)]
pub enum Heard {
    /// Its window as it is now.
    Shown(Picture),
    /// The person copied this in it.
    Copied(String),
    /// It is gone, and nothing comes after this.
    Gone,
}

/// The display. When it is dropped the program loses its connection, and with that ends.
#[derive(Debug)]
pub struct Screen {
    tell: Sender<Tell>,
    wake: UnixStream,
}

struct Leaves(Arc<Mutex<bool>>);

impl ClientData for Leaves {
    fn disconnected(&self, _: ClientId, _: DisconnectReason) {
        *self.0.lock().unwrap_or_else(PoisonError::into_inner) = true;
    }
}

impl Screen {
    /// Opens it, on a thread of its own, which calls `heard`. The stream is the program's: its
    /// number belongs into `WAYLAND_SOCKET`.
    ///
    /// # Errors
    /// When the system gives no sockets or no thread.
    pub fn open(
        size: Size,
        heard: impl Fn(Heard) + Send + 'static,
    ) -> io::Result<(Self, UnixStream)> {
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
                if let Err(error) = run(ours, &woken, &told, size, &heard) {
                    eprintln!("talia: the display of the web engine ended: {error}");
                }
                heard(Heard::Gone);
            })?;
        Ok((Self { tell, wake }, theirs))
    }

    /// Nothing happens where the program is gone.
    pub fn tell(&self, tell: Tell) {
        if self.tell.send(tell).is_ok() {
            // Full means that it is awake.
            let _ = io::Write::write(&mut &self.wake, &[0]);
        }
    }
}

fn run(
    ours: UnixStream,
    woken: &UnixStream,
    told: &Receiver<Tell>,
    size: Size,
    heard: &Arc<dyn Fn(Heard) + Send + Sync>,
) -> io::Result<()> {
    let mut display = Display::<State>::new().map_err(io::Error::other)?;
    let mut handle = display.handle();
    protocol::offer(&handle);
    // A program that is stuck for some seconds is not thrown out for what waits for it.
    handle.set_default_max_buffer_size(1 << 20);
    let is_gone = Arc::new(Mutex::new(false));
    handle.insert_client(ours, Arc::new(Leaves(Arc::clone(&is_gone))))?;
    let mut state = State::new(handle, size, Arc::clone(heard));
    let mut next = Instant::now();
    loop {
        display.dispatch_clients(&mut state)?;
        if *is_gone.lock().unwrap_or_else(PoisonError::into_inner) {
            return Ok(());
        }
        loop {
            match told.try_recv() {
                Ok(tell) => state.told(tell),
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => return Ok(()),
            }
        }
        let now = Instant::now();
        if state.waits_for_picture() && now >= next {
            next = now + PACE;
            if let Some(picture) = state.picture() {
                heard(Heard::Shown(picture));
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
