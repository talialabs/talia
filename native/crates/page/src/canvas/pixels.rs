//! What is painted on a canvas or drawn onto one.

use std::sync::Arc;

use anyrender::PaintScene;
use blitz_dom::node::{ImageData as NodeImage, SpecialElementData};
use blitz_dom::{BaseDocument, NodeId};
use kurbo::{Affine, Rect, Vec2};
use peniko::{
    Blob, Extend, ImageAlphaType, ImageBrush, ImageData, ImageFormat, ImageQuality, ImageSampler,
};

use crate::Painter;

/// Pixels of four bytes each: red, green, blue and alpha.
#[derive(Clone)]
pub(super) struct Picture {
    pub(super) width: u32,
    pub(super) height: u32,
    data: Blob<u8>,
    alpha: ImageAlphaType,
}

/// Whether pixels stay whole pixels.
pub(super) fn is_exact(transform: Affine) -> bool {
    let [a, b, c, d, e, f] = transform.as_coeffs();
    let is_whole = |place: f64| (place - place.round()).abs() < 1e-6;
    (a, b, c, d) == (1.0, 0.0, 0.0, 1.0) && is_whole(e) && is_whole(f)
}

fn premultiply(pixel: [u8; 4]) -> [u8; 4] {
    let [r, g, b, a] = pixel;
    let by = |level: u8| ((u32::from(level) * u32::from(a) + 127) / 255) as u8;
    if a == 255 { pixel } else { [by(r), by(g), by(b), a] }
}

fn straighten(pixel: [u8; 4]) -> [u8; 4] {
    let [r, g, b, a] = pixel;
    let alpha = u32::from(a);
    let by = |level: u8| ((u32::from(level) * 255 + alpha / 2) / alpha).min(255) as u8;
    match a {
        0 => [0; 4],
        255 => pixel,
        _ => [by(r), by(g), by(b), a],
    }
}

fn base64(bytes: &[u8]) -> String {
    const LETTERS: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut text = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for three in bytes.chunks(3) {
        let byte = |at: usize| u32::from(three.get(at).copied().unwrap_or(0));
        let bits = byte(0) << 16 | byte(1) << 8 | byte(2);
        for at in 0..4 {
            let letter = LETTERS[(bits >> (18 - 6 * at) & 63) as usize];
            text.push(if at <= three.len() { char::from(letter) } else { '=' });
        }
    }
    text
}

impl Picture {
    fn new(width: u32, height: u32, data: Vec<u8>, alpha: ImageAlphaType) -> Self {
        let data = Blob::new(Arc::new(data));
        Self { width, height, data, alpha }
    }

    pub(super) fn premultiplied(width: u32, height: u32, data: Vec<u8>) -> Self {
        Self::new(width, height, data, ImageAlphaType::AlphaPremultiplied)
    }

    /// The size of the picture of an `<img>`, once it is there.
    pub(super) fn natural_size(doc: &BaseDocument, node: NodeId) -> Option<(f64, f64)> {
        let element = doc.get_node(node)?.element_data()?;
        let SpecialElementData::Image(image) = &element.special_data else {
            return None;
        };
        match &**image {
            NodeImage::Raster(image) => Some((f64::from(image.width), f64::from(image.height))),
            NodeImage::Svg(image) => {
                let size = image.tree.size();
                Some((f64::from(size.width().round()), f64::from(size.height().round())))
            }
            NodeImage::None => None,
        }
    }

    /// The picture of an `<img>`, once it is there.
    pub(super) fn of_element(
        doc: &BaseDocument,
        node: NodeId,
        painter: &mut Painter,
    ) -> Option<Self> {
        let (width, height) = Self::natural_size(doc, node)?;
        let element = doc.get_node(node)?.element_data()?;
        let SpecialElementData::Image(image) = &element.special_data else {
            return None;
        };
        match &**image {
            NodeImage::Raster(image) => Some(Self {
                width: image.width,
                height: image.height,
                data: image.data.clone(),
                alpha: ImageAlphaType::Alpha,
            }),
            NodeImage::Svg(image) => {
                let side = |side: f64| side.clamp(1.0, 4096.0) as u32;
                let (width, height) = (side(width), side(height));
                let size = image.tree.size();
                let scale = Affine::scale_non_uniform(
                    f64::from(width) / f64::from(size.width()),
                    f64::from(height) / f64::from(size.height()),
                );
                let mut painted = Vec::new();
                painter.paint(width, height, &mut painted, |to| {
                    anyrender_svg::render_svg_tree(to, &image.tree, scale);
                });
                Some(Self::premultiplied(width, height, painted))
            }
            NodeImage::None => None,
        }
    }

    fn pixel(&self, x: u32, y: u32) -> [u8; 4] {
        let at = (y as usize * self.width as usize + x as usize) * 4;
        self.data.data()[at..at + 4].try_into().unwrap_or_default()
    }

    /// The pixels of this part, a picture of its own so that none beside it show at its edge, and
    /// where in this one it begins.
    pub(super) fn part(&self, inside: Rect) -> (Self, Vec2) {
        let all = Rect::new(0.0, 0.0, f64::from(self.width), f64::from(self.height));
        let part = inside.expand().intersect(all);
        if part == all {
            return (self.clone(), Vec2::ZERO);
        }
        let (left, right) = (part.x0 as usize * 4, part.x1 as usize * 4);
        let line = self.width as usize * 4;
        let rows = self.data.data().chunks_exact(line);
        let rows = rows.skip(part.y0 as usize).take(part.height() as usize);
        let data = rows.flat_map(|row| &row[left..right]).copied().collect();
        let (width, height) = (part.width() as u32, part.height() as u32);
        (Self::new(width, height, data, self.alpha), part.origin().to_vec2())
    }

    /// The picture with empty pixels around it, for one that is not repeated that way.
    pub(super) fn framed(&self, (beside, above): (bool, bool)) -> (Self, Vec2) {
        let (x, y) = (u32::from(beside), u32::from(above));
        if x + y == 0 {
            return (self.clone(), Vec2::ZERO);
        }
        let (width, height) = (self.width + 2 * x, self.height + 2 * y);
        let mut data = vec![0; width as usize * height as usize * 4];
        for row in 0..self.height as usize {
            let line = self.width as usize * 4;
            let from = &self.data.data()[row * line..(row + 1) * line];
            let at = ((row + y as usize) * width as usize + x as usize) * 4;
            data[at..at + line].copy_from_slice(from);
        }
        let shift = Vec2::new(-f64::from(x), -f64::from(y));
        (Self::new(width, height, data, self.alpha), shift)
    }

    pub(super) fn brush(&self, alpha: f64, is_smooth: bool) -> ImageBrush {
        let image = ImageData {
            data: self.data.clone(),
            format: ImageFormat::Rgba8,
            alpha_type: self.alpha,
            width: self.width,
            height: self.height,
        };
        let sampler = ImageSampler {
            x_extend: Extend::Pad,
            y_extend: Extend::Pad,
            quality: if is_smooth { ImageQuality::Medium } else { ImageQuality::Low },
            alpha: alpha as f32,
        };
        ImageBrush { image, sampler }
    }

    pub(super) fn draw_as_it_is(&self, to: &mut impl PaintScene) {
        to.draw_image(self.brush(1.0, false).as_ref(), Affine::IDENTITY);
    }

    fn straight_pixel(&self, x: u32, y: u32) -> [u8; 4] {
        let pixel = self.pixel(x, y);
        match self.alpha {
            ImageAlphaType::AlphaPremultiplied => straighten(pixel),
            ImageAlphaType::Alpha => pixel,
        }
    }

    /// All pixels, with their colours as they were before the alpha was taken in.
    pub(super) fn straight(&self) -> Vec<u8> {
        let mut data = self.data.data().to_vec();
        if self.alpha == ImageAlphaType::AlphaPremultiplied {
            for pixel in data.chunks_exact_mut(4) {
                if let Ok(before) = <[u8; 4]>::try_from(&*pixel) {
                    pixel.copy_from_slice(&straighten(before));
                }
            }
        }
        data
    }

    /// The pixels of a rectangle, empty where there are none.
    pub(super) fn read(picture: Option<&Self>, rect: Rect) -> Vec<u8> {
        let (width, height) = (rect.width() as usize, rect.height() as usize);
        let mut bytes = vec![0; width * height * 4];
        let Some(picture) = picture else {
            return bytes;
        };
        let (left, top) = (rect.x0 as i64, rect.y0 as i64);
        for (at, pixel) in bytes.chunks_exact_mut(4).enumerate() {
            let x = left + (at % width) as i64;
            let y = top + (at / width) as i64;
            if let (Ok(x), Ok(y)) = (u32::try_from(x), u32::try_from(y))
                && x < picture.width
                && y < picture.height
            {
                pixel.copy_from_slice(&picture.straight_pixel(x, y));
            }
        }
        bytes
    }

    /// The picture after pixels were put on it: the `part` of `bytes`, whose rows are `width`
    /// long, beginning at `place`.
    pub(super) fn written(
        before: Option<Self>,
        (own_width, own_height): (u32, u32),
        bytes: &[u8],
        width: usize,
        (x, y): (i64, i64),
        part: Rect,
    ) -> Option<Self> {
        let mut data = match &before {
            Some(picture) => picture.data.data().to_vec(),
            None => vec![0; own_width as usize * own_height as usize * 4],
        };
        for (row, line) in bytes.chunks_exact(width.max(1) * 4).enumerate() {
            let to_y = y + row as i64;
            if (row as f64) < part.y0 || row as f64 >= part.y1 || to_y < 0 {
                continue;
            }
            if to_y >= i64::from(own_height) {
                break;
            }
            for (column, pixel) in line.chunks_exact(4).enumerate() {
                let to_x = x + column as i64;
                let is_in_part = column as f64 >= part.x0 && (column as f64) < part.x1;
                if !is_in_part || to_x < 0 || to_x >= i64::from(own_width) {
                    continue;
                }
                let at = (to_y as usize * own_width as usize + to_x as usize) * 4;
                if let Ok(pixel) = <[u8; 4]>::try_from(pixel) {
                    data[at..at + 4].copy_from_slice(&premultiply(pixel));
                }
            }
        }
        (!data.is_empty()).then(|| Self::premultiplied(own_width, own_height, data))
    }

    /// The picture as a PNG in a `data:` address.
    pub(super) fn data_url(picture: Option<&Self>, (width, height): (u32, u32)) -> String {
        if width == 0 || height == 0 {
            return "data:,".to_owned();
        }
        let empty = || vec![0; width as usize * height as usize * 4];
        let pixels = picture.map_or_else(empty, Self::straight);
        let mut file = Vec::new();
        let mut encoder = png::Encoder::new(&mut file, width, height);
        encoder.set_color(png::ColorType::Rgba);
        encoder.set_depth(png::BitDepth::Eight);
        encoder.set_compression(png::Compression::Fast);
        let written = encoder.write_header().and_then(|mut to| to.write_image_data(&pixels));
        match written {
            Ok(()) => format!("data:image/png;base64,{}", base64(&file)),
            Err(_) => "data:,".to_owned(),
        }
    }
}
