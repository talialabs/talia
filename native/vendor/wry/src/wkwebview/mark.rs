//! talia's: an agent's pointer on the page of a tab. It is the page's own view that has it, and it takes
//! no press: one of the person's at the same place goes to the page below.

use std::cell::Cell;

use objc2::rc::Retained;
use objc2::runtime::Bool;
use objc2::{DefinedClass, MainThreadMarker, MainThreadOnly, define_class, msg_send};
use objc2_app_kit::{NSBezierPath, NSColor, NSLineCapStyle, NSLineJoinStyle, NSView};
use objc2_foundation::{NSObjectProtocol, NSPoint, NSRect, NSSize};

/// An agent's pointer. The colours are sRGB's red, green and blue.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Mark {
  /// Where its tip is, in points from the upper left corner of the page's view.
  pub at: (f64, f64),
  pub opacity: f64,
  /// With a ring around the tip.
  pub presses: bool,
  pub fill: [f64; 3],
  pub line: [f64; 3],
}

impl Mark {
  /// What is drawn of it is the same, wherever it is.
  fn looks_as(&self, other: &Self) -> bool {
    (self.presses, self.fill, self.line) == (other.presses, other.fill, other.line)
  }
}

/// How large the view is: the ring, and the arrow in it.
const SIDE: f64 = 26.0;
/// Where the ring's middle, the tip, is in it.
const TIP: f64 = 9.0;
/// The icon's own square is 16 points large, and is drawn 18 large.
const SCALE: f64 = 18.0 / 16.0;

define_class!(
  // SAFETY: a view may be made one of, and this one has no `Drop`.
  #[unsafe(super(NSView))]
  #[thread_kind = MainThreadOnly]
  #[name = "TaliaTabMark"]
  #[ivars = Cell<Mark>]
  pub(super) struct Shown;

  unsafe impl NSObjectProtocol for Shown {}

  impl Shown {
    #[unsafe(method(isFlipped))]
    fn is_flipped(&self) -> Bool {
      Bool::YES
    }

    /// Nothing that is pressed, dragged or scrolled is for it.
    #[unsafe(method(hitTest:))]
    fn is_hit(&self, _at: NSPoint) -> *mut NSView {
      std::ptr::null_mut()
    }

    #[unsafe(method(drawRect:))]
    fn draws(&self, _part: NSRect) {
      let mark = self.ivars().get();
      if mark.presses {
        let ring = NSRect::new(NSPoint::new(0.0, 0.0), NSSize::new(2.0 * TIP, 2.0 * TIP));
        colour(mark.line, 0.25).setFill();
        NSBezierPath::bezierPathWithOvalInRect(ring).fill();
      }
      // The icon "POINTER" of the app.
      let arrow = NSBezierPath::bezierPath();
      arrow.moveToPoint(NSPoint::new(TIP, TIP));
      for (x, y) in [(4.25, 11.0), (1.6, -4.65), (4.65, -1.6)] {
        arrow.relativeLineToPoint(NSPoint::new(x * SCALE, y * SCALE));
      }
      arrow.closePath();
      arrow.setLineWidth(1.25 * SCALE);
      arrow.setLineCapStyle(NSLineCapStyle::Round);
      arrow.setLineJoinStyle(NSLineJoinStyle::Round);
      colour(mark.fill, 1.0).setFill();
      arrow.fill();
      colour(mark.line, 1.0).setStroke();
      arrow.stroke();
    }
  }
);

fn colour([red, green, blue]: [f64; 3], alpha: f64) -> Retained<NSColor> {
  NSColor::colorWithSRGBRed_green_blue_alpha(red, green, blue, alpha)
}

impl Shown {
  fn new(mtm: MainThreadMarker, mark: Mark) -> Retained<Self> {
    let this = mtm.alloc::<Self>().set_ivars(Cell::new(mark));
    let frame = NSRect::new(NSPoint::new(0.0, 0.0), NSSize::new(SIDE, SIDE));
    // SAFETY: how every view is made.
    unsafe { msg_send![super(this), initWithFrame: frame] }
  }

  /// Has `page` show this mark, or none. `shown` keeps the view for it.
  pub(super) fn on(page: &NSView, shown: &mut Option<Retained<Self>>, mark: Option<Mark>) {
    let Some(mark) = mark else {
      if let Some(shown) = shown {
        shown.setHidden(true);
      }
      return;
    };
    let view = shown.get_or_insert_with(|| {
      let view = Self::new(page.mtm(), mark);
      page.addSubview(&view);
      view
    });
    if !view.ivars().replace(mark).looks_as(&mark) {
      view.setNeedsDisplay(true);
    }
    view.setAlphaValue(mark.opacity);
    view.setFrameOrigin(NSPoint::new(mark.at.0 - TIP, mark.at.1 - TIP));
    view.setHidden(false);
  }
}
