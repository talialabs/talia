//! The conditions a request has to meet (`webhookFilter.ts`). A null value
//! counts as missing, as a placeholder shows it.

use serde_json::Value;
use talia_contracts_rpc::{
    ScheduledTaskWebhookFilter as Filter, ScheduledTaskWebhookFilterVariant0Op as Op,
};

use super::template::{Request, Resolver, digits, has_wildcard};

fn scalar(value: &Value) -> Option<String> {
    match value {
        Value::String(text) => Some(digits(text).unwrap_or(text).to_owned()),
        Value::Bool(_) | Value::Number(_) => Some(talia_json::stringify(value)),
        _ => None,
    }
}

fn text_matches(filter: &Filter, text: &str) -> bool {
    match filter {
        Filter::Variant0(filter) => match filter.op {
            Op::Equals => text == filter.value,
            Op::NotEquals => text != filter.value,
            Op::StartsWith => text.starts_with(&filter.value),
        },
        Filter::Variant1(filter) => filter.value.iter().any(|value| value == text),
        Filter::Variant2(_) => true,
    }
}

fn path(filter: &Filter) -> &str {
    match filter {
        Filter::Variant0(filter) => filter.path.as_str(),
        Filter::Variant1(filter) => filter.path.as_str(),
        Filter::Variant2(filter) => filter.path.as_str(),
    }
}

/// With a `[]` in its path, `equals`, `in` and `startsWith` pass when any
/// element does, `notEquals` only when none equals the value, and `exists` when
/// the list has an element.
fn matches(filter: &Filter, value: Option<&Value>) -> bool {
    let exists = matches!(filter, Filter::Variant2(_));
    if let Some(Value::Array(list)) = value
        && has_wildcard(path(filter))
    {
        if exists {
            return list.iter().any(|element| !element.is_null());
        }
        let mut texts = list.iter().filter_map(scalar);
        return match filter {
            Filter::Variant0(one) if one.op == Op::NotEquals => {
                texts.all(|text| text != one.value)
            }
            _ => texts.any(|text| text_matches(filter, &text)),
        };
    }
    if exists {
        return value.is_some_and(|value| !value.is_null());
    }
    value
        .and_then(scalar)
        .is_some_and(|text| text_matches(filter, &text))
}

/// Why the first filter the request fails did, in the words the delivery log
/// shows; `None` when all pass. Filters are numbered from 1, as the form lists
/// them.
pub(crate) fn failed(filters: &[Filter], request: &Request) -> Option<String> {
    if filters.is_empty() {
        return None;
    }
    let resolver = Resolver::new(request);
    filters.iter().enumerate().find_map(|(index, filter)| {
        let value = resolver.resolve(path(filter));
        (!matches(filter, value.as_ref()))
            .then(|| format!("Filter {} ({}) did not match.", index + 1, path(filter)))
    })
}
