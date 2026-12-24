use blitz_dom::util::ToColorColor as _;
use style::color::AbsoluteColor;
pub(crate) use style::computed_values::filter::single_value::T as StyloFilter;

use anyrender::filters::{Filter, FilterEffect};
use kurbo::Rect;

/// A filter's region that clips nothing: the painter clips the blurred edge away at the left and
/// the top of a smaller one, and the layer has a clip of its own.
pub(crate) const EVERYWHERE: Rect = Rect::new(-100_000.0, -100_000.0, 100_000.0, 100_000.0);

/// `scale` is how many of the scene's pixels a CSS pixel has.
pub(crate) fn convert_filters(filters: &[StyloFilter], scale: f64) -> Option<Filter> {
    if filters.is_empty() {
        return None;
    }

    Some(Filter::linear_list(
        filters
            .iter()
            .filter_map(|filter| convert_single_filter(filter, scale as f32)),
        EVERYWHERE,
    ))
}

fn convert_single_filter(filter: &StyloFilter, scale: f32) -> Option<FilterEffect> {
    Some(match filter {
        StyloFilter::Blur(radius) => FilterEffect::blur(radius.px() * scale),
        StyloFilter::Brightness(amount) => FilterEffect::brightness(amount.0),
        StyloFilter::Contrast(amount) => FilterEffect::contrast(amount.0),
        StyloFilter::Grayscale(amount) => FilterEffect::grayscale(amount.0),
        StyloFilter::HueRotate(angle) => FilterEffect::hue_rotate(angle.radians()),
        StyloFilter::Invert(amount) => FilterEffect::invert(amount.0),
        StyloFilter::Opacity(amount) => FilterEffect::opacity(amount.0),
        StyloFilter::Saturate(amount) => FilterEffect::saturate(amount.0),
        StyloFilter::Sepia(amount) => FilterEffect::sepia(amount.0),
        StyloFilter::DropShadow(shadow) => FilterEffect::drop_shadow(
            shadow.horizontal.px() * scale,
            shadow.vertical.px() * scale,
            // A shadow's blur is twice the standard deviation.
            shadow.blur.px() * scale / 2.0,
            // TODO: pass in correct currentColor
            shadow
                .color
                .resolve_to_absolute(&AbsoluteColor::BLACK)
                .as_color_color(),
        ),
        StyloFilter::Url(_) => return None,
    })
}
