//! talia: what a tab's page shows, as pixels, for a recording. WebKit draws the page alone: nothing of
//! the window, of what lies over it or of the screen is asked of macOS.

use std::ptr::null_mut;
use std::rc::Rc;

use block2::RcBlock;
use objc2::rc::Retained;
use objc2::AnyThread;
use objc2_app_kit::{
  NSBitmapImageRep, NSColorSpace, NSDeviceRGBColorSpace, NSGraphicsContext, NSImage,
};
use objc2_foundation::{NSError, NSNumber, NSPoint, NSRect, NSSize};
use objc2::MainThreadOnly;
use objc2_web_kit::WKSnapshotConfiguration;

use super::tab::{Said, State, View};

/// RGBA, as sRGB has it, the top row first.
#[derive(Clone, Debug)]
pub struct Frame {
  pub rgba: Vec<u8>,
  pub size: (u32, u32),
  /// How large the page is drawn, in points.
  pub points: (f64, f64),
}

/// Of at most so many pixels, or of all that it has.
pub(super) fn takes(view: &View, state: &Rc<State>, most: Option<u32>) {
  let points = view.bounds().size;
  let scale = view.window().map_or(1.0, |window| window.backingScaleFactor());
  let state = Rc::downgrade(state);
  let done = RcBlock::new(move |image: *mut NSImage, _: *mut NSError| {
    if let Some(state) = state.upgrade() {
      // SAFETY: WebKit gives one that is there while its block runs, or none.
      let image = unsafe { image.as_ref() };
      let read = image.and_then(pixels);
      let frame = read.map(|(rgba, size)| Frame {
        rgba,
        size,
        points: (points.width, points.height),
      });
      state.say(if most.is_some() { Said::Frame(frame) } else { Said::Shot(frame) });
    }
  });
  let pixels = points.width * points.height * scale * scale;
  // SAFETY: on the main thread.
  unsafe {
    let how = WKSnapshotConfiguration::new(view.mtm());
    // As for an agent's picture: one that nobody sees is not drawn anew.
    how.setAfterScreenUpdates(false);
    if let Some(most) = most.map(f64::from).filter(|most| pixels > *most) {
      let width = (points.width * (most / pixels).sqrt()).floor();
      how.setSnapshotWidth(Some(&NSNumber::new_f64(width)));
    }
    view.takeSnapshotWithConfiguration_completionHandler(Some(&how), &done);
  }
}

fn pixels(image: &NSImage) -> Option<(Vec<u8>, (u32, u32))> {
  let all = image.representations();
  let one = all.firstObject()?;
  let (width, height) = (one.pixelsWide(), one.pixelsHigh());
  if width <= 0 || height <= 0 {
    return None;
  }
  let row = width.checked_mul(4)?;
  // SAFETY: AppKit makes room for the pixels itself, and the numbers fit to each other.
  let bits = unsafe {
    NSBitmapImageRep::initWithBitmapDataPlanes_pixelsWide_pixelsHigh_bitsPerSample_samplesPerPixel_hasAlpha_isPlanar_colorSpaceName_bytesPerRow_bitsPerPixel(
      NSBitmapImageRep::alloc(),
      null_mut(),
      width,
      height,
      8,
      4,
      true,
      false,
      NSDeviceRGBColorSpace,
      row,
      32,
    )
  }?;
  // The same room, in which colours now are what the web means by them.
  let bits = bits.bitmapImageRepByRetaggingWithColorSpace(&NSColorSpace::sRGBColorSpace())?;
  let context = NSGraphicsContext::graphicsContextWithBitmapImageRep(&bits)?;
  NSGraphicsContext::saveGraphicsState_class();
  NSGraphicsContext::setCurrentContext(Some(&context));
  let size = NSSize::new(width as f64, height as f64);
  image.drawInRect(NSRect::new(NSPoint::new(0.0, 0.0), size));
  context.flushGraphics();
  NSGraphicsContext::restoreGraphicsState_class();
  let data = bits.bitmapData();
  let length = usize::try_from(row.checked_mul(height)?).ok()?;
  if data.is_null() || bits.bytesPerRow() != row {
    return None;
  }
  // SAFETY: the picture has so many rows of so many bytes, and is there until the end of this.
  let rgba = unsafe { std::slice::from_raw_parts(data, length) }.to_vec();
  Some((rgba, (u32::try_from(width).ok()?, u32::try_from(height).ok()?)))
}
