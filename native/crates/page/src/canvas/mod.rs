//! `<canvas>` with `getContext("2d")`. `canvas.js` has the objects scripts see and remembers what
//! they set; here is what they draw. Coordinates are taken into the canvas's own pixels as they
//! come, and drawing is only recorded until somebody looks: the page, or a script.

mod path;
mod pixels;
mod style;
mod text;

use std::cell::RefCell;
use std::collections::{HashMap, VecDeque};
use std::rc::Rc;
use std::sync::Arc;

use anyrender::filters::{Filter, FilterEffect};
use anyrender::{AntiAliasing, GlyphPixelSnap, Paint, PaintScene, Scene};
use blitz_dom::node::{ImageData as NodeImage, RasterImageData, SpecialElementData};
use blitz_dom::{BaseDocument, ElementData, FontContext, NodeId, local_name};
use blitz_traits::events::BlitzPointerId;
use blitz_vibey_script::{HostValue, ScriptHost};
use kurbo::{Affine, BezPath, Point, Rect, Shape as _, Vec2};
use peniko::{BlendMode, Color, Compose, Fill, Mix};

use crate::Painter;
use path::{closed, within_reach};
use pixels::Picture;
use style::{Align, Ink, Pattern, State};
use text::Lines;

/// The longest side a canvas may have, in its pixels.
const LONGEST: f64 = 16_384.0;
/// How many pixels one canvas and all of them may have.
const MOST: usize = 32 << 20;
const MOST_IN_ALL: usize = 64 << 20;
const MOST_SAVED: usize = 100_000;
/// How much is drawn at once at the latest, and with pictures of how many pixels.
const MOST_COMMANDS: usize = 2_000;
const MOST_WAITING: usize = 16 << 20;
/// Patterns are not told when a script lets go of them, so only those used last are kept.
const MOST_PATTERNS: usize = 256;

/// Larger than any drawing.
const EVERYWHERE: Rect = Rect::new(-100_000.0, -100_000.0, 100_000.0, 100_000.0);

/// What a function of a context is given.
struct Given<'a>(&'a [HostValue]);

impl Given<'_> {
    fn number(&self, at: usize) -> f64 {
        match self.0.get(at) {
            Some(HostValue::Number(number)) => *number,
            Some(HostValue::Bool(is_true)) => f64::from(u8::from(*is_true)),
            Some(HostValue::Text(text)) => text.trim().parse().unwrap_or(f64::NAN),
            _ => f64::NAN,
        }
    }

    /// That many numbers from there on. None if one is missing or endless: then nothing happens.
    fn numbers<const N: usize>(&self, at: usize) -> Option<[f64; N]> {
        let numbers = std::array::from_fn(|place| self.number(at + place));
        numbers
            .iter()
            .all(|number| number.is_finite())
            .then_some(numbers)
    }

    fn text(&self, at: usize) -> String {
        match self.0.get(at) {
            Some(HostValue::Text(text)) => text.clone(),
            Some(HostValue::Number(number)) => number.to_string(),
            Some(HostValue::Bool(is_true)) => is_true.to_string(),
            _ => String::new(),
        }
    }

    fn is_true(&self, at: usize) -> bool {
        matches!(self.0.get(at), Some(HostValue::Bool(true)))
    }

    fn list(&self, at: usize) -> &[f64] {
        match self.0.get(at) {
            Some(HostValue::Numbers(numbers)) => numbers,
            _ => &[],
        }
    }

    fn rule(&self, at: usize) -> Fill {
        match self.0.get(at) {
            Some(HostValue::Text(rule)) if rule == "evenodd" => Fill::EvenOdd,
            _ => Fill::NonZero,
        }
    }
}

/// One canvas.
struct Canvas {
    /// Its element, if it has one.
    node: Option<NodeId>,
    width: u32,
    height: u32,
    /// Black instead of transparent where nothing is drawn (`getContext("2d", {alpha: false})`).
    is_opaque: bool,
    /// What is painted on it; None while it is empty.
    picture: Option<Picture>,
    /// What was drawn since.
    scene: Scene,
    commands: usize,
    /// The pixels of the pictures in `scene`.
    waiting: usize,
    /// The clips that are open in `scene`.
    clips: usize,
    state: State,
    saved: Vec<State>,
    /// In the canvas's pixels
    path: BezPath,
    /// The paths and transforms that wait while a `Path2D` is walked along.
    outer: Vec<(BezPath, Affine)>,
    /// Something was drawn that its element does not show yet.
    is_changed: bool,
    /// When it was last drawn on or looked at.
    used: u64,
    /// What was painted on it had to go to make room.
    is_lost: bool,
}

impl Canvas {
    fn new(node: Option<NodeId>, (width, height): (u32, u32), is_opaque: bool) -> Self {
        let mut canvas = Self {
            node,
            width,
            height,
            is_opaque,
            picture: None,
            scene: Scene::new(),
            commands: 0,
            waiting: 0,
            clips: 0,
            state: State::default(),
            saved: Vec::new(),
            path: BezPath::new(),
            outer: Vec::new(),
            is_changed: true,
            used: 0,
            is_lost: false,
        };
        canvas.clear();
        canvas
    }

    fn bounds(&self) -> Rect {
        Rect::new(0.0, 0.0, f64::from(self.width), f64::from(self.height))
    }

    /// Whether it is in the page, where a person may see it.
    fn is_shown(&self, doc: &BaseDocument) -> bool {
        let node = self.node.and_then(|node| doc.get_node(node));
        node.is_some_and(|node| node.flags.is_in_document())
    }

    fn element<'a>(&self, doc: &'a mut BaseDocument) -> Option<&'a mut ElementData> {
        doc.get_node_mut(self.node?)?.element_data_mut()
    }

    fn close_clips(&mut self) {
        for _ in 0..std::mem::take(&mut self.clips) {
            self.scene.pop_layer();
        }
    }

    /// Empties it, as before anything was drawn.
    fn clear(&mut self) {
        self.picture = None;
        self.is_lost = false;
        self.scene = Scene::new();
        self.commands = 0;
        self.waiting = 0;
        self.clips = 0;
        self.is_changed = true;
        if self.is_opaque {
            let (rule, still, all) = (Fill::NonZero, Affine::IDENTITY, self.bounds());
            self.scene
                .fill(rule, still, Color::BLACK, None, &all, AntiAliasing::Enabled);
            self.commands = 1;
        }
    }

    /// Paints with the state's clips. `bounds` holds all that `draw` paints.
    fn mix(&mut self, blend: BlendMode, bounds: Rect, draw: impl FnOnce(&mut Scene, &State)) {
        self.is_changed = true;
        self.commands += 1;
        let (still, all) = (Affine::IDENTITY, self.bounds());
        if blend == BlendMode::default() {
            if self.clips == 0 {
                for (clip, rule) in self.state.clips.iter() {
                    self.scene.push_clip_layer(*rule, still, &**clip);
                    self.clips += 1;
                }
            }
            draw(&mut self.scene, &self.state);
            return;
        }
        // Some ways of mixing change what is beside the drawing too, up to the edge of the first
        // clip. An open clip would hide from it what is there already.
        self.close_clips();
        let mut clips = self.state.clips.iter();
        let reach = if style::is_local(blend) {
            bounds.inflate(1.0, 1.0).expand().intersect(all)
        } else {
            all
        };
        let everything = (Rc::new(reach.to_path(0.1)), Fill::NonZero);
        let (edge, rule) = clips.next().unwrap_or(&everything);
        self.scene
            .push_layer(*rule, blend, 1.0, still, &**edge, None, None);
        let inner = clips.len();
        for (clip, rule) in clips {
            self.scene.push_clip_layer(*rule, still, &**clip);
        }
        draw(&mut self.scene, &self.state);
        for _ in 0..=inner {
            self.scene.pop_layer();
        }
    }

    /// Draws with the state's shadow and way of mixing. `bounds` holds all that `draw` paints.
    fn draw(&mut self, bounds: Rect, draw: impl FnOnce(&mut Scene, &State)) {
        if !self.state.is_usable() {
            return;
        }
        let blend = self.state.blend;
        let Some((offset, blur, color)) = self.state.shadow() else {
            self.mix(blend, bounds, draw);
            return;
        };
        let edge = f64::from(blur) * 1.5 + 2.0;
        let shade = (bounds + offset).inflate(edge, edge);
        let is_seen = shade.overlaps(self.bounds());
        self.mix(blend, bounds.union(shade), |scene, state| {
            let mut drawn = Scene::new();
            draw(&mut drawn, state);
            if is_seen {
                // The painter's own shadow filter keeps all that lies between a thing and its
                // shadow, and scripts put them ten thousand pixels apart to have only the shadow.
                let filter = Filter::single(FilterEffect::blur(blur / 2.0), EVERYWHERE);
                let filter = (blur > 0.0).then(|| Arc::new(filter));
                let (rule, still) = (Fill::NonZero, Affine::IDENTITY);
                let (over, alpha) = (BlendMode::default(), color.components[3]);
                let inside = BlendMode::new(Mix::Normal, Compose::SrcIn);
                scene.push_layer(rule, over, alpha, still, &shade, filter, None);
                drawn.replay(scene, Affine::translate(offset));
                scene.push_layer(rule, inside, 1.0, still, &shade, None, None);
                let color = color.with_alpha(1.0);
                scene.fill(rule, still, color, None, &shade, AntiAliasing::Enabled);
                scene.pop_layer();
                scene.pop_layer();
            }
            scene.append_scene(drawn, Affine::IDENTITY);
        });
    }

    /// Draws a path of the canvas's pixels in the fill's colours.
    fn fill(&mut self, path: &BezPath, rule: Fill) {
        let path = &*within_reach(path, true);
        let bounds = path.bounding_box();
        self.draw(bounds, |scene, state| {
            if let Some((paint, own)) = state.fill.paint(state.alpha, state.transform) {
                let place = Some(state.transform * own);
                scene.fill(
                    rule,
                    Affine::IDENTITY,
                    &paint,
                    place,
                    path,
                    AntiAliasing::Enabled,
                );
            }
        });
    }

    /// Draws along a path of the canvas's pixels.
    fn stroke(&mut self, path: &BezPath) {
        let transform = self.state.transform;
        if !self.state.is_usable() || path::is_point(path) {
            return;
        }
        let path = transform.inverse() * within_reach(path, false).into_owned();
        let style = self.state.stroke_style(path::length(&path));
        let reach = style.width * style.miter_limit.max(1.5);
        let bounds = path.bounding_box().inflate(reach, reach);
        self.draw(transform.transform_rect_bbox(bounds), |scene, state| {
            if let Some((paint, own)) = state.stroke.paint(state.alpha, state.transform) {
                scene.stroke(
                    &style,
                    transform,
                    &paint,
                    Some(own),
                    &path,
                    AntiAliasing::Enabled,
                );
            }
        });
    }

    /// Makes a rectangle empty.
    fn erase(&mut self, rect: Rect) {
        if !self.state.is_usable() {
            return;
        }
        let path = path::of_rect(self.state.transform, rect);
        let bounds = path.bounding_box();
        let is_all = self.state.is_upright() && bounds.union(self.bounds()) == bounds;
        if is_all && self.state.clips.is_empty() {
            self.clear();
            return;
        }
        let erased = if self.is_opaque {
            BlendMode::default()
        } else {
            BlendMode::new(Mix::Normal, Compose::DestOut)
        };
        self.mix(erased, bounds, |scene, _| {
            let (rule, still) = (Fill::NonZero, Affine::IDENTITY);
            scene.fill(
                rule,
                still,
                Color::BLACK,
                None,
                &path,
                AntiAliasing::Enabled,
            );
        });
    }

    /// Paints what was drawn since the last time. One that has no pixels yet gets none when there
    /// is no room for them.
    fn settle(&mut self, painter: &mut Painter, has_room: bool) {
        if self.commands == 0 {
            return;
        }
        if !has_room && self.picture.is_none() {
            self.clear();
            return;
        }
        self.close_clips();
        self.commands = 0;
        self.waiting = 0;
        let scene = std::mem::replace(&mut self.scene, Scene::new());
        let (width, height) = (self.width, self.height);
        if width == 0 || height == 0 {
            return;
        }
        let before = self.picture.take();
        let mut painted = Vec::new();
        painter.paint(width, height, &mut painted, |to| {
            if let Some(before) = &before {
                before.draw_as_it_is(to);
            }
            scene.replay(to, Affine::IDENTITY);
        });
        self.picture = Some(Picture::premultiplied(width, height, painted));
    }

    /// Where the text goes for its line to be at (x, y).
    fn text_origin(&self, line: &text::Line, width: f64, x: f64, y: f64) -> Point {
        let x = match self.state.align() {
            Align::Left => x,
            Align::Center => x - width / 2.0,
            Align::Right => x - width,
        };
        Point::new(x, y + line.baseline(self.state.baseline))
    }
}

/// All canvases of a page.
#[derive(Default)]
struct Canvases {
    all: HashMap<u32, Canvas>,
    /// By element
    ids: HashMap<NodeId, u32>,
    patterns: VecDeque<Pattern>,
    next: u32,
    now: u64,
    fonts: Option<FontContext>,
    lines: Lines,
    painter: Painter,
    /// What a page wants of a canvas that this does not have.
    needs: Option<String>,
    /// There is no room for the pixels of another canvas.
    is_full: bool,
}

type Answer = Result<HostValue, String>;

impl Canvases {
    /// The size its element's attributes give it.
    fn told_size(doc: &BaseDocument, node: NodeId) -> (f64, f64) {
        let element = doc.get_node(node).and_then(|node| node.element_data());
        let side = |name, usual: f64| {
            let text = element
                .and_then(|element| element.attr(name))
                .unwrap_or_default()
                .trim();
            let end = text
                .find(|c: char| !c.is_ascii_digit())
                .unwrap_or(text.len());
            text[..end].parse().unwrap_or(usual)
        };
        (
            side(local_name!("width"), 300.0),
            side(local_name!("height"), 150.0),
        )
    }

    /// The sides in whole pixels, or none if that is too large a canvas.
    fn fitted(&mut self, width: f64, height: f64) -> (u32, u32) {
        let (width, height) = (width.max(0.0).floor(), height.max(0.0).floor());
        if width > LONGEST || height > LONGEST || width * height > MOST as f64 {
            let what = || format!("a canvas of {width} by {height} pixels");
            self.needs.get_or_insert_with(what);
            return (0, 0);
        }
        (width as u32, height as u32)
    }

    fn create(&mut self, node: Option<NodeId>, sides: (f64, f64), is_opaque: bool) -> u32 {
        let sides = self.fitted(sides.0, sides.1);
        self.next += 1;
        let mut canvas = Canvas::new(node, sides, is_opaque);
        canvas.used = self.now;
        self.all.insert(self.next, canvas);
        if let Some(node) = node {
            self.ids.insert(node, self.next);
        }
        self.next
    }

    fn resize(&mut self, id: u32, width: f64, height: f64) {
        let sides = self.fitted(width, height);
        if let Some(canvas) = self.all.get_mut(&id) {
            let new = Canvas::new(canvas.node, sides, canvas.is_opaque);
            *canvas = Canvas {
                used: canvas.used,
                ..new
            };
        }
    }

    /// Lets go of what was drawn on canvases that are not in the page, the longest unused first,
    /// when all together have too many pixels. Scripts do not say which of them they are done with.
    fn make_room(&mut self, doc: &mut BaseDocument) {
        let size = |canvas: &Canvas| canvas.width as usize * canvas.height as usize;
        let mut held: usize = self
            .all
            .values()
            .filter(|one| one.picture.is_some())
            .map(size)
            .sum();
        self.is_full = false;
        while held > MOST_IN_ALL {
            let loose = self
                .all
                .values_mut()
                .filter(|one| one.picture.is_some() && one.used != self.now && !one.is_shown(doc));
            let Some(oldest) = loose.min_by_key(|one| one.used) else {
                self.is_full = true;
                self.needs
                    .get_or_insert_with(|| "more canvas than there is room for".to_owned());
                return;
            };
            held -= size(oldest);
            oldest.clear();
            oldest.is_lost = true;
            if let Some(element) = oldest.element(doc) {
                element.special_data = SpecialElementData::None;
            }
        }
    }

    /// What is on a canvas now.
    fn picture(&mut self, doc: &mut BaseDocument, id: u32) -> Option<Picture> {
        let canvas = self.all.get_mut(&id)?;
        canvas.used = self.now;
        if canvas.is_lost {
            self.needs
                .get_or_insert_with(|| "more canvas than there is room for".to_owned());
        }
        canvas.settle(&mut self.painter, !self.is_full);
        let picture = canvas.picture.clone();
        self.make_room(doc);
        picture
    }

    /// The picture that an `<img>`, a canvas or an `ImageBitmap` is.
    fn source(&mut self, doc: &mut BaseDocument, source: Option<&HostValue>) -> Option<Picture> {
        match source? {
            HostValue::Number(id) => self.picture(doc, *id as u32),
            HostValue::Node(node) => {
                if let Some(id) = self.ids.get(node) {
                    return self.picture(doc, *id);
                }
                doc.handle_messages();
                Picture::of_element(doc, *node, &mut self.painter)
            }
            _ => None,
        }
    }

    fn draw_image(&mut self, doc: &mut BaseDocument, id: u32, given: &Given<'_>) {
        let Some(picture) = self.source(doc, given.0.get(1)) else {
            return;
        };
        let (width, height) = (f64::from(picture.width), f64::from(picture.height));
        let whole = [0.0, 0.0, width, height];
        let (from, to) = match given.0.len() {
            0..6 => {
                let Some([x, y]) = given.numbers(2) else {
                    return;
                };
                (whole, [x, y, width, height])
            }
            6..10 => {
                let Some(to) = given.numbers::<4>(2) else {
                    return;
                };
                (whole, to)
            }
            _ => {
                let Some([sx, sy, sw, sh, x, y, w, h]) = given.numbers(2) else {
                    return;
                };
                ([sx, sy, sw, sh], [x, y, w, h])
            }
        };
        let rect = |[x, y, w, h]: [f64; 4]| Rect::new(x, y, x + w, y + h).abs();
        let (from, to) = (rect(from), rect(to));
        if from.is_zero_area() || to.is_zero_area() {
            return;
        }
        let scale = Vec2::new(to.width() / from.width(), to.height() / from.height());
        // What is asked for past the picture's edge is empty.
        let inside = from.intersect(rect(whole));
        if inside.is_zero_area() {
            return;
        }
        let place = Affine::translate(to.origin().to_vec2())
            * Affine::scale_non_uniform(scale.x, scale.y)
            * Affine::translate(-from.origin().to_vec2());
        let to = place.transform_rect_bbox(inside);
        let (part, left_top) = picture.part(inside);
        let place = place * Affine::translate(left_top);
        let Some(canvas) = self.all.get_mut(&id) else {
            return;
        };
        canvas.waiting += part.size();
        let transform = canvas.state.transform;
        let bounds = transform.transform_rect_bbox(to);
        canvas.draw(bounds, |scene, state| {
            let at = transform * place;
            let brush = part.brush(state.alpha, state.is_smooth && !pixels::is_exact(at));
            let edges = AntiAliasing::Enabled;
            scene.fill(
                Fill::NonZero,
                transform,
                &Paint::Image(brush),
                Some(place),
                &to,
                edges,
            );
        });
    }

    fn draw_text(&mut self, id: u32, given: &Given<'_>, is_outline: bool) {
        let Some([x, y]) = given.numbers(2) else {
            return;
        };
        let most = given.number(4);
        if given.0.len() > 4 && !(most.is_finite() && most > 0.0) {
            return;
        }
        let text = given.text(1);
        let (Some(canvas), Some(fonts)) = (self.all.get_mut(&id), &mut self.fonts) else {
            return;
        };
        let line = self.lines.line(fonts, &canvas.state.font, &text);
        let squeeze = if most < line.width {
            most / line.width
        } else {
            1.0
        };
        let origin = canvas.text_origin(&line, line.width * squeeze, x, y);
        // The place is in the letters' own positions, so that a gradient stays where it is.
        let squeezed = Affine::new([squeeze, 0.0, 0.0, 1.0, origin.x, 0.0]);
        let transform = canvas.state.transform * squeezed;
        if !canvas.state.is_usable() {
            return;
        }
        // No letter's outline is longer than so many times its size.
        let letters: usize = line.runs.iter().map(|run| run.glyphs.len()).sum();
        let style = canvas.state.stroke_style(line.size * 20.0 * letters as f64);
        let edge = if is_outline { style.width * 2.0 } else { 0.0 } + line.size;
        let bounds = line.ink.union(Rect::new(0.0, 0.0, line.width, 0.0));
        let bounds = (bounds + Vec2::new(0.0, origin.y)).inflate(edge, edge);
        canvas.draw(transform.transform_rect_bbox(bounds), |scene, state| {
            let ink = if is_outline {
                &state.stroke
            } else {
                &state.fill
            };
            let Some((paint, own)) = ink.paint(state.alpha, state.transform) else {
                return;
            };
            let is_plain = matches!(paint, Paint::Solid(_));
            let reach = transform.transform_rect_bbox(bounds);
            let (rule, still) = (Fill::NonZero, Affine::IDENTITY);
            let letters = |scene: &mut Scene, paint: &Paint| {
                for run in &line.runs {
                    let glyphs = run.glyphs.iter().map(|glyph| anyrender::Glyph {
                        y: glyph.y + origin.y as f32,
                        ..*glyph
                    });
                    let style = if is_outline {
                        peniko::StyleRef::Stroke(&style)
                    } else {
                        peniko::StyleRef::Fill(rule)
                    };
                    scene.draw_glyphs(
                        &run.font,
                        run.size,
                        GlyphPixelSnap::Baseline,
                        &run.coords,
                        Vec2::ZERO,
                        style,
                        paint,
                        1.0,
                        transform,
                        run.skew,
                        glyphs,
                        AntiAliasing::Enabled,
                    );
                }
            };
            if is_plain {
                letters(scene, &paint);
                return;
            }
            // Letters first, then the gradient or picture where they are.
            let inside = BlendMode::new(Mix::Normal, Compose::SrcIn);
            scene.push_layer(rule, BlendMode::default(), 1.0, still, &reach, None, None);
            letters(scene, &Paint::Solid(Color::BLACK));
            scene.push_layer(rule, inside, 1.0, still, &reach, None, None);
            let place = Some(state.transform * own);
            scene.fill(rule, still, &paint, place, &reach, AntiAliasing::Enabled);
            scene.pop_layer();
            scene.pop_layer();
        });
    }

    /// Sets the style that `which` is, and says how it is written; None if it is no such style.
    fn set(&mut self, doc: &mut BaseDocument, id: u32, given: &Given<'_>) -> HostValue {
        let (name, value) = (given.text(1), given.0.get(2).unwrap_or(&HostValue::None));
        let Some(canvas) = self.all.get_mut(&id) else {
            return HostValue::None;
        };
        let node = canvas.node;
        if node.is_some() && style::asks_the_element(&name, &given.text(2)) {
            doc.resolve_at_frame_time();
        }
        canvas
            .state
            .set(&name, value, doc, node)
            .unwrap_or(HostValue::None)
    }

    fn set_ink(&mut self, id: u32, given: &Given<'_>) {
        let (kind, numbers) = (given.text(2), given.list(3));
        let mut waiting = 0;
        let ink = if kind == "pattern" {
            let wanted = given.number(5) as u32;
            let at = self.patterns.iter().position(|one| one.id == wanted);
            // Those used last are at the end.
            if let Some(pattern) = at.and_then(|at| self.patterns.remove(at)) {
                self.patterns.push_back(pattern);
            }
            let pattern = self.patterns.back().filter(|_| at.is_some());
            waiting = pattern.map_or(0, |pattern| pattern.picture.size());
            Ink::pattern(pattern, numbers)
        } else {
            Ink::gradient(&kind, numbers, given.list(4))
        };
        if let Some(canvas) = self.all.get_mut(&id) {
            canvas.waiting += waiting;
            if given.text(1) == "stroke" {
                canvas.state.stroke = ink;
            } else {
                canvas.state.fill = ink;
            }
        }
    }

    fn create_pattern(&mut self, doc: &mut BaseDocument, given: &Given<'_>) -> HostValue {
        let Some(picture) = self.source(doc, given.0.first()) else {
            return HostValue::None;
        };
        self.next += 1;
        let repeats = match given.text(1).as_str() {
            "repeat-x" => (true, false),
            "repeat-y" => (false, true),
            "no-repeat" => (false, false),
            _ => (true, true),
        };
        let size = |one: &Pattern| one.picture.size();
        let (picture, shift) = picture.framed((!repeats.0, !repeats.1));
        self.patterns.push_back(Pattern {
            id: self.next,
            picture,
            shift,
            repeats,
        });
        while self.patterns.len() > MOST_PATTERNS
            || (self.patterns.len() > 1 && self.patterns.iter().map(size).sum::<usize>() > MOST)
        {
            self.patterns.pop_front();
        }
        HostValue::Number(self.next.into())
    }

    fn measure(&mut self, id: u32, text: &str) -> HostValue {
        let (Some(canvas), Some(fonts)) = (self.all.get_mut(&id), &mut self.fonts) else {
            return HostValue::None;
        };
        let state = &canvas.state;
        let line = self.lines.line(fonts, &state.font, text);
        let shift = match state.align() {
            Align::Left => 0.0,
            Align::Center => line.width / 2.0,
            Align::Right => line.width,
        };
        // Both are how far something is from the line's place, up and down.
        let down = line.baseline(state.baseline);
        let ink = line.ink;
        HostValue::Numbers(vec![
            line.width,
            shift - ink.x0,
            ink.x1 - shift,
            -ink.y0 - down,
            ink.y1 + down,
            line.ascent - down,
            line.descent + down,
            line.typo.0 - down,
            line.typo.1 + down,
            line.ascent * 0.8 - down,
            -down,
            -line.descent - down,
        ])
    }

    fn read(&mut self, doc: &mut BaseDocument, id: u32, [x, y, w, h]: [f64; 4]) -> Answer {
        let rect = Rect::new(x.trunc(), y.trunc(), (x + w).trunc(), (y + h).trunc()).abs();
        if rect.area() > MOST as f64 {
            return Err("there is no room for that many pixels".to_owned());
        }
        let picture = self.picture(doc, id);
        Ok(HostValue::Bytes(Picture::read(picture.as_ref(), rect)))
    }

    fn write(&mut self, id: u32, given: &Given<'_>) {
        let Some(HostValue::Bytes(bytes)) = given.0.get(1) else {
            return;
        };
        let Some([width, x, y, left, top, w, h]) = given.numbers::<7>(2) else {
            return;
        };
        let Some(canvas) = self.all.get_mut(&id) else {
            return;
        };
        canvas.settle(&mut self.painter, !self.is_full);
        if self.is_full && canvas.picture.is_none() {
            return;
        }
        let part = Rect::new(left, top, left + w, top + h).abs();
        let (own_width, own_height) = (canvas.width, canvas.height);
        let before = canvas.picture.take();
        let place = (x.trunc() as i64, y.trunc() as i64);
        canvas.picture = Picture::written(
            before,
            (own_width, own_height),
            bytes,
            width as usize,
            place,
            part,
        );
        canvas.is_changed = true;
    }

    /// Everything that concerns the path and the transform.
    fn walk(canvas: &mut Canvas, name: &str, given: &Given<'_>) -> bool {
        let transform = canvas.state.transform;
        let multiply = |canvas: &mut Canvas, by: Affine| canvas.state.transform = transform * by;
        match name {
            "translate" => {
                if let Some([x, y]) = given.numbers(1) {
                    multiply(canvas, Affine::translate((x, y)));
                }
            }
            "scale" => {
                if let Some([x, y]) = given.numbers(1) {
                    multiply(canvas, Affine::scale_non_uniform(x, y));
                }
            }
            "rotate" => {
                if let Some([angle]) = given.numbers(1) {
                    multiply(canvas, Affine::rotate(angle));
                }
            }
            "transform" => {
                if let Some(all) = given.numbers(1) {
                    multiply(canvas, Affine::new(all));
                }
            }
            "setTransform" => {
                if let Some(all) = given.numbers(1) {
                    canvas.state.transform = Affine::new(all);
                }
            }
            "beginPath" => canvas.path = BezPath::new(),
            // A `Path2D` is walked along anew each time it is used.
            "enter" => canvas
                .outer
                .push((std::mem::take(&mut canvas.path), transform)),
            "leave" => {
                if let Some((path, transform)) = canvas.outer.pop() {
                    canvas.path = path;
                    canvas.state.transform = transform;
                }
            }
            "within" => {
                canvas.outer.push((BezPath::new(), transform));
                if let Some(all) = given.numbers(1) {
                    multiply(canvas, Affine::new(all));
                }
            }
            "without" => {
                if let Some((_, transform)) = canvas.outer.pop() {
                    canvas.state.transform = transform;
                }
            }
            _ => return path::add(&mut canvas.path, transform, name, given),
        }
        true
    }

    fn call(&mut self, doc: &mut BaseDocument, name: &str, given: &Given<'_>) -> Answer {
        self.now += 1;
        match name {
            "canvas" => {
                let node = match given.0.first() {
                    Some(HostValue::Node(node)) => Some(*node),
                    _ => None,
                };
                let sides = match node {
                    Some(node) => Self::told_size(doc, node),
                    None => (given.number(1), given.number(2)),
                };
                let id = self.create(node, sides, given.is_true(3));
                return Ok(HostValue::Number(id.into()));
            }
            "color" => {
                let color = doc.parse_color(&given.text(0), [0.0, 0.0, 0.0, 1.0]);
                let numbers = color.map(|color| color.map(f64::from).to_vec());
                return Ok(numbers.map_or(HostValue::None, HostValue::Numbers));
            }
            "pattern" => return Ok(self.create_pattern(doc, given)),
            // The mouse and the element that gets all it does until its button is up.
            "capture" | "release" | "captures" => {
                let Some(HostValue::Node(node)) = given.0.first() else {
                    return Ok(HostValue::None);
                };
                let mouse = BlitzPointerId::MOUSE;
                return Ok(HostValue::Bool(match name {
                    "capture" => doc.set_pointer_capture(*node, mouse),
                    "release" => doc.release_pointer_capture(mouse, Some(*node)),
                    _ => doc.has_pointer_capture(*node, mouse),
                }));
            }
            // How wide the edges of an element's box are: the border and the padding before what
            // is in it, and how much they take away from the box in all.
            "edges" => {
                let node = match given.0.first() {
                    Some(HostValue::Node(node)) => doc.get_node(*node),
                    _ => None,
                };
                let edges = node.map(|node| {
                    let layout = node.final_layout();
                    let (border, padding) = (layout.border, layout.padding);
                    let bar = layout.scrollbar_size;
                    let across = border.left + border.right + padding.left + padding.right;
                    let down = border.top + border.bottom + padding.top + padding.bottom;
                    [
                        border.left,
                        border.top,
                        padding.left,
                        padding.top,
                        across + bar.width,
                        down + bar.height,
                    ]
                });
                let edges = edges.unwrap_or_default().map(f64::from);
                return Ok(HostValue::Numbers(edges.to_vec()));
            }
            "imageSize" => {
                let Some(HostValue::Node(node)) = given.0.first() else {
                    return Ok(HostValue::None);
                };
                doc.handle_messages();
                let (width, height) = Picture::natural_size(doc, *node).unwrap_or_default();
                return Ok(HostValue::Numbers(vec![width, height]));
            }
            "needs" => {
                self.needs.get_or_insert_with(|| given.text(0));
                return Ok(HostValue::None);
            }
            _ => {}
        }

        let id = given.number(0) as u32;
        let Some(canvas) = self.all.get_mut(&id) else {
            return Err("no such canvas".to_owned());
        };
        canvas.used = self.now;
        if Self::walk(canvas, name, given) {
            return Ok(HostValue::None);
        }
        match name {
            "size" => {
                let (width, height) = match canvas.node {
                    Some(node) => Self::told_size(doc, node),
                    None => (given.number(1), given.number(2)),
                };
                self.resize(id, width, height);
            }
            "save" => {
                if canvas.saved.len() >= MOST_SAVED {
                    return Err("too many saved states".to_owned());
                }
                canvas.saved.push(canvas.state.clone());
            }
            "restore" => {
                if let Some(state) = canvas.saved.pop() {
                    if !Rc::ptr_eq(&state.clips, &canvas.state.clips) {
                        canvas.close_clips();
                    }
                    canvas.state = state;
                }
            }
            "getTransform" => {
                return Ok(HostValue::Numbers(
                    canvas.state.transform.as_coeffs().to_vec(),
                ));
            }
            "set" => return Ok(self.set(doc, id, given)),
            "ink" => self.set_ink(id, given),
            "setLineDash" => canvas.state.dashes = given.list(1).into(),
            "clip" => {
                canvas.close_clips();
                let clip = closed(&within_reach(&canvas.path, true));
                canvas.state.clip(clip, given.rule(1));
            }
            "fill" => {
                let path = std::mem::take(&mut canvas.path);
                canvas.fill(&path, given.rule(1));
                canvas.path = path;
            }
            "stroke" => {
                let path = std::mem::take(&mut canvas.path);
                canvas.stroke(&path);
                canvas.path = path;
            }
            "fillRect" | "strokeRect" | "clearRect" => {
                let Some([x, y, w, h]) = given.numbers(1) else {
                    return Ok(HostValue::None);
                };
                let rect = Rect::new(x, y, x + w, y + h);
                if name == "strokeRect" {
                    let mut path = BezPath::new();
                    path::add(&mut path, canvas.state.transform, "rect", given);
                    canvas.stroke(&path);
                } else if name == "clearRect" && !rect.is_zero_area() {
                    canvas.erase(rect.abs());
                } else if !rect.is_zero_area() {
                    let path = path::of_rect(canvas.state.transform, rect.abs());
                    canvas.fill(&path, Fill::NonZero);
                }
            }
            "isPointInPath" => {
                let Some([x, y]) = given.numbers(1) else {
                    return Ok(HostValue::Bool(false));
                };
                let path = closed(&within_reach(&canvas.path, true));
                let winding = path.winding(Point::new(x, y));
                let is_inside = match given.rule(3) {
                    Fill::EvenOdd => winding % 2 != 0,
                    Fill::NonZero => winding != 0,
                };
                return Ok(HostValue::Bool(is_inside));
            }
            "isPointInStroke" => {
                let Some([x, y]) = given.numbers(1) else {
                    return Ok(HostValue::Bool(false));
                };
                if !canvas.state.is_usable() {
                    return Ok(HostValue::Bool(false));
                }
                let transform = canvas.state.transform;
                let path = within_reach(&canvas.path, false).into_owned();
                let path = transform.inverse() * path;
                let options = kurbo::StrokeOpts::default();
                let style = canvas.state.stroke_style(path::length(&path));
                let line = kurbo::stroke(path, &style, &options, 0.05);
                let point = transform.inverse() * Point::new(x, y);
                return Ok(HostValue::Bool(line.winding(point) != 0));
            }
            "fillText" => self.draw_text(id, given, false),
            "strokeText" => self.draw_text(id, given, true),
            "measureText" => return Ok(self.measure(id, &given.text(1))),
            "drawImage" => self.draw_image(doc, id, given),
            "getImageData" => {
                let Some(place) = given.numbers(1) else {
                    return Ok(HostValue::None);
                };
                return self.read(doc, id, place);
            }
            "putImageData" => self.write(id, given),
            "toDataURL" => {
                let size = (canvas.width, canvas.height);
                let picture = self.picture(doc, id);
                return Ok(HostValue::Text(Picture::data_url(picture.as_ref(), size)));
            }
            _ => return Err(format!("a canvas can't {name}")),
        }
        let is_much =
            |canvas: &Canvas| canvas.commands > MOST_COMMANDS || canvas.waiting > MOST_WAITING;
        if self.all.get(&id).is_some_and(is_much) {
            self.picture(doc, id);
        }
        Ok(HostValue::None)
    }
}

/// The canvases, for the page and for its scripts.
#[derive(Clone, Default)]
pub(crate) struct Shared(Rc<RefCell<Canvases>>);

impl Shared {
    pub(crate) fn new(fonts: FontContext) -> Self {
        let canvases = Canvases {
            fonts: Some(fonts),
            ..Canvases::default()
        };
        Self(Rc::new(RefCell::new(canvases)))
    }

    /// What the page needs of a canvas that there is not.
    pub(crate) fn needs(&self) -> Option<String> {
        self.0.borrow().needs.clone()
    }

    /// Whether a canvas in the page looks different from what the page shows.
    pub(crate) fn is_changed(&self, doc: &BaseDocument) -> bool {
        self.0
            .borrow()
            .all
            .values()
            .any(|canvas| canvas.is_changed && canvas.is_shown(doc))
    }

    /// Puts what was drawn into the page's elements. One that is not in the page keeps it until it
    /// is.
    pub(crate) fn show(&self, doc: &mut BaseDocument) {
        let mut canvases = self.0.borrow_mut();
        let canvases = &mut *canvases;
        for canvas in canvases.all.values_mut() {
            if !canvas.is_changed || !canvas.is_shown(doc) {
                continue;
            }
            canvas.settle(&mut canvases.painter, !canvases.is_full);
            canvas.is_changed = false;
            let Some(element) = canvas.element(doc) else {
                continue;
            };
            element.special_data = match &canvas.picture {
                Some(picture) => {
                    let (width, height) = (picture.width, picture.height);
                    let image = RasterImageData::new(width, height, Arc::new(picture.straight()));
                    SpecialElementData::Image(Box::new(NodeImage::Raster(image)))
                }
                None => SpecialElementData::None,
            };
        }
        canvases.make_room(doc);
    }
}

impl ScriptHost for Shared {
    fn call(&mut self, doc: &mut BaseDocument, name: &str, given: &[HostValue]) -> Answer {
        self.0.borrow_mut().call(doc, name, &Given(given))
    }
}
