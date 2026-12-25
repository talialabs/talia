//! The line of a context handoff (`HandoffRow`): where the work came from and where it went,
//! each agent with its sign and the model it worked with.

use rune::{Color, El, col, icon, row, text};
use talia_native_client::acp_registry::instance_icon;
use talia_native_client::context_handoff::{End, Line};
use talia_native_client::wire::ModelSelection;

use crate::app::Main;
use crate::look::{Look, WORK, WORK_MEDIUM};
use crate::{agent_sign, icons};

/// An end of the line, as it is named now.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Named {
    /// The model's short name, else the account's.
    name: String,
    driver: String,
    /// The address of an agent's own icon.
    icon: Option<String>,
    /// The account's letters, colour and name, where the logo alone does not say which it is.
    account: Option<(String, Option<String>, String)>,
}

impl Main {
    /// Where the work came from, and last where it went.
    pub(crate) fn handoff_ends(&self, line: &Line) -> Vec<Named> {
        let ends = line.from.iter().chain([&line.to]);
        ends.map(|end| self.handoff_end(end)).collect()
    }

    fn handoff_end(&self, end: &End) -> Named {
        let entry = self.catalog().list.provider(&end.instance);
        let model = end.model.as_deref().map(str::trim);
        let name = match model.filter(|model| !model.is_empty()) {
            Some(model) => {
                let selection = ModelSelection {
                    instance_id: end.instance.clone(),
                    model: model.to_owned(),
                    options: Vec::new(),
                };
                self.model_name(&selection).to_owned()
            }
            None => entry.map_or_else(|| end.instance.clone(), |entry| entry.name.clone()),
        };
        Named {
            name,
            driver: entry.map_or_else(|| end.instance.clone(), |entry| entry.driver.clone()),
            icon: instance_icon(self.server_config().value(), &end.instance),
            account: agent_sign::account(self, &end.instance).map(|account| {
                let accent = account.accent.map(str::to_owned);
                (account.letters.to_owned(), accent, account.name.to_owned())
            }),
        }
    }
}

fn agent(look: &Look, end: &Named, comma: bool) -> El {
    let claude = end.driver == "claudeAgent";
    let own = agent_sign::at(look, end.icon.as_deref(), 12.0, look.muted);
    let sign = own.unwrap_or_else(|| agent_sign::logo(look, &end.driver, 12.0));
    let account = (end.account.as_ref()).map(|(letters, accent, name)| agent_sign::Account {
        letters,
        accent: accent.as_deref(),
        name,
    });
    let ink = if claude { look.claude } else { look.title };
    row()
        .gap(6.0)
        .items_center()
        .child(agent_sign::beside(look, sign, account, look.window))
        .child(
            text(end.name.clone())
                .font(WORK_MEDIUM)
                .color(ink)
                .wrap_anywhere(),
        )
        .children(comma.then(|| text(",").font(WORK).color(look.muted).ml(-5.0)))
}

/// `ends`: where the work came from, and last where it went.
pub(crate) fn view(look: &Look, ends: &[Named], failed: bool) -> El {
    let ink: Color = if failed { look.failed } else { look.muted };
    let mut said = row()
        .flex_wrap()
        .gap(6.0)
        .items_center()
        .min_w(0.0)
        .grow(1.0)
        .child(text("Context handoff").font(WORK).color(ink));
    let mut route = row().flex_wrap().gap(6.0).items_center().min_w(0.0);
    if failed {
        route = route.opacity(0.7);
    }
    if let Some((to, from)) = ends.split_last() {
        for (at, end) in from.iter().enumerate() {
            route = route.child(agent(look, end, at + 1 < from.len()));
        }
        if !from.is_empty() {
            route = route.child(icon(&icons::ARROW_RIGHT, 12.0).color(ink));
        }
        route = route.child(agent(look, to, false));
    }
    said = said.child(route);
    let line = row()
        .min_h(24.0)
        .gap(6.0)
        .items_start()
        .child(
            row()
                .w(24.0)
                .h(24.0)
                .center()
                .child(icon(&icons::ARROWS_RIGHT_LEFT, 16.0).color(ink)),
        )
        .child(said.min_h(24.0));
    col().key("context-handoff").pt(2.0).pb(10.0).child(line)
}
