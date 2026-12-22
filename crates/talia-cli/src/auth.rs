//! The flags of upstream's `cli/auth.ts` that `talia pair` takes, and the
//! address it prints.

use talia_contracts::AuthEnvironmentScope as Scope;
use talia_prims::Duration;

use crate::failure::Failure;
use crate::spec::Line;

/// The scopes of `--scope`, or the standard ones of a client.
pub(crate) fn scopes(line: &Line) -> Result<Vec<Scope>, Failure> {
    let mut scopes = Vec::new();
    for name in line.all("scope") {
        // `review:write` is only read from old data.
        let scope = serde_json::from_value::<Scope>(name.into())
            .ok()
            .filter(|scope| *scope != Scope::ReviewWrite)
            .ok_or_else(|| Failure::new(format!("Invalid value for flag --scope: \"{name}\".")))?;
        if !scopes.contains(&scope) {
            scopes.push(scope);
        }
    }
    if scopes.is_empty() {
        return Ok(talia_auth::standard_client_scopes());
    }
    Ok(scopes)
}

/// Some thousand years; a time further off is no date.
const FARTHEST: f64 = 1e14;

/// `parseDurationInput`, in milliseconds: `5m` and its kin, or Effect's
/// `15 minutes`.
fn duration(text: &str) -> Option<i64> {
    let text = text.trim();
    let digits = text.find(|c: char| !c.is_ascii_digit()).unwrap_or(0);
    let (amount, unit) = text.split_at(digits);
    let unit = match unit.to_ascii_lowercase().as_str() {
        "ms" => Some("millis"),
        "s" => Some("seconds"),
        "m" => Some("minutes"),
        "h" => Some("hours"),
        "d" => Some("days"),
        "w" => Some("weeks"),
        _ => None,
    };
    let long = match unit {
        Some(unit) if !amount.is_empty() => format!("{amount} {unit}"),
        _ => text.to_owned(),
    };
    let millis = Duration::parse(&long)?.as_millis();
    #[allow(clippy::cast_possible_truncation)]
    (millis.abs() < FARTHEST).then_some(millis as i64)
}

/// `--ttl`, in milliseconds.
pub(crate) fn ttl(line: &Line) -> Result<Option<i64>, Failure> {
    let Some(text) = line.get("ttl") else {
        return Ok(None);
    };
    duration(text).map(Some).ok_or_else(|| {
        Failure::new("Invalid duration. Use values like 5m, 1h, 30d, or 15 minutes.")
    })
}

/// `--label`. A blank one counts as none: the clients refuse a link or a session
/// that has one, and with it the whole list it is in.
pub(crate) fn label(line: &Line) -> Option<String> {
    let label = line.get("label").map(talia_prims::js::trim);
    label.filter(|label| !label.is_empty()).map(str::to_owned)
}

/// The `/pair` address of a server that carries `code` (`buildPairingUrl`):
/// whatever else `connection` asks for stays.
pub(crate) fn pairing_url(connection: &str, code: &str) -> Option<String> {
    let mut url = url::Url::parse(connection).ok()?;
    url.set_path("/pair");
    let kept: Vec<(String, String)> = url
        .query_pairs()
        .filter(|(name, _)| name != "token")
        .map(|(name, value)| (name.into_owned(), value.into_owned()))
        .collect();
    url.set_query(None);
    if !kept.is_empty() {
        url.query_pairs_mut().extend_pairs(kept);
    }
    // After the `#` it is not sent to any server.
    let fragment = url::form_urlencoded::Serializer::new(String::new())
        .append_pair("token", code)
        .finish();
    url.set_fragment(Some(&fragment));
    Some(url.into())
}

#[cfg(test)]
mod tests {
    use serde_json::Value;

    use super::*;

    #[test]
    fn durations_and_addresses_are_upstream_s() {
        let expected: Value =
            serde_json::from_str(include_str!("../tests/upstream/expected.json")).unwrap();
        for case in expected["durations"].as_array().unwrap() {
            let text = case["text"].as_str().unwrap();
            assert_eq!(duration(text), case["millis"].as_i64(), "{text:?}");
        }
        for case in expected["urls"].as_array().unwrap() {
            let (address, code) = (case["address"].as_str(), case["code"].as_str());
            let url = pairing_url(address.unwrap(), code.unwrap());
            assert_eq!(url.as_deref(), case["url"].as_str());
        }
    }
}
