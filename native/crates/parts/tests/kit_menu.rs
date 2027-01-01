//! rune-kit's menu beside the one from here: both have the same box, rows and colours, so that
//! nobody sees which of the two a place uses.

use rune::{
    Align, App as Host, AppSpec, Color, Cx, El, ElementInfo, Env, Icon, Runtime, Side, col,
};
use rune_kit::{Kit, Menu, MenuItem, PaletteSeed};
use talia_native_parts::Paint;
use talia_native_parts::menu::{self, Row};
use talia_native_parts::popover::{self, At};

static DOT: Icon = Icon {
    name: "test-dot",
    view: 16.0,
    body: r#"<circle cx="8" cy="8" r="4" fill="currentColor"/>"#,
};

const SIZE: (f32, f32) = (800.0, 500.0);

struct Page {
    kit: Kit,
    ground: Color,
    words: Color,
}

fn paint(page: &Page) -> Paint<'_> {
    Paint {
        kit: &page.kit,
        ground: page.ground,
        raised: page.ground,
        words: page.words,
        muted: Color::srgb_u8(120, 120, 120),
        line: page.words.alpha(0.1),
        edge: page.words.alpha(0.1),
        hover: page.words.alpha(0.06),
        input: page.words,
        red: page.words,
        styled: false,
    }
}

fn view(page: &Page, _: &mut Cx<Page>) -> El {
    let paint = paint(page);
    let at = At {
        side: Side::Bottom,
        align: Align::Start,
        ..At::point(40.0, 40.0)
    };
    let rows = [
        menu::heading(paint, "Heading").key("ours-heading"),
        Row::new("Open it").build(paint).key("ours-plain"),
        Row::new("Copy it").icon(&DOT).build(paint).key("ours-icon"),
        menu::separator(paint).key("ours-line"),
        Row::new("Keep it").build(paint).key("ours-last"),
    ];
    let ours = menu::menu::<Page>(paint, at, 400.0, rows).key("ours-menu");
    let mut kit = page.kit.clone();
    let (menu, row) = menu::metrics(paint);
    kit.metrics.menu = Some(menu);
    kit.metrics.popup_row = Some(row);
    let mut layer = Vec::new();
    Menu::new("kits")
        .at(440.0, 40.0)
        .open(true)
        .modal(false)
        .group_label("Heading")
        .item(MenuItem::new("Open it").key("kits-plain"))
        .item(MenuItem::new("Copy it").icon(&DOT).key("kits-icon"))
        .separator_keyed("kits-line")
        .item(MenuItem::new("Keep it").key("kits-last"))
        .build_overlay(&kit, &mut layer);
    col()
        .w_full()
        .h_full()
        .child(popover::layer())
        .child(popover::float("floated", [ours]))
        .children(layer)
}

fn window(dark: bool) -> Runtime<Page> {
    let spec = AppSpec::new("menus", SIZE, || unreachable!(), view);
    let host = Host::new_with(spec, move || {
        let (words, ground) = match dark {
            true => (Color::WHITE, Color::BLACK),
            false => (Color::BLACK, Color::WHITE),
        };
        let seed = PaletteSeed {
            bg: ground,
            fg: words,
            accent: words,
        };
        Page {
            kit: Kit::from_palette(seed),
            ground,
            words,
        }
    });
    let mut runtime = host.headless_runtime(SIZE, Env::new(dark, 1.0));
    for _ in 0..90 {
        if !runtime.frame(1.0 / 60.0) && runtime.next_wake().is_none() {
            return runtime;
        }
    }
    panic!("it never comes to rest");
}

fn found(all: &[ElementInfo], key: &str) -> ElementInfo {
    let one = all.iter().find(|one| one.key.as_deref() == Some(key));
    one.unwrap_or_else(|| panic!("{key}")).clone()
}

/// The words and the sign in what has this key.
fn drawn(all: &[ElementInfo], key: &str) -> Vec<ElementInfo> {
    let around = format!("{}/", found(all, key).path);
    let inner = all.iter().filter(|one| one.path.starts_with(&around));
    let inner = inner.filter(|one| one.text.is_some() || one.text_color.is_some());
    inner.cloned().collect()
}

#[test]
fn a_menu_of_the_kit_is_drawn_as_one_from_here() {
    for dark in [false, true] {
        let all = window(dark).elements();
        let [ours, kits] = ["ours-menu", "kits-menu"].map(|key| found(&all, key));
        assert_eq!(ours.radius, kits.radius, "the corner");
        assert_eq!(ours.effective_fill, kits.effective_fill, "the ground");
        assert_eq!(ours.rect[2..], kits.rect[2..], "the size");
        let place = |one: &ElementInfo, menu: &ElementInfo| {
            let [x, y, wide, high] = one.rect;
            [x - menu.rect[0], y - menu.rect[1], wide, high]
        };
        for name in ["plain", "icon", "line", "last"] {
            let [our, kit] = ["ours", "kits"].map(|whose| format!("{whose}-{name}"));
            let (one, other) = (found(&all, &our), found(&all, &kit));
            assert_eq!(place(&one, &ours), place(&other, &kits), "{name}");
            assert_eq!(one.radius, other.radius, "{name}");
            let (one, other) = (drawn(&all, &our), drawn(&all, &kit));
            assert_eq!(one.len(), other.len(), "{name}");
            for (one, other) in one.iter().zip(&other) {
                let apart = place(one, &ours)[0] - place(other, &kits)[0];
                assert!(apart.abs() < 0.01, "{name}: {apart}");
            }
        }
    }
}
