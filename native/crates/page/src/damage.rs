//! Which rows of a page look different after something happened to it. Most of what a page does
//! under the mouse is small, and only that is painted again.

use anyrender::{Scene, recording::RenderCommand};
use kurbo::{Affine, Rect, Shape as _};

/// The rows of the screen's pixels, from and to, outside of which both pictures are the same.
/// None when they are the same everywhere.
pub fn rows(before: &Scene, now: &Scene) -> Option<(f64, f64)> {
    let (old, new) = (&before.commands, &now.commands);
    let same = |(a, b): &(&RenderCommand, &RenderCommand)| a == b;
    let start = old.iter().zip(new).take_while(same).count();
    if start == old.len() && start == new.len() {
        return None;
    }
    let (old, new) = (&old[start..], &new[start..]);
    let end = old.iter().rev().zip(new.iter().rev());
    let end = end.take_while(same).count();
    let changed = old[..old.len() - end].iter().chain(&new[..new.len() - end]);
    let mut all = (f64::INFINITY, f64::NEG_INFINITY);
    for command in changed {
        let Some((top, bottom)) = extent(command) else {
            return Some((f64::NEG_INFINITY, f64::INFINITY));
        };
        all = (all.0.min(top), all.1.max(bottom));
    }
    // Only where a layer ends has changed.
    if all.0 > all.1 {
        return Some((f64::NEG_INFINITY, f64::INFINITY));
    }
    // The soft edges of what stands between two pixels.
    Some((all.0.floor() - 1.0, all.1.ceil() + 1.0))
}

fn height(transform: Affine, rect: Rect) -> Option<(f64, f64)> {
    let rect = transform.transform_rect_bbox(rect);
    (rect.y0.is_finite() && rect.y1.is_finite()).then_some((rect.y0, rect.y1))
}

/// Where the command can leave a trace, from top to bottom. None when that cannot be told.
fn extent(command: &RenderCommand) -> Option<(f64, f64)> {
    match command {
        // Nothing in a layer goes beyond what clips it, but a filter draws around it.
        RenderCommand::PushLayer(layer) => (layer.filter.is_none()
            && layer.backdrop_filter.is_none())
        .then(|| height(layer.transform, layer.clip.bounding_box()))
        .flatten(),
        RenderCommand::PushClipLayer(layer) => height(layer.transform, layer.clip.bounding_box()),
        RenderCommand::PushMaskLayer(_) => None,
        RenderCommand::PopLayer => Some((f64::INFINITY, f64::NEG_INFINITY)),
        RenderCommand::Stroke(line) => {
            // A sharp corner reaches further than the line is wide.
            let around = line.style.width * line.style.miter_limit.max(1.0) / 2.0;
            let shape = line.shape.bounding_box().inflate(around, around);
            height(line.transform, shape)
        }
        RenderCommand::Fill(area) => height(area.transform, area.shape.bounding_box()),
        RenderCommand::GlyphRun(run) => {
            if run.glyph_transform.is_some() {
                return None;
            }
            let size = f64::from(run.font_size);
            let mut rect: Option<Rect> = None;
            for glyph in &run.glyphs {
                let (x, y) = (f64::from(glyph.x), f64::from(glyph.y));
                let around = Rect::new(x - size, y - 1.5 * size, x + 2.0 * size, y + size);
                rect = Some(rect.map_or(around, |rect| rect.union(around)));
            }
            match rect {
                Some(rect) => height(run.transform, rect),
                None => Some((f64::INFINITY, f64::NEG_INFINITY)),
            }
        }
        RenderCommand::BoxShadow(shadow) => {
            let around = shadow.spread.max(0.0) + 3.0 * shadow.std_dev;
            let shape = shadow.box_shape.bounding_box();
            let thrown = shape + shadow.offset;
            height(
                shadow.transform,
                shape.union(thrown.inflate(around, around)),
            )
        }
    }
}

#[cfg(test)]
mod tests {
    use anyrender::{AntiAliasing, PaintScene as _};
    use peniko::{Color, Fill};

    use super::*;

    fn scene(boxes: &[(f64, f64)]) -> Scene {
        let mut scene = Scene::new();
        for (top, bottom) in boxes {
            let shape = Rect::new(0.0, *top, 10.0, *bottom);
            let place = Affine::translate((0.0, 100.0));
            let edges = AntiAliasing::Enabled;
            scene.fill(Fill::NonZero, place, Color::BLACK, None, &shape, edges);
        }
        scene
    }

    #[test]
    fn only_the_rows_of_what_came_went_or_moved_are_different() {
        let page = scene(&[(0.0, 10.0), (20.0, 30.0), (50.0, 60.0)]);
        assert_eq!(rows(&page, &page.clone()), None);
        let hinted = scene(&[(0.0, 10.0), (20.0, 30.0), (32.0, 38.0), (50.0, 60.0)]);
        assert_eq!(rows(&page, &hinted), Some((131.0, 139.0)));
        assert_eq!(rows(&hinted, &page), Some((131.0, 139.0)));
        let moved = scene(&[(0.0, 10.0), (22.0, 32.0), (50.0, 60.0)]);
        assert_eq!(rows(&page, &moved), Some((119.0, 133.0)));
    }
}
