//! The lines a script walks along.

use std::borrow::Cow;
use std::f64::consts::{PI, TAU};

use kurbo::{Affine, Arc, BezPath, ParamCurve as _, PathEl, Point, Rect, Shape as _, Vec2};

use super::Given;

/// As far as anything is drawn, to every side: the painter's numbers are exact enough up to there.
pub(super) const FAR: f64 = 1e6;
/// As far as anything is counted.
const FARTHEST: f64 = 1e15;
/// How many lines and bends a path may have.
const MOST_PARTS: usize = 500_000;

fn is_near(point: Point) -> bool {
    point.x.abs() <= FAR && point.y.abs() <= FAR
}

/// The place, or the nearest one on the edge of what is drawn.
fn at_edge(point: Point) -> Point {
    Point::new(point.x.clamp(-FAR, FAR), point.y.clamp(-FAR, FAR))
}

fn counted(point: Point) -> Point {
    let side = |place: f64| {
        if place.is_nan() {
            0.0
        } else {
            place.clamp(-FARTHEST, FARTHEST)
        }
    };
    Point::new(side(point.x), side(point.y))
}

/// Draws a line. Where it is too far away it goes along the edge, on the same side of everything
/// that can be seen.
fn line(path: &mut BezPath, from: Point, to: Point) {
    if !(is_near(from) && is_near(to)) {
        let way = to - from;
        // How much of the way there is to where it crosses an edge, or goes past a corner.
        let mut parts: Vec<f64> = [(from.x, way.x), (from.y, way.y)]
            .into_iter()
            .flat_map(|(start, way)| [(-FAR - start) / way, (FAR - start) / way])
            .filter(|part| *part > 0.0 && *part < 1.0)
            .collect();
        parts.sort_by(f64::total_cmp);
        let ways = parts.into_iter().map(|part| from + way * part);
        for point in ways.chain([to]).map(at_edge) {
            let last = path.elements().last().and_then(PathEl::end_point);
            if last != Some(point) {
                path.line_to(point);
            }
        }
        return;
    }
    path.line_to(to);
}

/// The path as a painter gets it: the same to the eye, with nothing in it too far away. `is_area`
/// says that its inside is painted, for which every part of it is closed.
pub(super) fn within_reach(path: &BezPath, is_area: bool) -> Cow<'_, BezPath> {
    let is_all_near = |element: &PathEl| match *element {
        PathEl::MoveTo(a) | PathEl::LineTo(a) => is_near(a),
        PathEl::QuadTo(a, b) => is_near(a) && is_near(b),
        PathEl::CurveTo(a, b, c) => is_near(a) && is_near(b) && is_near(c),
        PathEl::ClosePath => true,
    };
    if path.elements().iter().all(is_all_near) {
        return Cow::Borrowed(path);
    }
    let given = if is_area {
        Cow::Owned(closed(path))
    } else {
        Cow::Borrowed(path)
    };
    let mut all = BezPath::new();
    let (mut at, mut first) = (Point::ZERO, Point::ZERO);
    for element in given.elements() {
        match *element {
            PathEl::MoveTo(a) => {
                first = counted(a);
                all.move_to(at_edge(first));
            }
            PathEl::LineTo(a) => line(&mut all, at, counted(a)),
            PathEl::ClosePath => {
                if !(is_near(at) && is_near(first)) {
                    line(&mut all, at, first);
                }
                all.close_path();
            }
            PathEl::QuadTo(..) | PathEl::CurveTo(..) if is_near(at) && is_all_near(element) => {
                all.push(*element);
            }
            PathEl::QuadTo(a, b) => bend(&mut all, at, [counted(a), counted(a), counted(b)]),
            PathEl::CurveTo(a, b, c) => bend(&mut all, at, [a, b, c].map(counted)),
        }
        at = element.end_point().map_or(first, counted);
    }
    Cow::Owned(all)
}

/// Draws a bend that is partly too far away as short lines.
fn bend(path: &mut BezPath, from: Point, [a, b, to]: [Point; 3]) {
    let mut at = from;
    if path.elements().len() < MOST_PARTS {
        let points = [from, a, b, to];
        let far = points
            .iter()
            .fold(0.0, |far, point| point.x.abs().max(point.y.abs()).max(far));
        let whole = [PathEl::MoveTo(from), PathEl::CurveTo(a, b, to)];
        kurbo::flatten(whole, (far * 1e-8).max(0.05), |element| {
            if let PathEl::LineTo(next) = element {
                line(path, at, next);
                at = next;
            }
        });
    }
    line(path, at, to);
}

/// A rectangle in the canvas's pixels.
pub(super) fn of_rect(transform: Affine, rect: Rect) -> BezPath {
    within_reach(&(transform * rect.to_path(0.1)), true).into_owned()
}

/// About how long a path is, and not less.
pub(super) fn length(path: &BezPath) -> f64 {
    let (mut long, mut at, mut first) = (0.0, Point::ZERO, Point::ZERO);
    for element in path.elements() {
        let points: &[Point] = match element {
            PathEl::MoveTo(a) => {
                (at, first) = (*a, *a);
                &[]
            }
            PathEl::LineTo(a) => &[*a],
            PathEl::QuadTo(a, b) => &[*a, *b],
            PathEl::CurveTo(a, b, c) => &[*a, *b, *c],
            PathEl::ClosePath => &[first],
        };
        for point in points {
            long += at.distance(*point);
            at = *point;
        }
    }
    long
}

/// Where the part of the path that is being drawn began.
fn start(path: &BezPath) -> Option<Point> {
    path.elements()
        .iter()
        .rev()
        .find_map(|element| match element {
            PathEl::MoveTo(point) => Some(*point),
            _ => None,
        })
}

/// Goes on from where the path is, or begins it there.
fn ensure(path: &mut BezPath, point: Point) {
    match path.elements().last() {
        None => path.move_to(point),
        // The next part begins where the closed one did.
        Some(PathEl::ClosePath) => {
            let point = start(path).unwrap_or(point);
            path.move_to(point);
        }
        Some(_) => {}
    }
}

/// How far an arc turns: at most once around, and never back. One that ends whole turns behind its
/// start is a circle, but one that ends where it starts is nothing.
fn turn(start: f64, end: f64, is_left: bool) -> f64 {
    let ahead = if is_left { start - end } else { end - start };
    let turn = if ahead < 0.0 {
        let behind = -ahead % TAU;
        // As good as a whole turn: the numbers are sums and products of pi.
        let is_whole = TAU - behind < 1e-6;
        if is_whole { TAU } else { TAU - behind }
    } else {
        ahead.min(TAU)
    };
    if is_left { -turn } else { turn }
}

/// Adds an arc, with a line to where it begins. `transform` takes it into the canvas's pixels.
fn add_arc(path: &mut BezPath, transform: Affine, arc: Arc) {
    let (sin, cos) = arc.start_angle.sin_cos();
    let first = Affine::rotate(arc.x_rotation) * Point::new(arc.radii.x * cos, arc.radii.y * sin);
    let first = transform * (arc.center + first.to_vec2());
    if path.elements().is_empty() {
        path.move_to(first);
    } else {
        ensure(path, first);
        path.line_to(first);
    }
    if arc.sweep_angle == 0.0 {
        path.line_to(first);
        return;
    }
    let scale = transform.determinant().abs().sqrt().max(1e-6);
    // A larger one takes more bends, but not without end.
    let off = (0.02 / scale).max(arc.radii.x.max(arc.radii.y) * 1e-9);
    for element in arc.append_iter(off) {
        path.push(transform * element);
    }
}

fn ellipse(
    path: &mut BezPath,
    transform: Affine,
    [x, y, rx, ry, tilt, from, to]: [f64; 7],
    is_left: bool,
) {
    let arc = Arc::new((x, y), (rx, ry), from, turn(from, to, is_left), tilt);
    add_arc(path, transform, arc);
}

/// Rounds the corner at `a` on the way to `b`.
fn arc_to(path: &mut BezPath, transform: Affine, [ax, ay, bx, by, radius]: [f64; 5]) {
    let (a, b) = (Point::new(ax, ay), Point::new(bx, by));
    ensure(path, transform * a);
    let last = path
        .elements()
        .last()
        .and_then(|element| element.end_point());
    let from = transform.inverse() * last.unwrap_or(transform * a);
    let (back, on) = (from - a, b - a);
    let cross = back.cross(on);
    let is_corner = back.hypot() > 1e-9 && on.hypot() > 1e-9 && radius > 0.0;
    if !is_corner || cross.abs() < 1e-9 * back.hypot() * on.hypot() {
        path.line_to(transform * a);
        return;
    }
    let (back, on) = (back.normalize(), on.normalize());
    let half = back.dot(on).clamp(-1.0, 1.0).acos() / 2.0;
    let far = radius / half.tan();
    let (first, second) = (a + back * far, a + on * far);
    let center = a + (back + on).normalize() * (radius / half.sin());
    let (start, end) = ((first - center).atan2(), (second - center).atan2());
    let mut sweep = (end - start).rem_euclid(TAU);
    if sweep > PI {
        sweep -= TAU;
    }
    add_arc(
        path,
        transform,
        Arc::new(center, (radius, radius), start, sweep, 0.0),
    );
}

fn rect(path: &mut BezPath, transform: Affine, [x, y, w, h]: [f64; 4]) {
    path.move_to(transform * Point::new(x, y));
    if w == 0.0 && h == 0.0 {
        return;
    }
    for (x, y) in [(x + w, y), (x + w, y + h), (x, y + h)] {
        path.line_to(transform * Point::new(x, y));
    }
    path.close_path();
}

/// `radii` are the corners' widths and heights, from the top left one clockwise.
fn round_rect(path: &mut BezPath, transform: Affine, [x, y, w, h]: [f64; 4], radii: &[f64]) {
    let mut corners = [Vec2::ZERO; 4];
    for (corner, radius) in corners.iter_mut().zip(radii.as_chunks::<2>().0) {
        *corner = Vec2::new(radius[0], radius[1]);
    }
    let [a, b, c, d] = corners;
    // Too large ones share the side they are on.
    let sides = [
        (w, a.x + b.x),
        (h, b.y + c.y),
        (w, c.x + d.x),
        (h, d.y + a.y),
    ];
    let fits = sides.iter().filter(|(_, taken)| *taken > 0.0);
    let scale = fits.fold(1.0_f64, |least, (side, taken)| {
        least.min(side.abs() / taken)
    });
    let (sx, sy) = (w.signum(), h.signum());
    let at = |px: f64, py: f64| transform * Point::new(x + sx * px, y + sy * py);
    let (w, h) = (w.abs(), h.abs());
    let [a, b, c, d] = [a * scale, b * scale, c * scale, d * scale];
    // How far the handles of a quarter of a circle reach.
    let reach = 1.0 - 0.552_284_75;
    path.move_to(at(a.x, 0.0));
    path.line_to(at(w - b.x, 0.0));
    path.curve_to(at(w - b.x * reach, 0.0), at(w, b.y * reach), at(w, b.y));
    path.line_to(at(w, h - c.y));
    path.curve_to(
        at(w, h - c.y * reach),
        at(w - c.x * reach, h),
        at(w - c.x, h),
    );
    path.line_to(at(d.x, h));
    path.curve_to(
        at(d.x * reach, h),
        at(0.0, h - d.y * reach),
        at(0.0, h - d.y),
    );
    path.line_to(at(0.0, a.y));
    path.curve_to(at(0.0, a.y * reach), at(a.x * reach, 0.0), at(a.x, 0.0));
    path.close_path();
}

/// The text of a `Path2D`, up to the first mistake in it.
fn from_svg(text: &str) -> BezPath {
    if let Ok(path) = BezPath::from_svg(text) {
        return path;
    }
    // It ends before a command, or before something that is none.
    let is_in_number =
        |c: char| c.is_ascii_digit() || c.is_ascii_whitespace() || "+-.,eE".contains(c);
    let ends: Vec<usize> = text
        .match_indices(|c: char| !is_in_number(c))
        .map(|(at, _)| at)
        .collect();
    let is_right = |at: &usize| BezPath::from_svg(&text[..*at]).is_ok();
    let right = ends.partition_point(is_right);
    let last = right.checked_sub(1).map_or(0, |last| ends[last]);
    let wrong = ends.get(right).copied().unwrap_or(text.len());
    // The first numbers of the wrong command may be good for a few more lines.
    let is_between = |c: char| c.is_ascii_whitespace() || c == ',';
    let numbers = text[last..wrong].rmatch_indices(is_between).take(16);
    let mut ends = numbers.map(|(at, _)| last + at).chain([last]);
    ends.find_map(|at| BezPath::from_svg(&text[..at]).ok())
        .unwrap_or_default()
}

/// Whether all lines of a path are in one point. Browsers draw no ends of such a line, unless
/// there is another one somewhere else.
pub(super) fn is_point(path: &BezPath) -> bool {
    let Some(place) = path.segments().next().map(|first| first.start()) else {
        return true;
    };
    let place = Rect::from_points(place, place);
    path.segments().all(|part| part.bounding_box() == place)
}

/// Adds to a path what a function of this name does. Returns whether there is such a one.
pub(super) fn add(path: &mut BezPath, transform: Affine, name: &str, given: &Given<'_>) -> bool {
    let since = path.elements().len();
    let is_path = walk(path, transform, name, given);
    if since >= MOST_PARTS {
        path.truncate(since);
    }
    is_path
}

fn walk(path: &mut BezPath, transform: Affine, name: &str, given: &Given<'_>) -> bool {
    match name {
        "closePath" => {
            let is_open = path
                .elements()
                .last()
                .is_some_and(|last| *last != PathEl::ClosePath);
            if is_open {
                path.close_path();
            }
        }
        "moveTo" => {
            if let Some([x, y]) = given.numbers(1) {
                path.move_to(transform * Point::new(x, y));
            }
        }
        "lineTo" => {
            if let Some([x, y]) = given.numbers(1) {
                let point = transform * Point::new(x, y);
                ensure(path, point);
                path.line_to(point);
            }
        }
        "quadraticCurveTo" => {
            if let Some([ax, ay, x, y]) = given.numbers(1) {
                let bend = transform * Point::new(ax, ay);
                ensure(path, bend);
                path.quad_to(bend, transform * Point::new(x, y));
            }
        }
        "bezierCurveTo" => {
            if let Some([ax, ay, bx, by, x, y]) = given.numbers(1) {
                let bend = transform * Point::new(ax, ay);
                ensure(path, bend);
                path.curve_to(
                    bend,
                    transform * Point::new(bx, by),
                    transform * Point::new(x, y),
                );
            }
        }
        "arc" => {
            if let Some([x, y, radius, from, to]) = given.numbers(1) {
                let all = [x, y, radius, radius, 0.0, from, to];
                ellipse(path, transform, all, given.is_true(6));
            }
        }
        "ellipse" => {
            if let Some(all) = given.numbers(1) {
                ellipse(path, transform, all, given.is_true(8));
            }
        }
        "arcTo" => {
            if let Some(all) = given.numbers(1) {
                arc_to(path, transform, all);
            }
        }
        "rect" => {
            if let Some(all) = given.numbers(1) {
                rect(path, transform, all);
            }
        }
        "roundRect" => {
            if let Some(all) = given.numbers(1) {
                round_rect(path, transform, all, given.list(5));
            }
        }
        "svg" => path.extend(transform * from_svg(&given.text(1))),
        _ => return false,
    }
    true
}

/// The path with every part of it closed, as filling takes it.
pub(super) fn closed(path: &BezPath) -> BezPath {
    let mut all = BezPath::new();
    let mut is_open = false;
    for element in path.elements() {
        match element {
            PathEl::MoveTo(_) if is_open => all.close_path(),
            _ => {}
        }
        is_open = !matches!(element, PathEl::MoveTo(_) | PathEl::ClosePath);
        all.push(*element);
    }
    if is_open {
        all.close_path();
    }
    all
}
