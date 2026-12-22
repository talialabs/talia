//! Whether an account has used up what a model spends
//! (`exhaustedUsageWindow`, `shared/usageLimits.ts`).

use talia_contracts::{ServerProvidersItem, ServerProvidersItemUsageLimitsWindowsItem as Window};
use talia_prims::Zone;
use talia_prims::datetime::date_parse_in;
use talia_prims::js;

const SCOPED: &str = "seven_day_";

/// `scopeToken`
fn token(name: &str) -> String {
    let mut out = String::new();
    for char in js::to_lower_case(name).chars() {
        if char.is_ascii_lowercase() || char.is_ascii_digit() {
            out.push(char);
        } else if !out.ends_with('_') {
            out.push('_');
        }
    }
    out
}

/// `windowLimitsModel`: a weekly allowance of one model blocks only that model.
fn limits_model(window: &Window, model: &str) -> bool {
    { window.id.strip_prefix(SCOPED) }.is_none_or(|scope| token(model).contains(scope))
}

fn names(list: Option<&Option<Vec<talia_contracts::TrimmedNonEmptyString>>>, name: &str) -> bool {
    { list.and_then(Option::as_ref) }.is_none_or(|list| list.iter().any(|it| it.as_str() == name))
}

/// The allowance that keeps `model` from answering at `now` (milliseconds).
#[must_use]
pub fn exhausted_usage_window<'a>(
    provider: &'a ServerProvidersItem,
    now: i64,
    model: &str,
) -> Option<&'a Window> {
    let limits = provider.usage_limits.as_ref()?.as_ref()?;
    let driver = provider.driver.as_str();
    let all = || limits.windows.iter();
    let has = |id: &str| all().any(|window| window.id.as_str() == id);
    // Credits, and Claude's cap on extra spending, count only without a plan.
    let beside_the_plan = match driver {
        "codex" if has("primary") || has("secondary") => "individual",
        "claudeAgent" if has("five_hour") || has("seven_day") => "monthly_spend",
        _ => "",
    };
    let vendor = model.split('/').next().unwrap_or_default();
    let is_shut = |window: &Window| {
        let resets = window.resets_at.as_ref().and_then(Option::as_deref);
        { resets.and_then(|at| date_parse_in(at, &Zone::utc())) }.is_none_or(|at| at > now)
    };
    let mut exhausted = all().filter(|window| {
        window.id.as_str() != beside_the_plan
            && window.used_percent.get() >= 100.0
            && names(window.model_ids.as_ref(), model)
            && names(window.provider_ids.as_ref(), vendor)
            && is_shut(window)
    });
    match driver {
        "claudeAgent" => exhausted.find(|window| limits_model(window, model)),
        "cursor" => {
            let exhausted: Vec<_> = exhausted.collect();
            let of = |id: &str| { exhausted.iter().copied() }.find(|it| it.id.as_str() == id);
            let (api, auto) = (of("apiPercentUsed"), of("autoPercentUsed"));
            let is_split = has("apiPercentUsed") && has("autoPercentUsed");
            let total = of("totalPercentUsed").filter(|_| !is_split);
            let own = ["auto", "default", "grok", "composer"];
            let is_own = own.iter().any(|name| model.starts_with(name));
            total.or(if is_own { auto.and(api) } else { api })
        }
        "antigravity" => {
            // A saved default is another name of the model it stands for.
            let mut models = provider.models.iter().flatten();
            let aliased = models.find(|entry| names_alias(entry, model));
            let slug = aliased.map_or(model, |entry| entry.slug.as_str());
            let family = slug.split_once('-').map(|(family, _)| family);
            let family = family.filter(|it| matches!(*it, "gemini" | "claude" | "gpt"));
            exhausted.find(|window| {
                let pool = window.id.split_once('-').map(|(pool, _)| pool);
                match (pool.filter(|it| matches!(*it, "gemini" | "3p")), family) {
                    (Some(pool), Some(family)) => (pool == "gemini") == (family == "gemini"),
                    _ => true,
                }
            })
        }
        "opencode" => exhausted
            .find(|window| !window.id.starts_with("go_") || model.starts_with("opencode-go/")),
        _ => exhausted.next(),
    }
}

fn names_alias(entry: &talia_contracts::ServerProviderModel, model: &str) -> bool {
    let aliases = entry.aliases.as_ref().and_then(Option::as_ref);
    aliases.is_some_and(|aliases| aliases.iter().any(|it| it.as_str() == model))
}
