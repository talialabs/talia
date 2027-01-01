//! The details of one model (`UsageModelDialog`): what it cost and took over the span, by day or
//! hour, by type and by speed.

use rune::{El, Tx, col, row, text};
use talia_native_client::usage::{self, Model, Segment, Usage};
use talia_native_parts::button::Variant;
use talia_native_parts::dialog::Dialog;

use crate::app::usage::{ChartOf, Metric};
use crate::app::usage_many::Totals;
use crate::app::{App, Main};
use crate::icons;
use crate::look::{Look, SMALL_MEDIUM, TINY, TITLE};
use crate::starts_view::foot;
use crate::usage_chart::chart;
use crate::usage_view::{mark, older, share_bar};

/// `max-w-3xl`.
const WIDE: f32 = 768.0;

/// Over the page, while a model is picked that the shown figures still have.
pub fn dialog(app: &App, look: &Look, main: &Main, shown: &Totals) -> Option<El> {
    let picked = main.usage.picked()?;
    let model = shown
        .usage
        .models
        .iter()
        .find(|one| one.provider == picked.provider && one.name == picked.name)?;
    let close = |app: &mut App| {
        if let Some(main) = app.main_mut() {
            main.close_usage_model();
        }
    };
    let share =
        (!model.cost_unknown()).then(|| format!("{} of cost", usage::percent(model.cost_share)));
    let words = match share {
        Some(share) => format!("{} \u{b7} {share}", model.provider.label()),
        None => model.provider.label().to_owned(),
    };
    let data = app.usage_of_model(picked.provider, &picked.name);
    let shared = Dialog::new(
        "usage-model-backdrop",
        "usage-model",
        model.name.as_str(),
        close,
    )
    .wide(WIDE)
    .sign(mark(look, model.provider, 20.0))
    .words(words)
    .body([body(look, main, shown, &data, model)])
    .foot([price(look, model)])
    .bare()
    .cross("usage-model-close", &icons::CLOSE)
    // Not "Set price": the second Return on the row would open the prices and add one.
    .begins_at_cross()
    .closes_outside(true);
    let shared = match unpriced(look, model) {
        Some(unpriced) => shared.left(unpriced),
        None => shared,
    };
    Some(shared.build(look.paint()))
}

/// How much of it has no price.
fn unpriced(look: &Look, model: &Model) -> Option<El> {
    (model.unpriced_tokens > 0.0).then(|| {
        let count = usage::tokens(model.unpriced_tokens);
        let words = if (model.unpriced_tokens - 1.0).abs() < 0.5 {
            format!("{count} token has no known price")
        } else {
            format!("{count} tokens have no known price")
        };
        text(words)
            .key("usage-model-unpriced")
            .font(SMALL_MEDIUM)
            .color(look.muted)
            .wrap()
            .shrink()
            .min_w(0.0)
    })
}

fn price(look: &Look, model: &Model) -> El {
    let name = model.name.clone();
    let open = move |app: &mut App, _: &mut Tx| {
        if let Some(main) = app.main_mut() {
            main.open_prices(Some(&name));
        }
    };
    let (key, words) = ("usage-model-set-price", "Set price");
    foot(look, key, words, Variant::Secondary, false, open)
        .label(format!("Set price for {}", model.name))
}

fn body(look: &Look, main: &Main, shown: &Totals, data: &Usage, model: &Model) -> El {
    let unknown = model.cost_unknown();
    let stat = |label: &str, value: String| {
        col()
            .role("group")
            .label(format!("{label}: {value}"))
            .grow(1.0)
            .min_w(120.0)
            .gap(2.0)
            .child(text(label).font(TINY).color(look.muted))
            .child(text(value).font(TITLE).color(look.title))
    };
    let cost = if unknown {
        "Unpriced".to_owned()
    } else {
        usage::usd(model.cost)
    };
    let stats = row()
        .flex_wrap()
        .gap(24.0)
        .child(stat("Cost", cost))
        .child(stat("Tokens", usage::tokens(model.tokens.total())))
        .children(
            model
                .cost_per_million()
                .map(|value| stat("Per 1M tokens", usage::usd(value))),
        )
        .children(
            model
                .cache_hit()
                .map(|value| stat("Cache hit", usage::percent(value))),
        );
    // Unpriced cost is unknown, not zero, so its trend shows tokens.
    let metric = if unknown {
        Metric::Tokens
    } else {
        main.usage.metric
    };
    let trend = chart(
        look,
        ChartOf::Model,
        &shown.window,
        data,
        &[model.provider],
        metric,
        { main.usage.model_hovered }.map(|at| (at, main.usage.model_pointer)),
    );

    let mut bars: Vec<El> = Vec::new();
    if !unknown {
        bars.extend(share_bar(
            look,
            "Cost by type",
            &data.cost_types(),
            Metric::Cost,
            None,
        ));
    }
    bars.extend(share_bar(
        look,
        "Tokens by type",
        &data.token_types(),
        Metric::Tokens,
        None,
    ));
    let speeds = data.speeds();
    if speeds.iter().skip(1).any(|one: &Segment| one.value > 0.0) {
        let premium = text(format!("Premium {}", usage::usd(data.speed_premium)))
            .font(TINY)
            .color(look.muted);
        bars.extend(share_bar(
            look,
            "Cost by speed",
            &speeds,
            Metric::Cost,
            Some(premium),
        ));
    }

    col()
        .key("usage-model-content")
        .gap(28.0)
        .child(older(stats.key("usage-model-stats"), shown))
        .child(older(trend, shown))
        .child(older(
            row()
                .key("usage-model-shares")
                .flex_wrap()
                .gap(32.0)
                .items_start()
                .children(bars),
            shown,
        ))
}
