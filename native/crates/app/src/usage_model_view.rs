//! The details of one model (`UsageModelDialog`): what it cost and took over the span, by day or
//! hour, by type and by speed.

use rune::{Color, El, ScrollSpec, col, el, icon, row, text};
use rune_kit::ButtonVariant;
use talia_native_client::usage::{self, Model, Segment, Usage};

use crate::app::usage::{ChartOf, Metric};
use crate::app::usage_many::Totals;
use crate::app::{App, Main};
use crate::icons;
use crate::look::{Look, SMALL_MEDIUM, TINY, TITLE};
use crate::sign_in_view::button;
use crate::usage_chart::chart;
use crate::usage_view::{mark, share_bar};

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
    let panel = col()
        .key("usage-model")
        .role("dialog")
        .label(model.name.as_str())
        .w_full()
        .max_w(768.0)
        .min_h(0.0)
        .radius(14.0)
        .fill(look.raised)
        .border(1.0, look.line)
        .box_shadow(look.raised_shadow)
        .modal(true, close)
        .child(
            head(look, model).child(el().grow(1.0)).child(
                el().key("usage-model-close")
                    .size(28.0, 28.0)
                    .radius(7.0)
                    .center()
                    .role("button")
                    .focusable(true)
                    .label("Close")
                    .hover_fill(look.hover)
                    .child(icon(&icons::CLOSE, 14.0).color(look.muted))
                    .on_press(close),
            ),
        )
        .child(body(
            look,
            main,
            shown,
            &app.usage_of_model(picked.provider, &picked.name),
            model,
        ));
    Some(
        col()
            .key("usage-model-backdrop")
            .absolute(0.0, 0.0)
            .w_full()
            .h_full()
            .items_center()
            .justify_center()
            .px(24.0)
            .py(32.0)
            .fill(Color::BLACK.alpha(0.2))
            .hit()
            .child(panel),
    )
}

fn head(look: &Look, model: &Model) -> El {
    let share =
        (!model.cost_unknown()).then(|| format!("{} of cost", usage::percent(model.cost_share)));
    row()
        .px(20.0)
        .pt(16.0)
        .gap(10.0)
        .items_start()
        .child(
            row()
                .h(22.0)
                .items_center()
                .child(mark(look, model.provider, 20.0)),
        )
        .child(
            col()
                .min_w(0.0)
                .gap(2.0)
                .child(
                    text(model.name.as_str())
                        .role("heading")
                        .font(TITLE)
                        .color(look.title)
                        .truncate(),
                )
                .child(text(model.provider.label()).font(TINY).color(look.muted))
                .children(share.map(|words| text(words).font(TINY).color(look.muted))),
        )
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

    let unpriced = (model.unpriced_tokens > 0.0).then(|| {
        let count = usage::tokens(model.unpriced_tokens);
        let words = if (model.unpriced_tokens - 1.0).abs() < 0.5 {
            format!("{count} token has no known price")
        } else {
            format!("{count} tokens have no known price")
        };
        let name = model.name.clone();
        let set = button(
            look,
            "usage-model-set-price",
            "Set price",
            ButtonVariant::Neutral,
            false,
            move |main| {
                main.open_prices(Some(&name));
            },
        );
        row()
            .key("usage-model-unpriced-row")
            .gap(12.0)
            .items_center()
            .child(
                text(words)
                    .key("usage-model-unpriced")
                    .font(SMALL_MEDIUM)
                    .color(look.muted),
            )
            .child(el().grow(1.0))
            .child(set)
    });
    col()
        .key("usage-model-content")
        .min_h(0.0)
        .scroll(ScrollSpec {
            stick_bottom: false,
        })
        .child(
            col()
                .px(20.0)
                .pt(20.0)
                .pb(20.0)
                .gap(28.0)
                .child(stats.key("usage-model-stats"))
                .child(trend)
                .child(
                    row()
                        .key("usage-model-shares")
                        .flex_wrap()
                        .gap(32.0)
                        .items_start()
                        .children(bars),
                )
                .children(unpriced),
        )
}
