//! The finish of buttons, surfaces and the message field: the setting "Style" (the web app's
//! `--lit-fill`, `--raised-fill`, `--pill-fill` and `--tray-fill` in `index.css`). "Standard" is the
//! app as it is drawn anyway; each other style moves the colours of the look it is worn with.
//!
//! A gradient is exact on what the app draws itself. The ready-made buttons take a fill and
//! shadows only, so theirs is shadows laid inside them.

use std::f32::consts::PI;

use rune::{Color, El, Shadow};
use rune_kit::Kit;
use talia_native_client::appearance::Style;

/// The height of the ready-made buttons, and of the gloss on anything taller: the web app's
/// `min(50%, 24px)`.
const BUTTON: f32 = 24.0;

/// What one kind of surface is drawn with.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Finish {
    /// From the top: the upper half from the first to the second, the lower from the third to the
    /// fourth. All four the same is a plain fill.
    pub stops: [Color; 4],
    /// A line all round, inside.
    pub rim: Option<Color>,
    /// A line along the top, inside.
    pub lip: Option<Color>,
    /// The drop shadow's blur and opacity; no shadow with no opacity.
    pub shadow: (f32, f32),
    /// What is written on it, where that is not what it would be anyway.
    pub ink: Option<Color>,
}

impl Finish {
    const fn of(stops: [Color; 4]) -> Self {
        Self {
            stops,
            rim: None,
            lip: None,
            shadow: (0.0, 0.0),
            ink: None,
        }
    }

    const fn flat(color: Color) -> Self {
        Self::of([color; 4])
    }

    /// From `top` to `bottom` without a step.
    fn soft(top: Color, bottom: Color) -> Self {
        let middle = halfway(top, bottom);
        Self::of([top, middle, middle, bottom])
    }

    fn rim(mut self, color: Color) -> Self {
        self.rim = Some(color);
        self
    }

    fn lip(mut self, color: Color) -> Self {
        self.lip = Some(color);
        self
    }

    fn shadow(mut self, blur: f32, opacity: f32) -> Self {
        self.shadow = (blur, opacity);
        self
    }

    fn ink(mut self, color: Color) -> Self {
        self.ink = Some(color);
        self
    }

    /// Whether the lower half starts with another colour than the upper one ends with.
    fn split(&self) -> bool {
        self.stops[1] != self.stops[2]
    }

    /// The one colour that stands for it where only one can be.
    pub fn middle(&self) -> Color {
        halfway(self.stops[1], self.stops[2])
    }

    /// The line and the drop shadow, as shadows, in the order of CSS: the first lies on top.
    fn edges(&self) -> Vec<Shadow> {
        // Not quite without blur: a kit can give its own color to a shadow without any.
        let inside = |y: f32, spread: f32, color: Color| Shadow {
            y,
            blur: 0.01,
            spread,
            color,
            inset: true,
            ..Shadow::default()
        };
        let mut edges = Vec::new();
        if let Some(rim) = self.rim {
            edges.push(inside(0.0, 1.0, rim));
        }
        if let Some(lip) = self.lip {
            edges.push(inside(1.0, 0.0, lip));
        }
        let (blur, opacity) = self.shadow;
        if opacity > 0.0 {
            edges.push(Shadow {
                y: 1.0,
                blur,
                color: Color::BLACK.alpha(opacity),
                ..Shadow::default()
            });
        }
        edges
    }

    /// The one shadow a surface of the app has: its line, or else what it casts.
    pub fn edge(&self) -> Shadow {
        self.edges().first().copied().unwrap_or_default()
    }

    /// `element`, `height` points high, drawn with this.
    pub fn paint(&self, element: El, height: f32) -> El {
        let [a, b, c, d] = self.stops;
        let element = element.fill(c);
        let element = if a == d && !self.split() {
            element
        } else {
            let half = (BUTTON / height).min(0.5);
            element.linear_gradient(PI, [(0.0, a), (half, b), (half, c), (1.0, d)])
        };
        self.edges().into_iter().fold(element, El::box_shadow)
    }

    /// The same for an element whose height only the layout knows.
    pub fn cover(&self, element: El) -> El {
        let [a, _, _, d] = self.stops;
        let element = if self.split() {
            // The gloss on the top 24 points, whatever is under it.
            element.fill(halfway(self.stops[2], d)).box_shadow(Shadow {
                y: BUTTON,
                blur: 0.01,
                color: halfway(a, self.stops[1]),
                inset: true,
                ..Shadow::default()
            })
        } else if a == d {
            element.fill(a)
        } else {
            element.fill(d).linear_gradient(PI, [(0.0, a), (1.0, d)])
        };
        self.edges().into_iter().fold(element, El::box_shadow)
    }

    /// The fill and the shadows of a ready-made button.
    fn button(&self, kit: &Kit) -> (Color, Vec<Shadow>) {
        let [a, b, c, d] = self.stops;
        let inside = |y: f32, blur: f32, color: Color| Shadow {
            y,
            blur,
            color,
            inset: true,
            ..Shadow::default()
        };
        let mut shadows = self.edges();
        // The drop shadow stays last: under the rest.
        let drop = (shadows.last().is_some_and(|one| !one.inset))
            .then(|| shadows.pop())
            .flatten();
        let fill = if self.split() {
            let upper = halfway(a, b);
            let lower = layer(kit, upper, halfway(c, d));
            // The kit's buttons take no gradient: the lower half is a shadow from below, whose
            // sides are pushed out so that only its edge along the middle shows.
            shadows.push(Shadow {
                spread: -2.0,
                ..inside(-BUTTON / 2.0 - 2.0, 3.0, lower)
            });
            upper
        } else if a == d {
            // The kit's own sheen over a solid button is covered: a flat style has none.
            shadows.push(inside(BUTTON / 2.0, 6.0, a));
            a
        } else {
            let middle = self.stops[1];
            shadows.push(inside(BUTTON / 2.0, 14.0, layer(kit, middle, a)));
            shadows.push(inside(-BUTTON / 2.0, 14.0, layer(kit, middle, d)));
            middle
        };
        shadows.extend(drop);
        (fill, shadows)
    }
}

/// The finishes of one style in one look.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Finishes {
    /// The button that does the thing.
    pub lit: Finish,
    /// The other buttons.
    pub raised: Finish,
    /// Panels, cards.
    pub card: Finish,
    /// The cards of the settings.
    pub settings: Finish,
    /// The message field.
    pub composer: Finish,
    /// The send button.
    pub pill: Finish,
    /// Under the message field.
    pub tray: Color,
    /// Menus and dialogs.
    pub popover: Finish,
    /// The sidebar's open row.
    pub open: Finish,
    /// What a person said.
    pub bubble: Finish,
}

/// The colours a style is made from.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Ground {
    pub dark: bool,
    pub background: Color,
    pub primary: Color,
    pub words: Color,
    /// The accent the blue gloss follows, and whether it is a theme's own.
    pub ring: Color,
    pub themed: bool,
    /// The theme "T3 Code Classic", whose button that does the thing is lit its own way.
    pub classic: bool,
}

/// `None` for "Standard", which changes nothing.
pub(crate) fn finishes(style: Style, ground: Ground) -> Option<Finishes> {
    match style {
        Style::Standard => None,
        Style::Flat => Some(flat(ground)),
        Style::Soft => Some(soft(ground)),
        Style::Gloss => Some(gloss(ground)),
        Style::AccentGloss => Some(accent(ground)),
        Style::Outline => Some(outline(ground)),
    }
}

fn flat(g: Ground) -> Finishes {
    let (p, b) = (g.primary, g.background);
    let (primary, high, middle, banner, pill) = if g.dark {
        let high = at_least(shift(b, 0.073), 0.268_734);
        let (middle, banner) = (shift(b, 0.026), shift(b, 0.048));
        (shift(p, -0.012), high, middle, banner, shift(b, -0.037))
    } else {
        let (high, middle, banner) = (shift(b, 0.03), shift(b, 0.015), shift(b, -0.015));
        (shift(p, 0.018), high, middle, banner, shift(b, -0.021))
    };
    let raised = Finish::flat(high);
    let line = g.words.alpha(0.1);
    Finishes {
        lit: Finish::flat(primary),
        raised,
        card: Finish::flat(middle).rim(line),
        settings: Finish::flat(banner).rim(line),
        composer: raised,
        pill: Finish::flat(pill),
        tray: middle,
        popover: raised.rim(line),
        open: Finish::flat(g.words.alpha(0.12)),
        bubble: raised,
    }
}

fn soft(g: Ground) -> Finishes {
    let (p, b) = (g.primary, g.background);
    let (lit, raised, pill, tray, shadow) = if g.dark {
        let s = at_least(b, 0.195_734);
        (
            Finish::soft(shift(p, 0.021), shift(p, -0.07)),
            Finish::soft(shift(s, 0.105), shift(s, 0.052)),
            Finish::soft(shift(s, 0.073), shift(s, -0.032)),
            shift(s, 0.026),
            0.349,
        )
    } else {
        (
            Finish::soft(lch(p, 0.125, 0.35, 0.0), shift(p, 0.023)),
            Finish::soft(shift(b, 0.03), b),
            Finish::soft(shift(b, 0.03), shift(b, -0.027)),
            shift(b, 0.015),
            0.071,
        )
    };
    let raised = raised.shadow(2.0, shadow);
    let lit = if g.classic {
        Finish::soft(p, darkened(p, 0.9))
    } else {
        lit
    };
    Finishes {
        lit: lit.shadow(2.0, shadow),
        raised,
        card: raised,
        settings: raised,
        composer: raised,
        pill: pill.shadow(2.0, shadow),
        tray,
        popover: Finish::flat(raised.middle()).shadow(2.0, shadow),
        open: raised,
        bubble: Finish::of(raised.stops),
    }
}

fn gloss(g: Ground) -> Finishes {
    let (p, b) = (g.primary, g.background);
    let capped = |by: f32, most: f32| {
        let [l, ..] = p.to_oklab();
        lch(p, (l + by).min(most) - l, 0.8, 0.0)
    };
    let (lit, raised, pill, tray, shadow, pill_shadow) = if g.dark {
        let s = at_least(b, 0.195_734);
        (
            Finish::of([
                shift(p, 0.045),
                shift(p, 0.006),
                shift(p, -0.085),
                shift(p, -0.024),
            ]),
            Finish::of([
                lch(s, 0.153, 0.35, 0.0),
                shift(s, 0.105),
                shift(s, 0.031),
                shift(s, 0.073),
            ]),
            Finish::of([
                shift(s, 0.089),
                shift(s, 0.022),
                shift(s, -0.081),
                shift(s, -0.037),
            ]),
            shift(s, 0.027),
            0.4,
            0.6,
        )
    } else {
        (
            Finish::of([
                capped(0.168, 0.6),
                capped(0.125, 0.56),
                shift(p, 0.023),
                shift(p, 0.092),
            ]),
            Finish::of([shift(b, 0.03), b, shift(b, -0.042), shift(b, -0.018)]),
            Finish::of([
                shift(b, 0.03),
                shift(b, -0.009),
                shift(b, -0.06),
                shift(b, -0.039),
            ]),
            shift(b, 0.015),
            0.082,
            0.122,
        )
    };
    let raised = raised.shadow(2.0, shadow);
    // The web app keeps the Standard fill of the message field in the two glosses.
    let field = if g.dark {
        shift(at_least(b, 0.195_734), 0.05)
    } else {
        shift(b, 0.022)
    };
    // The split is the controls' alone: cards, menus and dialogs fall smoothly.
    let (top, bottom) = if g.dark {
        let s = at_least(b, 0.195_734);
        (shift(s, 0.065), shift(s, 0.04))
    } else {
        (shift(b, 0.03), b)
    };
    let card = Finish::soft(top, bottom).shadow(2.0, shadow);
    let lit = if g.classic {
        Finish::of([p, darkened(p, 0.92), darkened(p, 0.84), darkened(p, 0.95)])
    } else {
        lit
    };
    // A row of two lines takes the split's smooth twin, which would otherwise run between them.
    let [first, .., last] = raised.stops;
    let open = Finish::soft(first, last).shadow(2.0, shadow);
    Finishes {
        lit: lit.shadow(2.0, shadow),
        raised,
        card,
        settings: card,
        composer: Finish::flat(field).shadow(2.0, shadow),
        pill: pill.shadow(3.0, pill_shadow),
        tray,
        popover: Finish::flat(card.middle()).shadow(2.0, shadow),
        open,
        bubble: Finish::of(card.stops),
    }
}

/// The gloss with the accent where the primary colour and the send button are.
fn accent(g: Ground) -> Finishes {
    // The web app's jelly leans blue, so a theme's own accent is turned back by as much.
    let hue = if g.themed { 16.0 } else { 0.0 };
    let [l, ..] = g.ring.to_oklab();
    let ring = lch(g.ring, l.min(0.55) - l, 1.0, hue);
    let jelly = |stops: [(f32, f32, f32); 4]| {
        Finish::of(stops.map(|(by, chroma, turn)| lch(ring, by, chroma, turn))).ink(Color::WHITE)
    };
    let gloss = gloss(g);
    let (shadow, pill_shadow) = if g.dark { (0.4, 0.502) } else { (0.082, 0.102) };
    Finishes {
        lit: jelly([
            (0.01, 0.562, -20.792),
            (-0.04, 1.005, -17.959),
            (-0.13, 1.257, -13.96),
            (-0.07, 1.124, -16.183),
        ])
        .shadow(2.0, shadow),
        pill: jelly([
            (-0.01, 0.852, -19.055),
            (-0.07, 1.218, -15.644),
            (-0.18, 1.354, -11.766),
            (-0.11, 1.295, -13.81),
        ])
        .shadow(3.0, pill_shadow),
        ..gloss
    }
}

fn outline(g: Ground) -> Finishes {
    let (p, b) = (g.primary, g.background);
    let line = |share: f32| g.words.alpha(share);
    let (lit, fill, pill, tray, control, container, pill_line) = if g.dark {
        let s = at_least(b, 0.195_734);
        (
            Finish::flat(shift(p, -0.006)).lip(shift(p, 0.045)),
            shift(s, 0.065),
            shift(s, -0.032),
            shift(s, 0.026),
            0.1,
            0.07,
            0.21,
        )
    } else {
        (
            Finish::flat(shift(p, 0.009)).lip(lch(p, 0.832, 0.35, 0.0).alpha(0.35)),
            shift(b, 0.03),
            shift(b, -0.018),
            shift(b, 0.015),
            0.12,
            0.08,
            0.12,
        )
    };
    let raised = Finish::flat(fill).rim(line(control));
    let card = Finish::flat(tray).rim(line(container));
    Finishes {
        lit,
        raised,
        card,
        settings: card,
        composer: raised,
        pill: Finish::flat(pill).rim(line(pill_line)),
        tray,
        popover: Finish::flat(fill).rim(line(control)),
        open: Finish::flat(g.words.alpha(0.12)),
        bubble: Finish::flat(fill),
    }
}

/// Puts a style on the ready-made components: buttons, menus and dialogs.
pub(crate) fn dress(kit: &mut Kit, finishes: &Finishes) {
    // Fields stand where they stood: they take the neutral button's shadows when told nothing.
    let field = kit.elevation.input().to_vec();
    kit.elevation = kit.elevation.clone().with_input(field);
    let (fill, shadows) = finishes.raised.button(kit);
    kit.c.bg_button_neutral = fill;
    kit.elevation.button_neutral = shadows;
    let (fill, shadows) = finishes.lit.button(kit);
    kit.c.bg_contrast = fill;
    kit.c.bg_icon_button_contrast = fill;
    kit.elevation.button_contrast = shadows;
    if let Some(ink) = finishes.lit.ink {
        kit.c.text_contrast = ink;
        kit.c.submit_fg = ink;
        kit.c.submit_icon = ink;
    }
    let popover = finishes.popover.middle();
    kit.c.surface_raised = popover;
    kit.c.surface_raised_base = popover;
    kit.c.layer_01 = popover;
    let edges = finishes.popover.edges();
    kit.elevation.md = edges.clone();
    kit.elevation.floating = edges.clone();
    kit.elevation.overlay = edges;
}

/// The colour `share` of the way through: the middle of two.
fn halfway(one: Color, other: Color) -> Color {
    let (a, b) = (one.to_oklab(), other.to_oklab());
    Color::from_oklab_mapped(std::array::from_fn(|i| f32::midpoint(a[i], b[i])))
}

/// `color` with its OKLCH lightness raised `by`, its chroma scaled and its hue turned by degrees.
fn lch(color: Color, by: f32, chroma: f32, turn: f32) -> Color {
    let [l, a, b, alpha] = color.to_oklab();
    let (sin, cos) = turn.to_radians().sin_cos();
    Color::from_oklab_mapped([
        (l + by).clamp(0.0, 1.0),
        (a * cos - b * sin) * chroma,
        (a * sin + b * cos) * chroma,
        alpha,
    ])
}

fn shift(color: Color, by: f32) -> Color {
    lch(color, by, 1.0, 0.0)
}

/// `color` with `share` of itself left in a mix with black.
fn darkened(color: Color, share: f32) -> Color {
    // CSS mixes in sRGB: in OKLab that is about this much of every part.
    let left = share.powf(0.73);
    let [l, ..] = color.to_oklab();
    lch(color, l * (left - 1.0), left, 0.0)
}

/// `color`, no darker than the OKLCH lightness `least`.
fn at_least(color: Color, least: f32) -> Color {
    let [l, ..] = color.to_oklab();
    shift(color, (least - l).max(0.0))
}

/// What to lay over `under` to have `wanted`: black or white as thin as will do for greys, so that
/// the light under the pointer still shows through.
fn layer(kit: &Kit, under: Color, wanted: Color) -> Color {
    let [_, a, b, _] = wanted.to_oklab();
    if a.hypot(b) > 0.03 {
        return wanted.alpha(0.9);
    }
    // In sRGB, where CSS blends.
    let value = |color: Color| {
        let y = color.luminance().max(0.0);
        if y <= 0.003_130_8 {
            12.92 * y
        } else {
            1.055 * y.powf(1.0 / 2.4) - 0.055
        }
    };
    let (from, to) = (value(under), value(wanted));
    let over = if to > from {
        Color::WHITE.alpha(((to - from) / (1.0 - from).max(0.001)).min(1.0))
    } else {
        Color::BLACK.alpha((1.0 - to / from.max(0.001)).clamp(0.0, 1.0))
    };
    kit.on(over, under)
}
