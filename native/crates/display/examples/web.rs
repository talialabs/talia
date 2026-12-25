//! Runs the web engine's program on this display and does with a page what a person does. Each line
//! of the input is one thing to do; what comes from the page is printed.
//!
//!     web <program> <script file> <address> < steps
//!
//! `wait <ms>`, `at <x> <y>`, `press`, `right`, `wheel <down>`, `type <text>`, `key <name>`,
//! `ctrl <sign>`, `clipboard <text>`, `size <w> <h> <scale>`, `keep <file>` (a PPM picture).

#[cfg(target_os = "linux")]
fn main() {
    linux::run();
}

#[cfg(not(target_os = "linux"))]
fn main() {}

#[cfg(target_os = "linux")]
mod linux {
    use std::io::{BufRead as _, BufReader, Write as _};
    use std::os::fd::OwnedFd;
    use std::os::unix::net::UnixStream;
    use std::process::{Command, Stdio};
    use std::sync::{Arc, Mutex};
    use std::time::Duration;

    use talia_native_display::{Button, Heard, Held, Picture, Press, Screen, Size, Tell};

    fn keep(picture: &Picture, file: &str) {
        let mut bytes = format!("P6 {} {} 255\n", picture.width, picture.height).into_bytes();
        for pixel in picture.bgra.as_chunks::<4>().0 {
            bytes.extend([pixel[2], pixel[1], pixel[0]]);
        }
        std::fs::write(file, bytes).expect("the picture is kept");
        println!("kept {file} {}x{}", picture.width, picture.height);
    }

    pub fn run() {
        let mut words = std::env::args().skip(1);
        let mut word = || words.next().expect("program, script and address");
        let (program, script, address) = (word(), word(), word());
        let script = std::fs::read_to_string(script).expect("the script");
        let shown = Arc::new(Mutex::new((0_u32, Picture::default())));
        let size = Size {
            width: 800,
            height: 600,
            scale: 1,
        };
        let last = Arc::clone(&shown);
        let (screen, theirs) = Screen::open(size, move |heard| match heard {
            Heard::Shown(picture) => {
                let mut last = last.lock().expect("last");
                *last = (last.0 + 1, picture);
            }
            Heard::Copied(text) => println!("copied {text}"),
            Heard::Gone => println!("gone"),
        })
        .expect("a display");
        let (ours, line) = UnixStream::pair().expect("a pair");
        let mut child = Command::new(program)
            .arg(script)
            .env("WAYLAND_SOCKET", "0")
            .env("GDK_BACKEND", "wayland")
            .env_remove("DISPLAY")
            .env_remove("WAYLAND_DISPLAY")
            .stdin(Stdio::from(OwnedFd::from(theirs)))
            .stdout(Stdio::from(OwnedFd::from(line)))
            .spawn()
            .expect("the program");
        let hears = BufReader::new(ours.try_clone().expect("the same"));
        std::thread::spawn(move || {
            for line in hears.lines().map_while(Result::ok) {
                println!("{line}");
            }
        });
        writeln!(&ours, "show {address}").expect("told");
        screen.tell(Tell::Focus(true));
        let key = |press: Press, held: Held| {
            for down in [true, false] {
                let press = press.clone();
                screen.tell(Tell::Key { press, down, held });
            }
        };
        for step in std::io::stdin().lines().map_while(Result::ok) {
            let (does, with) = step.split_once(' ').unwrap_or((&step, ""));
            let numbers: Vec<f64> = with.split(' ').filter_map(|one| one.parse().ok()).collect();
            let click = |button| {
                screen.tell(Tell::Button(button, true));
                screen.tell(Tell::Button(button, false));
            };
            match does {
                "wait" => std::thread::sleep(Duration::from_millis(with.parse().expect("ms"))),
                "at" => screen.tell(Tell::Pointer(numbers[0], numbers[1])),
                "press" => click(Button::Left),
                "right" => click(Button::Right),
                "wheel" => screen.tell(Tell::Wheel(0.0, numbers[0])),
                "type" => { with.chars() }
                    .for_each(|sign| key(Press::Text(sign.to_string()), Held::default())),
                "key" => key(Press::Name(with.to_owned()), Held::default()),
                "ctrl" => {
                    let ctrl = Held {
                        ctrl: true,
                        ..Held::default()
                    };
                    key(Press::Text(with.to_owned()), ctrl);
                }
                "clipboard" => screen.tell(Tell::Clipboard(with.to_owned())),
                "size" => screen.tell(Tell::Size(Size {
                    width: numbers[0] as i32,
                    height: numbers[1] as i32,
                    scale: numbers[2] as i32,
                })),
                "keep" => keep(&shown.lock().expect("last").1, with),
                "pictures" => println!("pictures {}", shown.lock().expect("last").0),
                "reload" => writeln!(&ours, "reload").expect("told"),
                _ => println!("no such step: {step}"),
            }
        }
        drop((screen, ours));
        println!("ended {:?}", child.wait().map(|status| status.code()));
    }
}
