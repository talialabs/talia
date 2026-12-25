//! What a person does to a page, and what the page asks of the app for it.

use std::time::Duration;

use talia_native_page::{Held, Input, Keys, Mouse, Page, Painter, Size, Told};

use crate::{LAMPS, open, page, place};

fn at(x: f64, y: f64) -> Mouse {
    #[expect(clippy::cast_possible_truncation, reason = "a place on a page")]
    let (x, y) = (x as f32, y as f32);
    Mouse {
        x,
        y,
        ..Mouse::default()
    }
}

fn middle([x, y, w, h]: [f64; 4]) -> Mouse {
    at(x + w / 2.0, y + h / 2.0)
}

fn hover(page: &mut Page, mouse: Mouse) -> Vec<Told> {
    page.input(Input::Move(mouse), Duration::from_millis(10));
    page.told()
}

fn click(page: &mut Page, mouse: Mouse) -> Vec<Told> {
    click_at(page, mouse, Duration::from_millis(20))
}

fn click_at(page: &mut Page, mouse: Mouse, now: Duration) -> Vec<Told> {
    let down = Mouse {
        buttons: 1,
        ..mouse
    };
    page.input(Input::Move(mouse), now);
    page.input(Input::Down(down, 0), now);
    page.input(Input::Up(mouse, 0), now);
    page.told()
}

fn press(page: &mut Page, key: &str, text: Option<&str>, held: Held) {
    for down in [true, false] {
        let key = Input::Key {
            down,
            key: key.to_owned(),
            code: String::new(),
            text: text.filter(|_| down).map(str::to_owned),
            again: false,
            held,
        };
        page.input(key, Duration::from_millis(40));
    }
}

fn words(page: &mut Page, id: &str) -> String {
    page.text(id).expect("it is there")
}

#[test]
fn a_script_shows_its_words_beside_the_mouse() {
    let mut page = open(LAMPS, 728.0).expect("it is shown");
    let mut painter = Painter::default();
    let mut pixels = Vec::new();
    let tall = page.pixels().1;
    page.paint(&mut painter, 0..tall, &mut pixels);
    let before = pixels.clone();
    page.changes();

    let row = page.places()[13].1;
    hover(&mut page, middle(row));
    assert_eq!(words(&mut page, "tip"), "Hall: 38 h, mostly in the evening");
    let rows = page.changes().expect("something is painted anew");
    assert!(rows.start > 60 && rows.end < tall, "{rows:?}");
    page.paint(&mut painter, 0..tall, &mut pixels);
    assert!(pixels != before);

    page.input(Input::Leave(at(0.0, 0.0)), Duration::from_millis(40));
    page.paint(&mut painter, 0..tall, &mut pixels);
    assert!(pixels == before, "all is as it was");
}

#[test]
fn a_timer_without_a_pause_leaves_one() {
    let mut page = page("<p id=p>0</p><script>setInterval(() => p.textContent++, 0)</script>");
    let due = page.wakes_at().expect("a timer");
    let before = words(&mut page, "p");
    page.tick(due);
    assert!(words(&mut page, "p") != before);
    let next = page.wakes_at().expect("it goes on");
    assert!(next >= due + Duration::from_millis(4), "{due:?} {next:?}");
}

#[test]
fn a_press_of_a_button_runs_its_script() {
    let mut page = open(LAMPS, 728.0).expect("it is shown");
    let button = middle(place(&mut page, "button"));
    assert_eq!(words(&mut page, "sort"), "Sort by name");
    click(&mut page, button);
    assert_eq!(words(&mut page, "sort"), "Sort by hours");
    assert!(words(&mut page, "lamps").starts_with("Desk19 h"));
}

#[test]
fn the_mouse_takes_the_shape_of_what_is_under_it_and_a_title_is_told() {
    let mut page = page("<p>text</p><a href='https://example.com/a'>there</a><b title='why'>x</b>");
    let words = place(&mut page, "p");
    let told = hover(&mut page, at(words[0] + 4.0, words[1] + 10.0));
    assert_eq!(told, [Told::Cursor("text".into())]);
    let link = place(&mut page, "a");
    assert_eq!(
        hover(&mut page, middle(link)),
        [Told::Cursor("pointer".into())]
    );
    let titled = place(&mut page, "b");
    let told = hover(&mut page, middle(titled));
    assert!(told.contains(&Told::Hint(Some("why".into()))), "{told:?}");
    let told = hover(&mut page, middle(link));
    assert!(told.contains(&Told::Hint(None)), "{told:?}");
}

#[test]
fn a_link_is_told_and_not_followed() {
    let mut page = page("<a href='https://example.com/a'>there</a>");
    let link = middle(place(&mut page, "a"));
    let told = click(&mut page, link);
    let url = Told::Link("https://example.com/a".into());
    assert!(told.contains(&url), "{told:?}");
}

#[test]
fn letters_go_into_the_field_that_was_pressed() {
    let mut page = page(
        "<input value='lam' style='width:200px'><p id=p></p>\
         <script>document.querySelector('input').addEventListener('input',\
         (e)=>{document.getElementById('p').textContent=e.target.value})</script>",
    );
    let field = middle(place(&mut page, "input"));
    let told = click(&mut page, field);
    assert!(told.contains(&Told::Typing(true)), "{told:?}");
    press(&mut page, "p", Some("p"), Held::default());
    assert_eq!(words(&mut page, "p"), "lamp");
    page.input(Input::Paste("s on".into()), Duration::from_millis(40));
    assert_eq!(words(&mut page, "p"), "lamps on");
    press(&mut page, "Backspace", None, Held::default());
    assert_eq!(words(&mut page, "p"), "lamps o");
}

#[test]
fn words_are_marked_and_copied() {
    let mut page = page("<p>one two three</p>");
    let [x, y, _, h] = place(&mut page, "p");
    let now = Duration::from_millis(5);
    let (from, to) = (at(x, y + h / 2.0), at(x + 390.0, y + h / 2.0));
    let held = |mouse: Mouse| Mouse {
        buttons: 1,
        ..mouse
    };
    page.input(Input::Move(from), now);
    page.input(Input::Down(held(from), 0), now);
    // The first few pixels may still be a press.
    page.input(Input::Move(held(at(x + 9.0, from.y.into()))), now);
    page.input(Input::Move(held(to)), now);
    page.input(Input::Up(to, 0), now);
    assert_eq!(page.marked().as_deref(), Some("one two three"));
    page.told();
    let control = Held {
        control: true,
        ..Held::default()
    };
    press(&mut page, "c", None, control);
    let told = page.told();
    assert!(
        told.contains(&Told::Copy("one two three".into())),
        "{told:?}"
    );
}

#[test]
fn a_part_scrolls_by_itself_and_says_how_far() {
    let mut page = page(
        "<div style='height:60px;overflow:auto'><p style='height:300px;margin:0'>tall</p></div>",
    );
    let before = page.scrollers();
    assert_eq!(before.len(), 1);
    assert_eq!(before[0].room, [0.0, 0.0, 0.0, 240.0]);
    let inside = middle(place(&mut page, "div"));
    page.input(Input::Wheel(inside, 0.0, 100.0), Duration::from_millis(5));
    assert_eq!(page.scrollers()[0].room, [0.0, 0.0, 100.0, 140.0]);
}

#[test]
fn a_page_takes_the_width_it_is_given() {
    let mut page = page("<p>word word word word word word word word word word word word</p>");
    let wide = page.height();
    let size = Size {
        width: 120.0,
        scale: 1.0,
    };
    page.resize(size, Duration::from_millis(5));
    assert_eq!(page.pixels().0, 120);
    assert!(page.height() > wide * 2.0, "{} {wide}", page.height());
}

#[test]
fn a_script_that_draws_as_wide_as_the_page_hears_that_it_has_another_width() {
    let mut page = page(
        "<canvas id=c style='display:block;width:100%;height:50px'></canvas><p id=p></p><script>\
         const draw = () => { c.width = c.clientWidth; c.height = 50;\
         const g = c.getContext('2d'); g.fillStyle = c.width > 200 ? 'red' : 'lime';\
         g.fillRect(0, 0, c.width, 50); p.textContent += `${innerWidth} ${c.width} ` };\
         addEventListener('resize', draw); draw()</script>",
    );
    assert_eq!(colour(&mut page, "canvas"), [255, 0, 0, 255]);
    let size = Size {
        width: 120.0,
        scale: 2.0,
    };
    page.resize(size, Duration::from_millis(5));
    assert_eq!(words(&mut page, "p"), "400 384 120 104 ");
    assert_eq!(colour(&mut page, "canvas"), [0, 255, 0, 255]);
}

fn resized(page: &mut Page, width: f32) {
    let size = Size { width, scale: 2.0 };
    page.resize(size, Duration::from_millis(5));
}

#[test]
fn a_drawing_in_a_card_with_an_edge_stays_in_it() {
    let mut page = page(
        "<div id=d style='padding:20px;border:1px solid'><canvas id=c style='display:block'></canvas>\
         </div><p id=p></p><script>\
         new ResizeObserver(([{ contentRect: { width, height }, devicePixelContentBoxSize: [dots] }]) => {\
         c.style.width = width + 'px'; c.style.height = height + 'px'; c.width = dots.inlineSize;\
         p.textContent += `${width} ${height} ${c.width} ` }).observe(d)</script>",
    );
    for width in [300.0, 200.0, 300.0] {
        resized(&mut page, width);
    }
    assert_eq!(
        words(&mut page, "p"),
        "342 150 684 242 150 484 142 150 284 242 150 484 "
    );
    let card = place(&mut page, "div");
    assert_eq!((card[2], card[3]), (284.0, 192.0));
}

#[test]
fn a_press_written_in_the_text_finds_what_a_later_script_makes() {
    let mut page = page(
        "<b style='display:block;height:50px' onclick='go(this)'>b</b><p id=p></p><script>\
         const go = (el) => { p.textContent += el.tagName }</script>",
    );
    let mouse = middle(place(&mut page, "b"));
    click(&mut page, mouse);
    assert_eq!(words(&mut page, "p"), "B");
}

#[test]
fn a_drawing_that_is_observed_anew_each_time_does_not_pile_up() {
    let mut page = page(
        "<div id=d style='height:50px'></div><p id=p></p><script>\
         let told = 0, same = 0;\
         const say = () => { p.textContent = `${told} ${same}` };\
         const all = new ResizeObserver(() => { told += 1; say(); all.disconnect(); all.observe(d) });\
         all.observe(d);\
         const one = new ResizeObserver(() => { same += 1; say(); one.observe(d) });\
         one.observe(d);\
         try { one.observe(null) } catch { p.title = 'none' }</script>",
    );
    let end = Duration::from_secs(2);
    let mut rounds = 0;
    while let Some(due) = page.wakes_at().filter(|due| *due <= end) {
        page.tick(due);
        rounds += 1;
        assert!(rounds < 300, "it never rests");
    }
    let said = words(&mut page, "p");
    let (told, same) = said.split_once(' ').expect("two numbers");
    let told: u32 = told.parse().expect("a number");
    assert!((1..300).contains(&told), "{said}");
    assert_eq!(same, "1");
}

#[test]
fn a_drawing_as_tall_as_the_window_stays_so() {
    let text = "<!doctype html><html><head></head><body onresize='draw()' style='margin:0'>\
        <canvas id=c style='display:block'></canvas><p id=p></p><script>\
        const draw = () => { c.height = innerHeight / 2; p.textContent += `${c.height} ` };\
        draw()</script></body></html>";
    let mut page = open(text, 400.0).expect("it is shown");
    for width in [300.0, 200.0] {
        resized(&mut page, width);
    }
    assert_eq!(words(&mut page, "p"), "300 300 300 ");
}

#[test]
fn what_is_caught_with_the_mouse_is_caught_once() {
    let mut page = page(
        "<b style='display:block;height:50px'>b</b><p id=p></p><script>\
         const b = document.querySelector('b');\
         b.onmouseenter = () => { p.textContent += 'caught '; b.remove() }</script>",
    );
    let mouse = middle(place(&mut page, "b"));
    hover(&mut page, mouse);
    hover(&mut page, mouse);
    assert_eq!(words(&mut page, "p"), "caught ");
}

#[test]
fn a_script_hears_that_the_page_has_the_keys_and_has_them_no_more() {
    let mut page = page(
        "<p id=p></p><script>onfocus = () => p.textContent += 'on ';\
         addEventListener('blur', (e) => p.textContent += `off ${e instanceof FocusEvent}`)</script>",
    );
    for is in [true, false] {
        assert!(page.input(Input::Focus(is), Duration::from_millis(10)));
    }
    assert_eq!(words(&mut page, "p"), "on off true");
}

#[test]
fn a_page_makes_what_is_heard_itself() {
    let mut page = page(
        "<button>x</button><p id=p></p><script>\
         class Store extends EventTarget { set(value) {\
         return this.dispatchEvent(new CustomEvent('new', { detail: value, cancelable: true })) } }\
         class Told extends Event { constructor(words) { super('told'); this.words = words } }\
         const store = new Store(), said = [];\
         store.addEventListener('new', () => { throw new Error('mine alone') });\
         store.addEventListener('new', (e) => { said.push(e.detail, e.target === store,\
         e instanceof Event, e.composedPath().length); e.preventDefault() });\
         p.addEventListener('told', (e) => said.push(e.words, e instanceof Told));\
         document.querySelector('button').onclick = () => { said.push(store.set(3));\
         p.dispatchEvent(new Told('hi')); said.push(p instanceof EventTarget);\
         p.textContent = said.join(' ') }</script>",
    );
    let button = middle(place(&mut page, "button"));
    click(&mut page, button);
    assert_eq!(words(&mut page, "p"), "3 true true 1 false hi true true");
}

#[test]
fn a_timer_of_a_page_runs_in_its_own_time() {
    let mut page = page(
        "<p id=p>0</p><script>let n=0;setInterval(()=>{\
         document.getElementById('p').textContent=++n},1000)</script>",
    );
    assert_eq!(words(&mut page, "p"), "0");
    let next = page.wakes_at().expect("a timer");
    assert!(
        next > Duration::from_millis(900) && next <= Duration::from_secs(1),
        "{next:?}"
    );
    page.tick(next);
    assert_eq!(words(&mut page, "p"), "1");
}

#[test]
fn a_page_moves_things_by_the_time_its_frames_are_told() {
    let mut page = page(
        "<p id=p></p><script>let from=performance.now(),far=0;const step=(now)=>{\
         far+=now-from;from=now;p.textContent=Math.round(far/100);requestAnimationFrame(step)};\
         requestAnimationFrame(step)</script>",
    );
    let end = Duration::from_millis(1010);
    while let Some(next) = page.wakes_at().filter(|next| *next <= end) {
        page.tick(next);
    }
    assert_eq!(words(&mut page, "p"), "10");
}

/// Everything the slider's listeners were told, as the page wrote it down.
const SLIDER: &str = "<input id=s type=range min=0 max=50 step=5 value=10 style='width:216px'>\
    <p id=p></p><script>for (const type of ['input', 'change', 'click'])\
    s.addEventListener(type, () => p.textContent += `${type} ${s.value} `)</script>";

#[test]
fn a_slider_follows_the_mouse_and_says_what_it_is_then() {
    let mut page = page(SLIDER);
    let [x, y, w, h] = place(&mut page, "input");
    assert_eq!((w, h), (216.0, 16.0));
    let now = Duration::from_millis(20);
    let held = |value: f64| Mouse {
        buttons: 1,
        ..at(x + 8.0 + value * 4.0, y + 8.0)
    };
    page.input(Input::Move(at(x + 48.0, y + 8.0)), now);
    page.input(Input::Down(held(10.0), 0), now);
    assert_eq!(words(&mut page, "p"), "", "it is only taken hold of");
    page.input(Input::Move(held(21.0)), now);
    page.input(Input::Move(held(80.0)), now);
    page.input(Input::Up(held(80.0), 0), now);
    assert_eq!(words(&mut page, "p"), "input 20 input 50 change 50 ");
    click(&mut page, held(0.0));
    assert_eq!(
        words(&mut page, "p"),
        "input 20 input 50 change 50 input 0 change 0 click 0 "
    );
}

#[test]
fn a_slider_that_was_pressed_takes_the_arrow_keys() {
    let mut page = page(SLIDER);
    let slider = place(&mut page, "input");
    let told = click(&mut page, at(slider[0] + 48.0, slider[1] + 8.0));
    assert!(told.contains(&Told::Keys(Keys::Steps)), "{told:?}");
    for key in ["ArrowRight", "End", "PageDown"] {
        press(&mut page, key, None, Held::default());
    }
    assert_eq!(
        words(&mut page, "p"),
        "click 10 input 15 change 15 input 50 change 50 input 45 change 45 "
    );
    let text = place(&mut page, "p");
    let told = click_at(&mut page, middle(text), Duration::from_millis(60));
    assert!(told.contains(&Told::Keys(Keys::None)), "{told:?}");
}

#[test]
fn a_slider_from_the_right_to_the_left_grows_to_the_left() {
    let mut page = page(&SLIDER.replace("type=range", "type=range dir=rtl"));
    let [x, y, ..] = place(&mut page, "input");
    click(&mut page, at(x + 9.0, y + 8.0));
    press(&mut page, "ArrowRight", None, Held::default());
    assert_eq!(
        words(&mut page, "p"),
        "input 50 change 50 click 50 input 45 change 45 "
    );
}

#[test]
fn an_element_holds_the_mouse_only_while_a_button_is_down() {
    let mut page = page(
        "<b id=b style='display:block;width:50px;height:50px'>b</b><i>i</i><p id=p></p><script>\
         b.onpointermove = (e) => { b.setPointerCapture(e.pointerId); p.textContent += 'b' };\
         b.onlostpointercapture = () => p.textContent += '-'</script>",
    );
    let [x, y, ..] = place(&mut page, "b");
    for x in [x + 5.0, x + 80.0, x + 90.0] {
        page.input(Input::Move(at(x, y + 5.0)), Duration::from_millis(10));
    }
    assert!(!words(&mut page, "p").contains("bb"));
}

#[test]
fn a_game_that_makes_a_sound_starts_without_one() {
    let mut page = page(
        "<button>Start</button><p id=p></p><script>\
         document.querySelector('button').onclick = async () => {\
         const sound = new (window.AudioContext || window.webkitAudioContext)();\
         const tone = sound.createOscillator(), gain = sound.createGain();\
         tone.connect(gain).connect(sound.destination); tone.frequency.value = 440;\
         gain.gain.setValueAtTime(0.1, sound.currentTime);\
         gain.gain.exponentialRampToValueAtTime(0.001, sound.currentTime + 0.2);\
         tone.start(); tone.stop(sound.currentTime + 0.2);\
         await new Audio('beep.mp3').play(); p.textContent = 'on';\
         window.onkeydown = (e) => p.textContent += e.key }</script>",
    );
    let button = middle(place(&mut page, "button"));
    let told = click(&mut page, button);
    assert_eq!(words(&mut page, "p"), "on");
    assert!(told.contains(&Told::Keys(Keys::All)), "{told:?}");
    press(&mut page, "a", Some("a"), Held::default());
    assert_eq!(words(&mut page, "p"), "ona");
}

#[test]
fn a_page_that_listens_for_keys_gets_them() {
    let game = "<canvas id=c></canvas><p id=p></p><script>\
        addEventListener('keydown', (e) => p.textContent += e.key)</script>";
    let mut page = page(game);
    let canvas = middle(place(&mut page, "canvas"));
    assert!(click(&mut page, canvas).contains(&Told::Keys(Keys::All)));
    press(&mut page, "ArrowUp", None, Held::default());
    assert_eq!(words(&mut page, "p"), "ArrowUp");
}

/// The colour in the middle of an element, as it is painted.
fn colour(page: &mut Page, tag: &str) -> [u8; 4] {
    let mouse = middle(place(page, tag));
    let (wide, tall) = page.pixels();
    let mut pixels = Vec::new();
    page.paint(&mut Painter::default(), 0..tall, &mut pixels);
    #[expect(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "a place on the page"
    )]
    let (x, y) = ((mouse.x * 2.0) as usize, (mouse.y * 2.0) as usize);
    let at = (y * wide as usize + x) * 4;
    pixels[at..at + 4].try_into().expect("a pixel")
}

#[test]
fn a_canvas_is_painted_again_when_a_script_draws_on_it() {
    let mut page = page(
        "<canvas id=c width=100 height=50></canvas><button>x</button><script>\
         const g = c.getContext('2d'); g.fillStyle = 'red'; g.fillRect(0, 0, 100, 50);\
         document.querySelector('button').onclick = () =>\
         { g.fillStyle = 'lime'; g.fillRect(0, 0, 100, 50) }</script>",
    );
    assert_eq!(colour(&mut page, "canvas"), [255, 0, 0, 255]);
    page.changes();
    let button = middle(place(&mut page, "button"));
    click(&mut page, button);
    assert!(page.changes().is_some());
    assert_eq!(colour(&mut page, "canvas"), [0, 255, 0, 255]);
}

#[test]
fn a_canvas_that_is_asked_for_too_much_is_still_painted() {
    let mut page = page(
        "<canvas id=c width=100 height=100></canvas><script>\
         const g = c.getContext('2d');\
         g.save(); g.setLineDash([1e-6, 1e-6]); g.moveTo(0, 0); g.lineTo(1e6, 1e6); g.stroke();\
         g.shadowBlur = 1e6; g.shadowColor = 'red'; g.shadowOffsetY = 1e20;\
         g.fillRect(10, 10, 50, 50); g.restore();\
         g.beginPath(); g.arc(0, 0, 1e308, 0, 6); g.fill(); g.stroke();\
         for (let i = 0; i < 5000; i++) { g.beginPath(); g.arc(50, 50, 45, 0, 7); g.clip(); }\
         for (let i = 0; i < 5000; i++) { g.save(); g.beginPath();\
         g.arc(50, 50, 40 + i / 1e3, 0, 7); g.clip(); }\
         const small = g.createPattern(c, 'repeat'); small.setTransform(new DOMMatrix([1e-9, 0, 0, 1e-9, 0, 0]));\
         g.fillStyle = small; g.fillRect(0, 0, 100, 100);\
         g.scale(1e300, 1e300); g.scale(1e300, 1e300); g.fillRect(0, 0, 1, 1); g.resetTransform();\
         g.beginPath(); g.moveTo(-1e9, 50); g.lineTo(1e300, 50);\
         g.strokeStyle = 'blue'; g.lineWidth = 30; g.stroke()</script>",
    );
    assert_eq!(colour(&mut page, "canvas"), [0, 0, 255, 255]);
}

#[test]
fn canvases_that_a_script_has_done_with_make_room() {
    let mut page = page(
        "<canvas id=c width=100 height=100></canvas><script>\
         const ink = document.createElement('canvas'); ink.getContext('2d').fillStyle = 'lime';\
         ink.getContext('2d').fillRect(0, 0, 300, 150);\
         for (let i = 0; i < 17; i++) { const one = document.createElement('canvas');\
         one.width = one.height = 2000; const g = one.getContext('2d');\
         g.drawImage(ink, 0, 0); c.getContext('2d').drawImage(one, 0, 0); }</script>",
    );
    assert_eq!(colour(&mut page, "canvas"), [0, 255, 0, 255]);
}

#[test]
fn a_canvas_shows_what_was_drawn_on_it_before_it_was_in_the_page() {
    let mut page = page(
        "<button>x</button><script>const made = document.createElement('canvas');\
         made.width = made.height = 40; const g = made.getContext('2d');\
         g.fillStyle = 'lime'; g.fillRect(0, 0, 40, 40);\
         document.querySelector('button').onclick = () => document.body.append(made)</script>",
    );
    page.changes();
    let button = middle(place(&mut page, "button"));
    click(&mut page, button);
    assert_eq!(colour(&mut page, "canvas"), [0, 255, 0, 255]);
}

#[test]
fn a_page_of_its_own_is_dark_only_when_it_says_so() {
    for (style, ground) in [
        ("", 255),
        (
            "@media (prefers-color-scheme: dark) { p { margin: 0 } }",
            255,
        ),
        (":root { color-scheme: light }", 255),
        (":root { color-scheme: light dark }", 18),
    ] {
        let mut page = page(&format!(
            "<style>{style}</style><i style='display:block;height:9px'>"
        ));
        assert_eq!(
            colour(&mut page, "i"),
            [ground, ground, ground, 255],
            "{style}"
        );
    }
    let told = "<meta name=color-scheme content='dark light'><i style='display:block;height:9px'>";
    assert_eq!(colour(&mut page(told), "i"), [18, 18, 18, 255]);
}

#[test]
fn a_page_of_the_server_stands_on_the_apps_ground_unless_it_is_of_the_other_scheme() {
    for (style, ground) in [
        ("", [0; 4]),
        (":root { color-scheme: light dark }", [0; 4]),
        (":root { color-scheme: light }", [255; 4]),
    ] {
        let mut page = page(&format!(
            "<style id=\"t3-theme\"></style><style>{style}</style>\
             <i style='display:block;height:9px'>"
        ));
        assert_eq!(colour(&mut page, "i"), ground, "{style}");
    }
}
