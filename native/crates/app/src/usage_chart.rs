//! The chart of the usage page (`UsageProviderChart`): a smoothed area for each provider over the
//! days or the hours, the values beside it and, under the pointer, what one column came to.

use std::rc::Rc;

use rune::tok::TextStyle;
use rune::{Color, El, LineCap, PointerEvent, Shape, TextCase, Tx, col, el, row, text};
use talia_native_client::usage::{self, Period, Provider, Usage, Window};

use crate::app::App;
use crate::app::usage::{ChartOf, Metric, Pointer};
use crate::look::{Look, TINY};

const HEIGHT: f32 = 224.0;
const AXIS: f32 = 56.0;
/// The box beside the pointer: its width, the height of a line, and how far off it stands.
const TIP: f32 = 180.0;
const TIP_LINE: f32 = 16.0;
const TIP_GAP: f32 = 12.0;
/// The web app's chart is drawn in a box this high, with this much free above the highest value.
const VIEW: f32 = 260.0;
const TOP: f32 = 8.0;

const TIP_TEXT: TextStyle = TINY.lh(TIP_LINE);

struct Series {
    provider: Provider,
    color: Color,
    values: Vec<f64>,
}

pub(crate) fn color(look: &Look, provider: Provider) -> Color {
    let fixed = |hex: &str| rune::hex(hex).unwrap_or(Color::BLACK);
    match provider {
        Provider::Codex => look.title,
        Provider::Claude => fixed("#d97757"),
        Provider::Grok => look.title.alpha(0.72),
        Provider::Cursor => fixed("#8b8b8b"),
        Provider::OpenCode => fixed("#5b9bbd"),
        Provider::Antigravity => fixed("#8c7bd1"),
        Provider::Pi => fixed("#4d9f8a"),
        Provider::Muse => fixed("#0866ff"),
    }
}

pub(crate) fn written(metric: Metric, value: f64) -> String {
    match metric {
        Metric::Cost | Metric::Limits => usage::usd(value),
        Metric::Tokens => usage::tokens(value),
    }
}

/// The name of a column, short under the chart.
fn name(window: &Window, period: &Period) -> String {
    match period {
        Period::Day(day) => usage::day_short(day),
        Period::Hour(at) => {
            usage::hour_short(*at, &window.zone(), talia_native_client::time::hour12())
        }
    }
}

/// And in full: an hour says whether it was today.
fn full_name(window: &Window, period: &Period) -> String {
    match (period, window.hours) {
        (Period::Hour(at), Some((_, until))) => {
            usage::relative_hour(*at, until, &window.zone(), true)
        }
        _ => name(window, period),
    }
}

/// Where the box stands: right of and under the pointer, on the other side of it where the
/// plot ends, and never outside of the plot (`positionTooltip`).
fn tip_at(pointer: [f32; 2], tip: [f32; 2], plot: [f32; 2]) -> [f32; 2] {
    let along = |at: f32, size: f32, room: f32| {
        let after = at + TIP_GAP;
        let place = if after + size <= room {
            after
        } else {
            at - TIP_GAP - size
        };
        place.max(0.0).min((room - size).max(0.0))
    };
    [
        along(pointer[0], tip[0], plot[0]),
        along(pointer[1], tip[1], plot[1]),
    ]
}

/// The highest value of the axis and its steps (`niceScale`).
#[expect(clippy::cast_possible_truncation, reason = "a handful of steps")]
#[expect(clippy::cast_sign_loss, reason = "of a positive number")]
fn scale(peak: f64, smallest: f64) -> (f64, Vec<f64>) {
    if peak <= 0.0 {
        return (0.0, vec![0.0]);
    }
    let raw = peak / 4.0;
    let magnitude = 10_f64.powf(raw.log10().floor());
    let normalized = raw / magnitude;
    let step = match normalized {
        n if n > 5.0 => 10.0,
        n if n > 2.0 => 5.0,
        n if n > 1.0 => 2.0,
        _ => 1.0,
    };
    let step = (step * magnitude).max(smallest);
    let max = (peak / step).ceil() * step;
    let steps = (max / step).round() as usize;
    #[expect(clippy::cast_precision_loss, reason = "a handful of steps")]
    let ticks = (0..=steps).map(|at| at as f64 * step).collect();
    (max, ticks)
}

/// The slopes of a curve through the points that never overshoots them (`monotoneTangents`).
fn tangents(points: &[[f32; 2]]) -> Vec<f32> {
    let slopes: Vec<f32> = points
        .windows(2)
        .map(|pair| {
            let (dx, dy) = (pair[1][0] - pair[0][0], pair[1][1] - pair[0][1]);
            if dx == 0.0 { 0.0 } else { dy / dx }
        })
        .collect();
    let (Some(&first), Some(&last)) = (slopes.first(), slopes.last()) else {
        return vec![0.0];
    };
    let mut tangents = vec![0.0; points.len()];
    tangents[0] = first;
    tangents[points.len() - 1] = last;
    for at in 1..points.len() - 1 {
        let (before, after) = (slopes[at - 1], slopes[at]);
        tangents[at] = if before * after <= 0.0 {
            0.0
        } else {
            f32::midpoint(before, after)
        };
    }
    for (at, &slope) in slopes.iter().enumerate() {
        if slope == 0.0 {
            tangents[at] = 0.0;
            tangents[at + 1] = 0.0;
            continue;
        }
        let (a, b) = (tangents[at] / slope, tangents[at + 1] / slope);
        let size = a * a + b * b;
        if size > 9.0 {
            let shrink = 3.0 / size.sqrt();
            tangents[at] = shrink * a * slope;
            tangents[at + 1] = shrink * b * slope;
        }
    }
    tangents
}

/// The curve as path data.
fn curve(points: &[[f32; 2]]) -> String {
    if points.len() < 2 {
        return String::new();
    }
    let slopes = tangents(points);
    let mut path = format!("M{:.2},{:.2}", points[0][0], points[0][1]);
    for (pair, slope) in points.windows(2).zip(slopes.windows(2)) {
        let (from, to) = (pair[0], pair[1]);
        let third = (to[0] - from[0]) / 3.0;
        path.push_str(&format!(
            " C{:.2},{:.2} {:.2},{:.2} {:.2},{:.2}",
            from[0] + third,
            from[1] + slope[0] * third,
            to[0] - third,
            to[1] - slope[1] * third,
            to[0],
            to[1]
        ));
    }
    path
}

#[expect(clippy::cast_precision_loss, reason = "a column of at most ninety")]
#[expect(clippy::cast_possible_truncation, reason = "a place in points")]
pub fn chart(
    look: &Look,
    of: ChartOf,
    window: &Window,
    data: &Usage,
    providers: &[Provider],
    metric: Metric,
    hovered: Option<(usize, Pointer)>,
) -> El {
    // The two charts stand over each other: each names its parts.
    let prefix = match of {
        ChartOf::Page => "usage",
        ChartOf::Model => "usage-model",
    };
    let periods = window.periods();
    let columns = periods.len();
    let mut series: Vec<Series> = providers
        .iter()
        .map(|&provider| Series {
            provider,
            color: color(look, provider),
            values: periods
                .iter()
                .map(|period| {
                    let totals = data.periods.iter().find(|one| one.period == *period);
                    let amount = totals.and_then(|one| one.by_provider.get(&provider));
                    amount.map_or(0.0, |one| match metric {
                        Metric::Cost | Metric::Limits => one.cost,
                        Metric::Tokens => one.tokens,
                    })
                })
                .collect(),
        })
        .collect();
    // The largest is drawn first, under the others.
    series.sort_by(|a, b| {
        let total = |one: &Series| one.values.iter().sum::<f64>();
        total(b).total_cmp(&total(a))
    });
    let peak = { series.iter().flat_map(|one| &one.values) }.fold(0.0_f64, |a, &b| a.max(b));
    // Labels show whole tokens or whole cents, so finer steps would repeat one.
    let smallest = match metric {
        Metric::Cost | Metric::Limits => 0.01,
        Metric::Tokens => 1.0,
    };
    let (max, ticks) = scale(peak, smallest);
    let height_of = move |value: f64| {
        if max == 0.0 {
            HEIGHT
        } else {
            HEIGHT - (value / max) as f32 * HEIGHT * (VIEW - TOP) / VIEW
        }
    };

    let axis = col().w(AXIS).h(HEIGHT).children(ticks.iter().map(|&tick| {
        let words = if tick == 0.0 {
            "0".to_owned()
        } else {
            written(metric, tick)
        };
        row()
            .absolute(0.0, height_of(tick) - 7.0)
            .w(AXIS)
            .justify_end()
            .child(text(words).font(TINY).color(look.muted))
    }));

    let step = move |width: f32| {
        if columns < 2 {
            0.0
        } else {
            width / (columns - 1) as f32
        }
    };
    let drawn = Rc::new(series);
    let grid: Vec<f32> = ticks.iter().map(|&tick| height_of(tick)).collect();
    let (line, pointer) = (look.line, look.muted);
    let lines = Rc::clone(&drawn);
    let plot = el()
        .key(format!("{prefix}-plot"))
        .grow(1.0)
        .min_w(0.0)
        .h(HEIGHT)
        .shape_with(move |[width, height], _| {
            let mut shape = Shape::new();
            for &y in &grid {
                shape = shape.line([0.0, y], [width, y], 1.0, LineCap::Butt, line);
            }
            let paths: Vec<(String, Color)> = lines
                .iter()
                .map(|one| {
                    let points: Vec<[f32; 2]> = one
                        .values
                        .iter()
                        .enumerate()
                        .map(|(at, &value)| [at as f32 * step(width), height_of(value)])
                        .collect();
                    (curve(&points), one.color)
                })
                .filter(|(path, _)| !path.is_empty())
                .collect();
            for (path, ink) in &paths {
                let area = format!("{path} L{width:.2},{height:.2} L0,{height:.2} Z");
                shape = shape.fill_svg(&area, ink.alpha(ink.a * 0.12));
            }
            for (path, ink) in &paths {
                shape = shape.stroke_svg(path, 2.0, LineCap::Round, *ink);
            }
            if let Some((at, _)) = hovered {
                let x = at as f32 * step(width);
                let top = HEIGHT * TOP / VIEW;
                shape = shape.line([x, top], [x, height], 1.0, LineCap::Butt, pointer);
            }
            shape
        });

    // A strip for each column, around its point: the first and the last are half as wide.
    let strips = row()
        .absolute(0.0, 0.0)
        .w_full()
        .h_full()
        .on_pointer_move_local(move |app: &mut App, at: PointerEvent, _: &mut Tx| {
            if let Some(main) = app.main_mut() {
                let pointer = match of {
                    ChartOf::Page => &mut main.usage.pointer,
                    ChartOf::Model => &mut main.usage.model_pointer,
                };
                *pointer = Pointer {
                    at: [at.x, at.y],
                    width: at.w,
                };
            }
        })
        .children(periods.iter().enumerate().map(|(at, period)| {
            let total: f64 = drawn.iter().map(|one| one.values[at]).sum();
            let half = columns > 1 && (at == 0 || at == columns - 1);
            el().key(format!("{prefix}-column-{at}"))
                .grow(if half { 0.5 } else { 1.0 })
                .h_full()
                .role("img")
                .label(format!(
                    "{}: {}",
                    full_name(window, period),
                    written(metric, total)
                ))
                .on_hover_change(move |app: &mut App, over: bool, _| {
                    if let Some(main) = app.main_mut() {
                        let hovered = match of {
                            ChartOf::Page => &mut main.usage.hovered,
                            ChartOf::Model => &mut main.usage.model_hovered,
                        };
                        if over {
                            *hovered = Some(at);
                        } else if *hovered == Some(at) {
                            *hovered = None;
                        }
                    }
                })
        }));

    let tooltip = hovered.and_then(|(at, pointer)| {
        let period = periods.get(at)?;
        let line = |words: String, value: f64| {
            row()
                .gap(12.0)
                .justify_between()
                .child(text(words).font(TIP_TEXT).color(look.muted))
                .child(text(written(metric, value)).font(TIP_TEXT).color(look.text))
        };
        let total: f64 = drawn.iter().map(|one| one.values[at]).sum();
        #[expect(clippy::cast_precision_loss, reason = "a handful of lines")]
        let lines = (providers.len() + 2) as f32;
        let height = 16.0 + lines * (TIP_LINE + 2.0) + 1.0;
        let [x, y] = tip_at(pointer.at, [TIP, height], [pointer.width, HEIGHT]);
        let body = col()
            .key(format!("{prefix}-tooltip"))
            .role("tooltip")
            .absolute(x, y)
            .inert()
            .w(TIP)
            .h(height)
            .px(10.0)
            .py(8.0)
            .gap(2.0)
            .radius(10.0)
            .fill(look.raised)
            .border(1.0, look.line)
            .box_shadow(look.raised_shadow)
            .child(
                text(full_name(window, period))
                    .font(TIP_TEXT)
                    .color(look.muted),
            )
            .children(providers.iter().map(|&provider| {
                let value = drawn
                    .iter()
                    .find(|one| one.provider == provider)
                    .map_or(0.0, |one| one.values[at]);
                line(provider.label().to_owned(), value)
            }))
            .child(el().h(1.0).w_full().fill(look.line))
            .child(line("Total".to_owned(), total));
        Some(body)
    });

    let edges = [0, columns / 2, columns.saturating_sub(1)]
        .into_iter()
        .map(|at| {
            let words = periods
                .get(at)
                .map_or_else(String::new, |period| name(window, period));
            text(words)
                .font(TINY)
                .color(look.muted)
                .text_case(TextCase::Uppercase)
        });

    col()
        .key(format!("{prefix}-chart"))
        .w_full()
        .gap(4.0)
        .child(
            row().w_full().gap(8.0).child(axis).child(
                col()
                    .grow(1.0)
                    .min_w(0.0)
                    .h(HEIGHT)
                    .child(plot.w_full())
                    .child(strips)
                    .children(tooltip),
            ),
        )
        .child(
            row()
                .w_full()
                .pl(AXIS + 8.0)
                .justify_between()
                .children(edges),
        )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_axis_steps_as_in_the_web_app() {
        assert_eq!(scale(0.0, 0.01), (0.0, vec![0.0]));
        assert_eq!(scale(7.0, 1.0), (8.0, vec![0.0, 2.0, 4.0, 6.0, 8.0]));
        assert_eq!(scale(2.0, 1.0), (2.0, vec![0.0, 1.0, 2.0]));
        assert_eq!(scale(0.001, 0.01).1, vec![0.0, 0.01]);
    }

    #[test]
    fn the_box_stands_beside_the_pointer_and_inside_the_plot() {
        let place = |at| tip_at(at, [180.0, 80.0], [600.0, 224.0]);
        assert_eq!(place([100.0, 20.0]), [112.0, 32.0]);
        assert_eq!(place([500.0, 200.0]), [308.0, 108.0]);
        assert_eq!(
            tip_at([50.0, 60.0], [180.0, 80.0], [200.0, 100.0]),
            [0.0, 0.0]
        );
    }

    #[test]
    fn a_curve_does_not_overshoot() {
        let flat = tangents(&[[0.0, 10.0], [10.0, 10.0], [20.0, 0.0]]);
        assert_eq!(flat[..2], [0.0, 0.0]);
    }
}
