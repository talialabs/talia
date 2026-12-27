//! Runs the web engine's program as a browser and does with its tabs what a person does. Each line
//! of the input is one thing to do; what comes from the program is printed, its fields plain.
//!
//!     TALIA_WEB_ENGINE=<program> cargo run --example tabs -- <profile or ""> <downloads> <base> < steps
//!
//! `> <word> <n> <field>...` goes to the program (`tabs.c`), with `BASE` for the base. `wait <ms>`,
//! `until <words>` (come from the program in a line, or 20 seconds),
//! `size <n> <w> <h> <scale>`, `at <n> <x> <y>`, `press`, `hold`, `let`, `off`, `middle`, `right`, `focus <n>`,
//! `type <text>`, `key <name>`, `keep <n> <file>` (a PPM picture), `pictures <n>`, `closed <n>`,
//! `door [<proxy>]` (the answer to the last wish for one), `save <download>`, `files` (what lies in the downloads), `crash` (ends what runs the pages).

#[cfg(target_os = "linux")]
fn main() {
    linux::run();
}

#[cfg(not(target_os = "linux"))]
fn main() {}

#[cfg(target_os = "linux")]
mod linux {
    use std::collections::HashMap;
    use std::fmt::Write as _;
    use std::io::{BufRead as _, BufReader, Write as _};
    use std::path::Path;
    use std::sync::{Arc, Mutex};
    use std::time::Duration;

    use talia_native_display::program::{Does, start};
    use talia_native_display::{Button, Heard, Held, Picture, Press, Screen, Size, Tell};

    fn safe(field: &str) -> String {
        field.bytes().fold(String::new(), |mut safe, byte| {
            if byte.is_ascii_alphanumeric() {
                safe.push(byte.into());
            } else {
                let _ = write!(safe, "%{byte:02X}");
            }
            safe
        })
    }

    fn plain(field: &str) -> String {
        let mut bytes = Vec::new();
        let mut rest = field.as_bytes();
        while let [first, more @ ..] = rest {
            let coded = more.get(..2).filter(|_| *first == b'%');
            let coded = coded.and_then(|two| std::str::from_utf8(two).ok());
            match coded.and_then(|two| u8::from_str_radix(two, 16).ok()) {
                Some(byte) => (bytes.push(byte), rest = &more[2..]),
                None => (bytes.push(*first), rest = more),
            };
        }
        String::from_utf8_lossy(&bytes).into_owned()
    }

    fn keep(picture: &Picture, file: &str) {
        let mut bytes = format!("P6 {} {} 255\n", picture.width, picture.height).into_bytes();
        for pixel in picture.bgra.as_chunks::<4>().0 {
            bytes.extend([pixel[2], pixel[1], pixel[0]]);
        }
        std::fs::write(file, bytes).expect("the picture is kept");
        println!("kept {file} {}x{}", picture.width, picture.height);
    }

    /// The program's own processes that run pages.
    fn crash() {
        let status = |id: u32| std::fs::read_to_string(format!("/proc/{id}/status"));
        let field = |status: &str, name: &str| {
            let line = status.lines().find_map(|line| line.strip_prefix(name));
            line.map(|line| line.trim().to_owned()).unwrap_or_default()
        };
        let is_ours = |mut id: u32| {
            while id > 1 && id != std::process::id() {
                id = status(id).map_or(0, |of| field(&of, "PPid:").parse().unwrap_or(0));
            }
            id == std::process::id()
        };
        let all = std::fs::read_dir("/proc").expect("processes").flatten();
        for id in all.filter_map(|one| one.file_name().to_str()?.parse::<u32>().ok()) {
            let name = status(id).map(|of| field(&of, "Name:")).unwrap_or_default();
            if name.starts_with("WebKitWebProc") && is_ours(id) {
                let _ = std::process::Command::new("kill")
                    .args(["-9", &id.to_string()])
                    .status();
            }
        }
    }

    pub fn run() {
        let words: Vec<String> = std::env::args().skip(1).collect();
        let [profile, downloads, base] = &words[..] else {
            panic!("profile, downloads and base");
        };
        let shown = Arc::new(Mutex::new(HashMap::<u32, (u32, Picture)>::new()));
        let last = Arc::clone(&shown);
        let (screen, theirs) = Screen::open(move |heard| match heard {
            Heard::Shown(window, picture) => {
                let mut last = last.lock().expect("last");
                let one = last.entry(window).or_default();
                *one = (one.0 + 1, picture);
            }
            Heard::Copied(text) => println!("copied {text}"),
            Heard::Gone => println!("gone"),
        })
        .expect("a display");
        let profile = Some(Path::new(profile)).filter(|one| !one.as_os_str().is_empty());
        let does = Does::Tabs(profile, Path::new(downloads));
        let (mut child, ours) = start(theirs, does).expect("the program");
        let hears = BufReader::new(ours.try_clone().expect("the same"));
        let base_of = base.clone();
        let wish = Arc::new(Mutex::new(String::new()));
        let wished = Arc::clone(&wish);
        let said = Arc::new(Mutex::new(String::new()));
        let all_said = Arc::clone(&said);
        let printer = std::thread::spawn(move || {
            for line in hears.lines().map_while(Result::ok) {
                let fields: Vec<_> = line.split(' ').map(plain).collect();
                if fields[0] == "local" {
                    wished.lock().expect("wished").clone_from(&fields[2]);
                }
                let line = fields.join("|").replace(&base_of, "BASE");
                println!("{line}");
                let mut said = all_said.lock().expect("said");
                said.push_str(&line);
                said.push('\n');
            }
        });
        let mut focused = 0;
        let mut over = 0;
        for step in std::io::stdin().lines().map_while(Result::ok) {
            let mut words = step.split(' ');
            let does = words.next().unwrap_or_default();
            let with: Vec<&str> = words.collect();
            let number = |at: usize| with[at].parse::<i32>().expect("a number");
            let window = || with[0].parse::<u32>().expect("a window");
            let click = |button| {
                screen.tell(over, Tell::Button(button, true, Held::default()));
                screen.tell(over, Tell::Button(button, false, Held::default()));
            };
            let key = |press: Press| {
                for down in [true, false] {
                    let (press, held) = (press.clone(), Held::default());
                    screen.tell(focused, Tell::Key { press, down, held });
                }
            };
            match does {
                ">" => {
                    let fields = with
                        .iter()
                        .map(|one| safe(&plain(one).replace("BASE", base)));
                    let line = fields.collect::<Vec<_>>().join(" ");
                    writeln!(&ours, "{line}").expect("told");
                }
                "door" => {
                    let wish = wish.lock().expect("the wish");
                    let proxy = with.iter().map(|one| format!(" {}", safe(one)));
                    let proxy: String = proxy.collect();
                    writeln!(&ours, "door 0 {wish}{proxy}").expect("told");
                }
                "wait" => std::thread::sleep(Duration::from_millis(with[0].parse().expect("ms"))),
                "until" => {
                    for _ in 0..400 {
                        if said.lock().expect("said").contains(&with.join(" ")) {
                            break;
                        }
                        std::thread::sleep(Duration::from_millis(50));
                    }
                }
                "size" => {
                    let (width, height, scale) = (number(1), number(2), number(3));
                    let size = Size {
                        width,
                        height,
                        scale,
                    };
                    screen.tell(window(), Tell::Size(size));
                }
                "closed" => screen.tell(window(), Tell::Closed),
                "focus" => {
                    focused = window();
                    screen.tell(focused, Tell::Focus(true));
                }
                "at" => {
                    over = window();
                    let (x, y) = (number(1).into(), number(2).into());
                    screen.tell(over, Tell::Pointer(x, y, Held::default()));
                }
                "press" => click(Button::Left),
                "hold" | "let" => {
                    let down = does == "hold";
                    screen.tell(over, Tell::Button(Button::Left, down, Held::default()));
                }
                "off" => screen.tell(over, Tell::DragOff),
                "middle" => click(Button::Middle),
                "right" => click(Button::Right),
                "type" => {
                    for sign in with.join(" ").chars() {
                        key(Press::Text(sign.to_string()));
                    }
                }
                "key" => key(Press::Name(with[0].to_owned())),
                "keep" => match shown.lock().expect("last").get(&window()) {
                    Some((_, picture)) => keep(picture, with[1]),
                    None => println!("no picture of {}", with[0]),
                },
                // What was downloaded goes with the program, or once it is dropped.
                "save" => {
                    let file = Path::new(downloads).join(with[0]);
                    match std::fs::copy(&file, file.with_extension("saved")) {
                        Ok(_) => println!("saved {}", with[0]),
                        Err(_) => println!("no download {}", with[0]),
                    }
                }
                "files" => {
                    let all = std::fs::read_dir(downloads).expect("the folder").flatten();
                    let all = all.map(|one| one.file_name().to_string_lossy().into_owned());
                    println!(
                        "{} files",
                        all.filter(|name| !name.ends_with(".saved")).count()
                    );
                }
                "crash" => crash(),
                "pictures" => {
                    let count = shown.lock().expect("last").get(&window()).map(|one| one.0);
                    println!("pictures {} {}", with[0], count.unwrap_or(0));
                }
                "#" | "" => {}
                _ => println!("no such step: {step}"),
            }
        }
        // As the app does: the program ends when nobody speaks to it.
        ours.shutdown(std::net::Shutdown::Write).expect("closed");
        println!("ended {:?}", child.wait().map(|status| status.code()));
        drop(screen);
        let _ = printer.join();
    }
}
