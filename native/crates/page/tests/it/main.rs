//! Pages as this crate shows them.

mod acts;
mod book;
mod places;
mod refused;

use std::sync::Arc;
use std::time::Duration;

use rune_text_fonts::fonts::default_fonts::native_inter_bytes;
use talia_native_page::{Engine, Fonts, Look, Page, Size, Unsupported};

const LAMPS: &str = include_str!("../pages/lamp-hours.html");

/// The letters the expectations were made with, whatever the machine has.
fn fonts() -> Fonts {
    Fonts::only((0..3).map(|weight| Arc::clone(native_inter_bytes(weight))))
}

fn look() -> Look {
    Look {
        dark: true,
        variables: "--font-sans:Inter;--font-mono:Inter".to_owned(),
    }
}

/// A page that is shown as a browser shows it, or what it lacks.
fn open(html: &str, width: f32) -> Result<Page, Unsupported> {
    let page = open_anyway(html, width)?;
    match page.lacks() {
        Some(why) => Err(why.clone()),
        None => Ok(page),
    }
}

fn open_anyway(html: &str, width: f32) -> Result<Page, Unsupported> {
    let size = Size { width, scale: 2.0 };
    let mut engine = Engine::default();
    Page::open(html, &look(), &fonts(), &mut engine, size, Duration::ZERO)
}

/// A page with this in its body.
fn page(body: &str) -> Page {
    let style = "body{margin:8px;font:14px/1.5 Inter}";
    let html = format!(
        "<!doctype html><html><head><style>{style}</style></head><body>{body}</body></html>"
    );
    open(&html, 400.0).expect("it is shown")
}

fn words(page: &mut Page, id: &str) -> String {
    page.text(id).expect("it is there")
}

/// Where the first element of this kind is.
fn place(page: &mut Page, tag: &str) -> [f64; 4] {
    let places = page.places();
    let found = places.iter().find(|(name, _)| name == tag);
    found.map(|(_, place)| *place).expect("it is there")
}
