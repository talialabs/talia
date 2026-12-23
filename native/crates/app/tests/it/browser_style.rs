//! The style panel of a marking: what its controls send to the page's script.

use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::{Arc, Mutex};

use rune::{Env, Key, KeyEvent, Runtime};
use serde_json::{Value, json};
use talia_native::app::{App, Server};
use talia_native::{SIZE, host_with, scenes};
use talia_native_client::browser_draw::styles::Field;
use talia_native_client::tabs::Direction;
use talia_native_client::{Action, Store};
use talia_native_testing::{Home, Server as Talia};

use crate::browser_pick::say;
use crate::server::{now, until};
use crate::{FRAME, beside, enter, scene, scene_in, settle};

/// The properties that were set on the page, in the order they were sent.
fn sets(runtime: &Runtime<App>) -> Vec<(String, String)> {
    let main = runtime.state.main().expect("the main screen");
    let Server::Scripted(actions) = &main.server else {
        panic!("a scripted server");
    };
    let set = |action: &Action| {
        let Action::Tell { message, .. } = action else {
            return None;
        };
        let message: Value = serde_json::from_str(message).ok()?;
        let word = |name: &str| message[name].as_str().map(str::to_owned);
        (message["op"] == "style").then(|| word("property").zip(word("value")))?
    };
    actions.iter().filter_map(set).collect()
}

/// What the page was told of a press, the wheel or a key.
fn reached_the_page(runtime: &Runtime<App>) -> Vec<String> {
    let main = runtime.state.main().expect("the main screen");
    let Server::Scripted(actions) = &main.server else {
        panic!("a scripted server");
    };
    let input = |action: &Action| {
        let Action::Tell { message, .. } = action else {
            return None;
        };
        let said: Value = serde_json::from_str(message).ok()?;
        let pressed = said["type"] == "mouse" && said["action"] != "move";
        (pressed || said["type"] == "wheel" || said["type"] == "key").then(|| message.to_string())
    };
    actions.iter().filter_map(input).collect()
}

/// The colour a swatch shows.
fn swatch(runtime: &Runtime<App>, field: Field) -> String {
    let main = runtime.state.main().expect("the main screen");
    main.style_swatch(field).hex()
}

fn said(runtime: &Runtime<App>, field: Field) -> String {
    let main = runtime.state.main().expect("the main screen");
    main.style_panel()
        .expect("the panel")
        .says(field)
        .to_owned()
}

/// The page tells the selected element's looks again, with these text and border colours.
fn page_says(runtime: &mut Runtime<App>, color: &str, border: &str, changes: u64) {
    let looks = json!({
        "color": color, "background-color": "rgb(37, 99, 235)", "border-color": border,
        "rectWidth": 200, "rectHeight": 70,
    });
    let selection = json!({
        "type": "selection", "view": [600, 760], "changes": changes, "styles": looks,
        "elements": [{"id": "element_a", "rect": {"x": 30, "y": 408, "width": 200, "height": 70}}],
    });
    say(runtime, selection);
}

fn pairs(all: &[(&str, &str)]) -> Vec<(String, String)> {
    let one = |(property, value): &(&str, &str)| ((*property).to_owned(), (*value).to_owned());
    all.iter().map(one).collect()
}

fn place(runtime: &Runtime<App>, key: &str) -> Option<[f32; 4]> {
    let mut all = runtime.elements().into_iter();
    all.find(|one| one.key.as_deref() == Some(key))
        .map(|one| one.rect)
}

/// Scrolls the panel until the whole control is in it.
fn show(runtime: &mut Runtime<App>, key: &str) {
    for _ in 0..40 {
        let (Some(panel), Some(control)) = (place(runtime, "browser-style"), place(runtime, key))
        else {
            break;
        };
        let ([x, top, width, height], [_, y, _, tall]) = (panel, control);
        if y >= top && y + tall <= top + height {
            break;
        }
        let by = if y < top { 40.0 } else { -40.0 };
        runtime.wheel(x + width / 2.0, top + height / 2.0, by);
        settle(runtime);
    }
}

fn press(runtime: &mut Runtime<App>, key: &str) {
    show(runtime, key);
    runtime.click(key);
    settle(runtime);
}

#[test]
fn the_panels_controls_set_looks_on_the_page() {
    let mut runtime = scene("browser-style");
    settle(&mut runtime);
    assert_eq!(sets(&runtime), []);
    // A swatch shows the colour its field names, which is the page's.
    assert_eq!(swatch(&runtime, Field::TextColor), "#ffffff");
    assert_eq!(swatch(&runtime, Field::Background), "#2563eb");
    assert_eq!(swatch(&runtime, Field::BorderColor), "#ffffff");
    // A colour's words take the room beside their swatch.
    let width = |key: &str| place(&runtime, key).expect("on the screen")[2];
    assert!(width("browser-style-Text color") > width("browser-style-Font size") - 40.0);
    press(&mut runtime, "browser-style-weight-trigger");
    runtime.click("browser-style-weight-option-700");
    settle(&mut runtime);
    press(&mut runtime, "browser-style-font-trigger");
    runtime.click("browser-style-font-option-serif");
    settle(&mut runtime);
    assert_eq!(
        sets(&runtime),
        pairs(&[("font-weight", "700"), ("font-family", "serif")])
    );

    // The arrows of a number field step it; the ratio is held, so the height follows the width.
    press(&mut runtime, "browser-style-Width");
    runtime.key(KeyEvent::from(Key::Up));
    settle(&mut runtime);
    assert_eq!(
        sets(&runtime)[2..],
        pairs(&[("width", "201px"), ("height", "70px")])
    );

    // Words are set when Return is pressed, and leaving an untouched field sets nothing.
    press(&mut runtime, "browser-style-Margin");
    press(&mut runtime, "browser-style-Gap");
    assert_eq!(sets(&runtime).len(), 4);
    enter(&mut runtime, " 2px");
    settle(&mut runtime);
    assert_eq!(sets(&runtime)[4..], pairs(&[("gap", "0px 2px")]));

    // A colour's name shows on the swatch once the page has said what it comes to; a border that
    // takes the text's colour follows, in its field too.
    write_over(&mut runtime, "browser-style-Text color", "green");
    assert_eq!(sets(&runtime)[5..], pairs(&[("color", "green")]));
    page_says(&mut runtime, "rgb(0, 128, 0)", "rgb(0, 128, 0)", 1);
    assert_eq!(swatch(&runtime, Field::TextColor), "#008000");
    assert_eq!(said(&runtime, Field::TextColor), "green");
    assert_eq!(swatch(&runtime, Field::BorderColor), "#008000");
    assert_eq!(said(&runtime, Field::BorderColor), "rgb(0, 128, 0)");

    // More changes than go with a message are said to be left out.
    assert!(runtime.find("browser-style-too-many").is_none());
    page_says(&mut runtime, "rgb(0, 128, 0)", "rgb(0, 128, 0)", 201);
    assert!(runtime.find("browser-style-too-many").is_some());

    // What is done in the panel stays in it.
    assert_eq!(reached_the_page(&runtime), Vec::<String>::new());

    // Folding the panel takes the controls away; Escape in a field ends the picking.
    press(&mut runtime, "browser-style-toggle");
    assert!(runtime.find("browser-style").is_none());
    press(&mut runtime, "browser-style-toggle");
    press(&mut runtime, "browser-style-Padding");
    runtime.key(KeyEvent::from(Key::Escape));
    settle(&mut runtime);
    let main = runtime.state.main().expect("the main screen");
    assert!(!main.picking_element());
    assert!(runtime.find("browser-style").is_none());
    assert_eq!(sets(&runtime).len(), 6);
    let ended = json!({"type": "pick", "on": false}).to_string();
    let Server::Scripted(actions) = &main.server else {
        panic!("a scripted server");
    };
    assert!(actions.iter().any(
        |action| matches!(action, Action::Tell { message, .. } if &**message == ended.as_str())
    ));
}

/// The card's own words for its looks, spaced as nothing that rewrites them would space them.
const WRITTEN: &str = "width:100vw;  height:100vh; background:#e8702a; color: black";

fn how_many(runtime: &Runtime<App>, key: &str) -> usize {
    let all = runtime.elements().into_iter();
    all.filter(|one| one.key.as_deref() == Some(key)).count()
}

#[test]
fn beside_another_pane_a_list_is_drawn_once_and_goes_with_the_marking() {
    let mut runtime = scene_in("browser-style", (2400.0, 900.0), || scenes::NOW);
    let main = runtime.state.main_mut().expect("the main screen");
    let marked = main.pane();
    main.open_beside("t3", Direction::Right);
    settle(&mut runtime);
    runtime
        .state
        .main_mut()
        .expect("the main screen")
        .focus_pane(marked);
    settle(&mut runtime);
    press(&mut runtime, "browser-style-weight-trigger");
    assert_eq!(how_many(&runtime, "browser-style-weight-option-700"), 1);
    runtime.click("browser-style-weight-option-700");
    settle(&mut runtime);
    assert_eq!(sets(&runtime), pairs(&[("font-weight", "700")]));

    // A list that is open when the marking ends leaves nothing over the window.
    press(&mut runtime, "browser-style-weight-trigger");
    let main = runtime.state.main_mut().expect("the main screen");
    main.end_element_pick();
    settle(&mut runtime);
    assert_eq!(how_many(&runtime, "browser-style-weight-option-700"), 0);
}

#[test]
fn a_picker_is_closed_by_another_element_and_a_drag_given_up_leaves_no_black() {
    let mut runtime = scene("browser-style");
    settle(&mut runtime);
    // No border colour at all: given up, a drag of its picker leaves it so.
    page_says(&mut runtime, "rgb(255, 255, 255)", "rgba(0, 0, 0, 0)", 0);
    press(&mut runtime, "browser-style-swatch-Border color");
    show(&mut runtime, "square");
    let [x, y, width, height] = place(&runtime, "square").expect("the picker");
    runtime.pointer_down(x + width / 2.0, y + height / 2.0);
    settle(&mut runtime);
    assert_eq!(sets(&runtime).len(), 1);
    runtime.key(KeyEvent::from(Key::Escape));
    runtime.pointer_up(x + width / 2.0, y + height / 2.0);
    settle(&mut runtime);
    let last = sets(&runtime).pop().expect("a change");
    assert_eq!(last, pairs(&[("border-color", "rgba(0, 0, 0, 0)")])[0]);
    assert_eq!(said(&runtime, Field::BorderColor), "rgba(0, 0, 0, 0)");
    let main = runtime.state.main().expect("the main screen");
    assert_eq!(main.style_alpha(Field::BorderColor), Some(0.0));
    assert!(main.picking_element());

    // The picker is the element's: it goes when another is selected, and so does its colour.
    assert!(runtime.find("browser-style-picker-Border color").is_some());
    let looks = json!({"border-color": "rgb(255, 0, 0)", "rectWidth": 20, "rectHeight": 10});
    let another = json!({
        "type": "selection", "view": [600, 760], "changes": 1, "styles": looks,
        "elements": [{"id": "element_b", "rect": {"x": 1, "y": 1, "width": 20, "height": 10}}],
    });
    say(&mut runtime, another);
    assert!(runtime.find("browser-style-picker-Border color").is_none());
    assert_eq!(swatch(&runtime, Field::BorderColor), "#ff0000");
}

#[test]
fn in_a_low_window_the_looks_scroll_and_the_buttons_stay_in_sight() {
    let mut runtime = scene_in("browser-style", (1360.0, 420.0), || scenes::NOW);
    let [_, top, _, height] = place(&runtime, "browser-page").expect("the page");
    assert!(height < 330.0, "{height}");
    for key in [
        "browser-mark-cancel",
        "browser-mark-add",
        "browser-mark-send",
    ] {
        let [_, y, _, tall] = place(&runtime, key).expect(key);
        assert!(y >= top && y + tall <= top + height, "{key}: {y} {tall}");
    }
    // The last control is still to be had.
    press(&mut runtime, "browser-style-Gap");
    enter(&mut runtime, " 2px");
    settle(&mut runtime);
    assert_eq!(sets(&runtime), pairs(&[("gap", "0px 2px")]));
}

#[test]
fn the_count_has_room_beside_the_panels_buttons() {
    let mut runtime = scene("browser-style");
    settle(&mut runtime);
    // As wide as "12 elements" is drawn.
    let [x, _, wide, _] = place(&runtime, "browser-mark-count").expect("the count");
    let [toggle, ..] = place(&runtime, "browser-style-toggle").expect("the button");
    assert!(wide >= 80.0 && x + wide <= toggle, "{x} {wide} {toggle}");
}

/// Serves a page of one card, and keeps what the card says of itself: its `style` attribute and
/// what its size, colour and padding come to, each time the attribute changes.
fn own_page(said: Arc<Mutex<Vec<Value>>>) -> u16 {
    let listener = TcpListener::bind("127.0.0.1:0").expect("a port");
    let port = listener.local_addr().expect("an address").port();
    let page = format!(
        "<!doctype html><title>Own page</title><body style=\"margin:0\">\
         <div id=\"card\" style=\"{WRITTEN}\">Card</div><script>\
         const card = document.getElementById('card'); let n = 0;\
         const tell = () => {{ const now = getComputedStyle(card);\
         fetch('/card', {{method: 'POST', body: JSON.stringify({{n: n++,\
         attr: card.getAttribute('style'), size: now.fontSize, color: now.color,\
         padding: now.padding}})}}); }};\
         new MutationObserver(tell).observe(card, {{attributes: true}}); tell();\
         </script>"
    );
    std::thread::spawn(move || {
        for socket in listener.incoming() {
            let Ok(socket) = socket else { continue };
            let (page, said) = (page.clone(), said.clone());
            std::thread::spawn(move || answer(socket, &page, &said));
        }
    });
    port
}

fn answer(socket: TcpStream, page: &str, said: &Mutex<Vec<Value>>) {
    let mut socket = BufReader::new(socket);
    let (mut first, mut length) = (String::new(), 0);
    loop {
        let mut line = String::new();
        if socket.read_line(&mut line).unwrap_or(0) == 0 {
            return;
        }
        if line == "\r\n" {
            break;
        }
        if let Some(rest) = line.to_ascii_lowercase().strip_prefix("content-length:") {
            length = rest.trim().parse().unwrap_or(0);
        }
        if first.is_empty() {
            first = line;
        }
    }
    let mut body = vec![0; length];
    if socket.read_exact(&mut body).is_err() {
        return;
    }
    let page = if first.starts_with("POST /card") {
        if let Ok(one) = serde_json::from_slice(&body) {
            said.lock().expect("what was said").push(one);
        }
        ""
    } else {
        page
    };
    let _ = write!(
        socket.get_mut(),
        "HTTP/1.1 200 OK\r\nContent-Type: text/html\r\nContent-Length: {}\r\n\
         Connection: close\r\n\r\n{page}",
        page.len()
    );
}

/// What the card said last: its attribute, size, colour and padding.
fn card(said: &Mutex<Vec<Value>>) -> Option<[String; 4]> {
    let said = said.lock().expect("what was said");
    let last = said.iter().max_by_key(|one| one["n"].as_u64())?;
    Some(
        ["attr", "size", "color", "padding"]
            .map(|name| last[name].as_str().unwrap_or_default().to_owned()),
    )
}

/// Writes over what a field of the panel says, and Return.
fn write_over(runtime: &mut Runtime<App>, key: &str, words: &str) {
    press(runtime, key);
    runtime.key(KeyEvent::from(Key::End));
    for _ in 0..30 {
        runtime.key(KeyEvent::from(Key::Backspace));
    }
    enter(runtime, words);
    settle(runtime);
}

/// Selects the card and unfolds the panel.
fn pick_the_card(runtime: &mut Runtime<App>) {
    runtime.click("browser-pick");
    until(runtime, "picking", |runtime| {
        let main = runtime.state.main();
        main.is_some_and(talia_native::app::Main::picking_element)
    });
    runtime.click("browser-page");
    until(runtime, "the selected card", |runtime| {
        runtime.find("browser-style-toggle").is_some()
    });
    press(runtime, "browser-style-toggle");
}

#[test]
fn the_panel_changes_a_real_page_and_cancel_gives_it_back() {
    let tokio = tokio::runtime::Runtime::new().expect("a runtime");
    let home = Home::new();
    // Without a browser here the server would download one.
    if !home.browser() {
        eprintln!("no chrome-headless-shell here: skipped");
        return;
    }
    let said = Arc::new(Mutex::new(Vec::new()));
    let port = own_page(said.clone());
    let (server, link) = tokio.block_on(async {
        let server = Talia::start(&home, 0).await;
        let session = server.pair().await;
        server.create_project(&home, &session).await;
        server.create_thread(&session, "one", "First thread").await;
        let link = server.new_pairing_url(&session).await;
        (server, link)
    });
    let host = host_with(Store::in_home(&home.path().join("home")), now);
    let mut runtime = host.headless_runtime_with_on_ready(SIZE, Env::new(false, 1.0));
    runtime.frame(FRAME);
    runtime.click("link");
    enter(&mut runtime, &link);
    until(&mut runtime, "a server with a browser", |runtime| {
        let main = runtime.state.main();
        main.is_some_and(|main| main.thread().is_some() && main.browser_supported())
    });
    settle(&mut runtime);
    beside::new_tab(&mut runtime);
    runtime.click("open:b");
    until(&mut runtime, "a new tab", |runtime| {
        runtime.find("browser-address").is_some()
    });
    runtime.click("browser-address");
    enter(&mut runtime, &format!("localhost:{port}"));
    until(&mut runtime, "the page and its button", |runtime| {
        runtime.find("browser-pick").is_some() && card(&said).is_some()
    });
    let before = card(&said).expect("the card");
    assert_eq!(before[0], WRITTEN);

    // Size, colour and padding: the page shows each, and so does the swatch.
    let change = |runtime: &mut Runtime<App>| {
        pick_the_card(runtime);
        write_over(runtime, "browser-style-Font size", "32");
        write_over(runtime, "browser-style-Text color", "rgb(0, 0, 255)");
        write_over(runtime, "browser-style-Padding", "8px");
        until(runtime, "the changed card", |_| {
            card(&said).is_some_and(|now| now[1..] == ["32px", "rgb(0, 0, 255)", "8px"])
        });
    };
    change(&mut runtime);
    assert_eq!(swatch(&runtime, Field::TextColor), "#0000ff");

    // Cancel gives the page back exactly as it was.
    // The panel's buttons take no press just after it came.
    crate::browser_pick::once_live(&mut runtime);
    runtime.click("browser-mark-cancel");
    until(&mut runtime, "the card as it was", |_| {
        card(&said).as_ref() == Some(&before)
    });

    // What is sent names each change, and the page is given back.
    change(&mut runtime);
    crate::browser_pick::once_live(&mut runtime);
    runtime.click("browser-mark-add");
    until(&mut runtime, "the card as it was", |runtime| {
        runtime.find("browser-mark-add").is_none() && card(&said).as_ref() == Some(&before)
    });
    // In one pane the page lies over the conversation, whose field has the chip.
    beside::open_conversation(&mut runtime);
    let records = beside::talk(&runtime, |main| main.context_records(&main.draft_words()));
    let changes = records[0]["styleChanges"].to_string();
    for named in [
        "font-size: ",
        "→ 32px",
        "color: ",
        "→ rgb(0, 0, 255)",
        "padding: ",
        "→ 8px",
    ] {
        assert!(changes.contains(named), "{named}: {changes}");
    }
    drop(runtime);
    tokio.block_on(server.kill());
}
