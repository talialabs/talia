//! A trial: pages from files into pictures, with the time each step takes. One line per page on
//! standard input: `<html file> <width> <dark|light> <scale> <png file>`, one JSON line back.

use std::io::{BufRead, Write};
use std::time::Instant;

use anyrender::{PaintScene as _, render_to_buffer};
use anyrender_vello_cpu::VelloCpuImageRenderer;
use blitz_dom::{Document as _, DocumentConfig};
use blitz_paint::paint_scene;
use blitz_traits::events::{
    BlitzPointerEvent, BlitzPointerId, MouseEventButton, MouseEventButtons, Point, PointerCoords,
    PointerDetails, UiEvent, UiEventData,
};
use blitz_traits::shell::{ColorScheme, Viewport};
use blitz_traits::time::Timestamp;
use blitz_vibey_script::ScriptDocument;
use fontique as _;
use serde_json::json;

fn since(start: Instant) -> f64 {
    (start.elapsed().as_secs_f64() * 100_000.0).round() / 100.0
}

fn memory() -> u64 {
    std::fs::read_to_string("/proc/self/statm")
        .ok()
        .and_then(|text| text.split(' ').nth(1).and_then(|pages| pages.parse::<u64>().ok()))
        .map_or(0, |pages| pages * 4 / 1024)
}

fn pointer(x: f32, y: f32) -> UiEvent {
    UiEvent::untimed(UiEventData::PointerMove(BlitzPointerEvent {
        id: BlitzPointerId::MOUSE,
        is_primary: true,
        coords: PointerCoords {
            page_x: x,
            page_y: y,
            screen_x: x,
            screen_y: y,
            client_x: x,
            client_y: y,
        },
        button: MouseEventButton::Main,
        buttons: MouseEventButtons::empty(),
        mods: Default::default(),
        details: PointerDetails::default(),
        element: Point::default(),
        active_pointers: Default::default(),
    }))
}

fn paint(doc: &mut ScriptDocument, width: u32, height: u32) -> Vec<u8> {
    render_to_buffer::<VelloCpuImageRenderer, _>(
        |scene| {
            scene.reset();
            paint_scene(scene, &mut doc.inner_mut(), 1.0, width, height, 0, 0);
        },
        width,
        height,
    )
}

const BOXES: &str = "__blitz_send_message(JSON.stringify([...document.querySelectorAll('body, body *')]\
.map(e=>{const r=e.getBoundingClientRect();return [e.tagName.toLowerCase(),r.x,r.y,r.width,r.height]})))";

fn page(line: &str) -> Option<serde_json::Value> {
    let parts: Vec<&str> = line.split_whitespace().collect();
    let [file, width, look, scale, out] = parts[..] else {
        return None;
    };
    let (width, scale): (f32, f32) = (width.parse().ok()?, scale.parse().ok()?);
    let html = std::fs::read_to_string(file).ok()?;
    // The script the server puts in front talks to a browser's frame.
    let html = match (html.find("<script>\"use strict\";(()=>{var k="), html.find("</script>")) {
        (Some(start), Some(end)) if start < end => format!("{}{}", &html[..start], &html[end + 9..]),
        _ => html,
    };
    let scheme = if look == "light" {
        ColorScheme::Light
    } else {
        ColorScheme::Dark
    };
    let physical = (width * scale) as u32;
    let start = Instant::now();
    let mut doc = ScriptDocument::from_html(
        &html,
        DocumentConfig {
            viewport: Some(Viewport::new(physical, (600.0 * scale) as u32, scale, scheme)),
            ..Default::default()
        },
    )
    .without_timer_thread();
    let parse = since(start);
    let at = Instant::now();
    doc.execute_scripts();
    let script = since(at);
    let at = Instant::now();
    doc.poll(None);
    doc.resolve_and_settle(Timestamp::ZERO, None);
    let layout = since(at);
    let height = doc.inner().root_element().final_layout().size.height;
    let tall = ((height * scale).ceil() as u32).clamp(1, 20_000);
    let at = Instant::now();
    let pixels = paint(&mut doc, physical, tall);
    let painted = since(at);
    let opened = since(start);
    let errors = doc.take_js_errors();
    doc.eval(BOXES);
    let boxes = doc.take_messages().pop().unwrap_or_default();

    let mut moves = Vec::new();
    for row in 0..12_u8 {
        for column in 0..8_u8 {
            let (x, y) = (
                width * (f32::from(column) + 0.5) / 8.0,
                height * (f32::from(row) + 0.5) / 12.0,
            );
            let at = Instant::now();
            doc.handle_ui_event(pointer(x, y));
            doc.poll(None);
            doc.resolve_and_settle(Timestamp::ZERO, None);
            moves.push(since(at));
        }
    }
    moves.sort_by(f64::total_cmp);
    let at = Instant::now();
    let _ = paint(&mut doc, physical, tall);
    let again = since(at);

    let picture = std::fs::File::create(out).ok()?;
    let mut encoder = png::Encoder::new(std::io::BufWriter::new(picture), physical, tall);
    encoder.set_color(png::ColorType::Rgba);
    encoder.set_depth(png::BitDepth::Eight);
    encoder.write_header().ok()?.write_image_data(&pixels).ok()?;
    std::fs::write(format!("{out}.json"), boxes).ok()?;
    Some(json!({
        "file": file, "bytes": html.len(), "height": height, "parse": parse, "script": script,
        "layout": layout, "paint": painted, "opened": opened, "again": again,
        "move": moves[moves.len() / 2], "worst": moves[moves.len() - 1], "errors": errors,
        "memory": memory(),
    }))
}

fn main() {
    for line in std::io::stdin().lock().lines().map_while(Result::ok) {
        let result = std::panic::catch_unwind(|| page(&line));
        let text = match result {
            Ok(Some(value)) => value.to_string(),
            Ok(None) => json!({ "file": line, "failed": "read" }).to_string(),
            Err(_) => json!({ "file": line, "failed": "panic" }).to_string(),
        };
        let _ = writeln!(std::io::stdout(), "{text}");
    }
}
