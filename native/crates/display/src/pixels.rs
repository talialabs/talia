//! What a surface shows, and how several become one picture. All pixels are blue, green, red and
//! alpha in that order, multiplied by alpha, as `wl_shm` has them on a little-endian machine.

/// A rectangle in the pixels of a buffer: left, top, width, height.
pub type Part = [i32; 4];

/// A picture without gaps between its rows.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Picture {
    pub width: u32,
    pub height: u32,
    pub bgra: Vec<u8>,
}

impl Picture {
    #[must_use]
    pub fn new(width: u32, height: u32) -> Self {
        let bytes = width as usize * height as usize * 4;
        Self {
            width,
            height,
            bgra: vec![0; bytes],
        }
    }

    /// The bytes with red first, as pictures are drawn in the app.
    #[must_use]
    pub fn into_rgba(mut self) -> Vec<u8> {
        for pixel in self.bgra.as_chunks_mut::<4>().0 {
            pixel.swap(0, 2);
        }
        self.bgra
    }

    /// The same with `to` pixels where there were `from`, each the nearest one.
    pub(crate) fn sized(&self, from: i32, to: i32) -> Self {
        let whole = |side: i32| u32::try_from(side).unwrap_or(1).max(1);
        let (from, to) = (whole(from), whole(to));
        let mut sized = Self::new(self.width * to / from, self.height * to / from);
        for y in 0..sized.height {
            for x in 0..sized.width {
                let one = self.row(y * from / to, x * from / to, x * from / to + 1);
                let at = sized.row(y, x, x + 1);
                sized.bgra[at].copy_from_slice(&self.bgra[one]);
            }
        }
        sized
    }

    fn row(&self, y: u32, from: u32, to: u32) -> std::ops::Range<usize> {
        let start = y as usize * self.width as usize;
        (start + from as usize) * 4..(start + to as usize) * 4
    }

    /// Lays `over` on this one with its corner at `(x, y)`; what stands out is cut off.
    pub fn lay(&mut self, over: &Self, x: i32, y: i32) {
        let clamp = |at: i64, most: u32| u32::try_from(at.clamp(0, i64::from(most))).unwrap_or(0);
        let left = clamp(i64::from(x), self.width);
        let right = clamp(i64::from(x) + i64::from(over.width), self.width);
        let top = clamp(i64::from(y), self.height);
        let bottom = clamp(i64::from(y) + i64::from(over.height), self.height);
        if left >= right {
            return;
        }
        for row in top..bottom {
            let inner = |at: u32, corner: i32| clamp(i64::from(at) - i64::from(corner), u32::MAX);
            let from = over.row(inner(row, y), inner(left, x), inner(right, x));
            let to = self.row(row, left, right);
            let pixels = over.bgra[from].as_chunks::<4>().0;
            for (under, pixel) in self.bgra[to].as_chunks_mut::<4>().0.iter_mut().zip(pixels) {
                let through = 255 - u32::from(pixel[3]);
                if through == 0 {
                    under.copy_from_slice(pixel);
                    continue;
                }
                for (under, over) in under.iter_mut().zip(pixel) {
                    let sum = u32::from(*over) + (u32::from(*under) * through + 127) / 255;
                    *under = u8::try_from(sum).unwrap_or(u8::MAX);
                }
            }
        }
    }
}

/// `part` as far as it lies in a picture of this size; none where nothing does.
#[must_use]
pub fn within([x, y, width, height]: Part, wide: i32, tall: i32) -> Option<Part> {
    let (left, top) = (x.max(0), y.max(0));
    let right = x.saturating_add(width).min(wide);
    let bottom = y.saturating_add(height).min(tall);
    (left < right && top < bottom).then(|| [left, top, right - left, bottom - top])
}

#[cfg(test)]
mod tests {
    use super::*;

    fn plain(width: u32, height: u32, pixel: [u8; 4]) -> Picture {
        Picture {
            width,
            height,
            bgra: pixel.repeat((width * height) as usize),
        }
    }

    #[test]
    fn a_picture_is_laid_on_another_and_cut_at_its_edges() {
        let mut under = plain(3, 2, [10, 20, 30, 255]);
        under.lay(&plain(2, 2, [1, 2, 3, 255]), 2, -1);
        let row = |y: u32| &under.bgra[under.row(y, 0, 3)];
        assert_eq!(row(0), [10, 20, 30, 255, 10, 20, 30, 255, 1, 2, 3, 255]);
        assert_eq!(row(1), [10, 20, 30, 255].repeat(3));
        // Half through: half of each.
        under.lay(&plain(1, 1, [100, 0, 0, 128]), 0, 0);
        assert_eq!(under.bgra[..4], [105, 10, 15, 255]);
        let before = under.clone();
        under.lay(&plain(1, 1, [9; 4]), 3, 0);
        under.lay(&plain(1, 1, [9; 4]), i32::MAX, i32::MIN);
        assert_eq!(under, before);
    }

    #[test]
    fn a_part_is_cut_to_the_picture() {
        assert_eq!(within([-5, -5, i32::MAX, 7], 4, 9), Some([0, 0, 4, 2]));
        assert_eq!(within([4, 0, 1, 1], 4, 9), None);
        assert_eq!(within([0, 0, -1, 1], 4, 9), None);
    }
}
