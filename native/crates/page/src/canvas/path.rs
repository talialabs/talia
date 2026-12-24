//! The lines a script walks along.

use std::f64::consts::{PI, TAU};

use kurbo::{Affine, Arc, BezPath, PathEl, Point, Vec2};

use super::Given;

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

/// How far an arc turns: at most once around, and never back.
fn turn(start: f64, end: f64, is_left: bool) -> f64 {
    let ahead = if is_left { start - end } else { end - start };
    let turn = if ahead >= TAU {
        TAU
    } else {
        ahead.rem_euclid(TAU)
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
    let scale = transform.determinant().abs().sqrt().max(1e-6);
    for element in arc.append_iter(0.02 / scale) {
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

/// Adds to a path what a function of this name does. Returns whether there is such a one.
pub(super) fn add(path: &mut BezPath, transform: Affine, name: &str, given: &Given<'_>) -> bool {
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
        // The text of a `Path2D`
        "svg" => {
            if let Ok(more) = BezPath::from_svg(&given.text(1)) {
                path.extend(transform * more);
            }
        }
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
