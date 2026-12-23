//! The last section of Settings, Tools: the tools Codex was told to always allow, folded away.

use rune::{El, col, el, icon, row, text};
use rune_kit::ButtonVariant;
use talia_native_client::tools::{self, Approval};

use super::{attention, saying};
use crate::app::{App, Main};
use crate::icons;
use crate::look::{Look, TINY, TITLE};
use crate::settings_page::card;
use crate::sign_in_view::button;

pub(super) fn remembered(look: &Look, main: &Main) -> Option<El> {
    let approvals = main.codex_approvals();
    if approvals.is_empty() {
        return None;
    }
    let open = main.codex_approvals_open();
    let count = format!("{} always allowed", approvals.len());
    let chevron = if open {
        &icons::CHEVRON_DOWN
    } else {
        &icons::CHEVRON
    };
    let head = row()
        .key("approvals-head")
        .role("button")
        .label(format!("talia tools, {count}"))
        .focusable(true)
        .expanded(open)
        .h(44.0)
        .px(16.0)
        .gap(8.0)
        .radius(12.0)
        .items_center()
        .hover_fill(look.hover)
        .child(icon(chevron, 12.0).color(look.muted))
        .child(text("talia tools").font(TITLE).color(look.text))
        .child(
            text(count)
                .font(TINY)
                .color(look.muted)
                .grow(1.0)
                .truncate(),
        )
        .on_press(|app: &mut App| {
            if let Some(main) = app.main_mut() {
                main.toggle_codex_approvals();
            }
        });
    let mut rows = vec![head];
    if open {
        rows.extend(approvals.iter().map(|one| approval(look, main, one)));
        let every = approvals.clone();
        let reset = button(
            look,
            "approvals-reset",
            "Reset all",
            ButtonVariant::Ghost,
            false,
            move |main| main.revoke_codex_approvals(&every),
        );
        rows.push(
            row()
                .key("approvals-foot")
                .px(16.0)
                .py(8.0)
                .child(el().grow(1.0))
                .child(reset),
        );
    }
    Some(col().key("mcp-approvals").pt(4.0).child(card(look, rows)))
}

fn approval(look: &Look, main: &Main, one: &Approval) -> El {
    let checkout = attention::checkout(main, &one.project);
    let provider = tools::provider_name(main.server_config().settings(), &one.instance);
    let named = format!("Revoke approval for {}, {checkout}, {provider}", one.tool);
    let revoked = vec![one.clone()];
    let revoke = button(
        look,
        "approval-revoke",
        "Revoke",
        ButtonVariant::Neutral,
        false,
        move |main| main.revoke_codex_approvals(&revoked),
    )
    .label(named);
    let about = row()
        .key("approval-of")
        .gap(8.0)
        .child(text(checkout).font(TINY).color(look.muted).truncate())
        .child(text(provider).font(TINY).color(look.muted));
    saying(look, &one.tool, Some(about), Some(revoke)).key(format!(
        "approval-{}-{}-{}-{}",
        one.project, one.instance, one.server, one.tool
    ))
}
