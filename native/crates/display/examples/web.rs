//! Runs the web engine's program on this display and does with a page what a person does. Each line
//! of the input is one thing to do; what comes from the page is printed.
//!
//!     TALIA_WEB_ENGINE=<program> cargo run --example web -- <script file> <address> [app [bare]] < steps
//!
//! `wait <ms>`, `at <x> <y>`, `press`, `right`, `wheel <down>`, `type <text>`, `key <name>`,
//! `run <script>` (an app's), `ctrl <sign>`, `clipboard <text>`, `size <w> <h> <scale>`, `keep <file>` (a PPM picture).

#[cfg(target_os = "linux")]
fn main() {
    linux::run();
}

#[cfg(not(target_os = "linux"))]
fn main() {}

#[cfg(target_os = "linux")]
mod linux {
    use std::io::{BufRead as _, BufReader, Write as _};
    use std::sync::{Arc, Mutex};
    use std::time::Duration;

    use talia_native_display::program::{Does, start};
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
        let mut word = || words.next().expect("script and address");
        let (script, address) = (word(), word());
        let script = std::fs::read_to_string(script).expect("the script");
        let shown = Arc::new(Mutex::new((0_u32, Picture::default())));
        let size = Size {
            width: 800,
            height: 600,
            scale: 1,
        };
        let last = Arc::clone(&shown);
        let (screen, theirs) = Screen::open(move |heard| match heard {
            Heard::Shown(_, picture) => {
                let mut last = last.lock().expect("last");
                *last = (last.0 + 1, picture);
            }
            Heard::Copied(text) => println!("copied {text}"),
            Heard::Gone => println!("gone"),
        })
        .expect("a display");
        let does = match std::env::args().nth(3) {
            Some(_) => Does::App(&script, std::env::args().nth(4).is_none()),
            None => Does::Page(&script),
        };
        let (mut child, ours) = start(theirs, does).expect("the program");
        let hears = BufReader::new(ours.try_clone().expect("the same"));
        std::thread::spawn(move || {
            for line in hears.lines().map_while(Result::ok) {
                println!("{line}");
            }
        });
        screen.tell(0, Tell::Size(size));
        writeln!(&ours, "show {address}").expect("told");
        screen.tell(0, Tell::Focus(true));
        let key = |press: Press, held: Held| {
            for down in [true, false] {
                let press = press.clone();
                screen.tell(0, Tell::Key { press, down, held });
            }
        };
        for step in std::io::stdin().lines().map_while(Result::ok) {
            let (does, with) = step.split_once(' ').unwrap_or((&step, ""));
            let numbers: Vec<f64> = with.split(' ').filter_map(|one| one.parse().ok()).collect();
            let click = |button| {
                screen.tell(0, Tell::Button(button, true, Held::default()));
                screen.tell(0, Tell::Button(button, false, Held::default()));
            };
            match does {
                "wait" => std::thread::sleep(Duration::from_millis(with.parse().expect("ms"))),
                "at" => screen.tell(0, Tell::Pointer(numbers[0], numbers[1], Held::default())),
                "press" => click(Button::Left),
                "right" => click(Button::Right),
                "wheel" => screen.tell(0, Tell::Wheel(0.0, numbers[0], Held::default())),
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
                "clipboard" => screen.tell(0, Tell::Clipboard(with.to_owned())),
                "size" => screen.tell(
                    0,
                    Tell::Size(Size {
                        width: numbers[0] as i32,
                        height: numbers[1] as i32,
                        scale: numbers[2] as i32,
                    }),
                ),
                "keep" => keep(&shown.lock().expect("last").1, with),
                "pictures" => println!("pictures {}", shown.lock().expect("last").0),
                "run" => writeln!(&ours, "run {with}").expect("told"),
                "reload" => writeln!(&ours, "reload {address} {address}").expect("told"),
                _ => println!("no such step: {step}"),
            }
        }
        drop((screen, ours));
        println!("ended {:?}", child.wait().map(|status| status.code()));
    }
}
