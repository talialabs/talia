//! Whether `T3CODE_FEATURE_FLAGS` has the web app show secret providers
//! (upstream `shared/FeatureFlags.ts`).

const TRUE: [&str; 5] = ["true", "yes", "on", "1", "y"];
const FALSE: [&str; 5] = ["false", "no", "off", "0", "n"];

/// The `secret_providers` flag of a `name,name=value` list. A later entry
/// wins, and one bad value of any switch turns every flag off.
pub(crate) fn secret_providers(list: Option<&str>) -> bool {
    let mut switches = [("secret_providers", None), ("home_widgets", None)];
    for entry in list.unwrap_or_default().split(',') {
        let (name, value) = entry.split_once('=').unwrap_or((entry, "true"));
        let name = talia_prims::js::trim(name);
        if let Some((_, held)) = switches.iter_mut().find(|(known, _)| *known == name) {
            // An empty value is as good as none.
            let value = talia_prims::js::trim(value);
            *held = (!value.is_empty()).then_some(value);
        }
    }
    let bad = |value: &str| !TRUE.contains(&value) && !FALSE.contains(&value);
    if switches.iter().any(|(_, value)| value.is_some_and(bad)) {
        return false;
    }
    switches[0].1.is_some_and(|value| TRUE.contains(&value))
}

#[cfg(test)]
mod tests {
    use serde_json::Value;

    #[test]
    fn reads_the_flag_as_upstream_does() {
        let recorded: Value =
            serde_json::from_str(include_str!("../tests/upstream/expected-definitions.json"))
                .unwrap();
        let flags = recorded["flags"].as_array().unwrap();
        assert!(flags.len() > 10);
        for case in flags {
            let on = super::secret_providers(case[0].as_str());
            assert_eq!(on, case[1].as_bool().unwrap(), "{}", case[0]);
        }
    }
}
