//! What a report is about: a tool of this server, a `t3` command, or
//! `general` (`resolveFeedbackSubject`).

const COMMANDS: &str = "|t3|t3 help|t3 serve|t3 app|t3 pair|t3 auth|t3 auth connect-device|\
t3 auth connect-device approve|t3 auth connect-device list|t3 auth connect-device revoke|\
t3 auth pairing|t3 auth pairing create|t3 auth pairing list|t3 auth pairing revoke|\
t3 auth session|t3 auth session issue|t3 auth session list|t3 auth session revoke|\
t3 environment|t3 environment name|t3 environment link|t3 environment list|\
t3 environment unlink|t3 mcp|t3 mcp url|t3 browser|t3 browser open|t3 browser setup|\
t3 project|t3 project add|t3 project remove|t3 project rename|t3 thread|t3 thread list|\
t3 thread start|t3 thread send|t3 thread show|t3 thread configure|t3 usage|\
t3 usage limits|t3 usage tokens|t3 usage cost|t3 feedback|t3 feedback list|t3 workflow|\
t3 workflow start|t3 workflow list|t3 workflow show|t3 workflow resume|\
t3 workflow cancel|t3 workflow signal|t3 workflow withdraw|t3 workflow questions|\
t3 workflow hooks|t3 workflow store|t3 workflow store list|t3 workflow store set|\
t3 workflow store delete|t3 up|t3 status|t3 service|t3 service install|\
t3 service restart|t3 service uninstall|t3 service status|t3 service protect|t3 update|\
t3 install|t3 uninstall|t3 theme|t3 theme set|t3 theme clear|t3 theme show|t3 trace|\
t3 trace summary|t3 doctor|t3 policy|t3 policy show|t3 policy check|\
t3 policy templates|t3 policy settings|t3 triage|t3 connect|t3 connect link|\
t3 connect login|t3 connect logout|t3 connect publish|t3 connect request|\
t3 connect request status|t3 connect request cancel|t3 connect status|\
t3 connect unlink|";

/// What harnesses put before the name of one of this server's tools.
const PREFIX: &str = r"^(?:mcp[-_]{1,2})?t3[-_]?code(?:[-_]direct)?(?:_{1,2}|[.:\/]|\s*·\s*)";

/// The bare name of one of `tools`, however a harness prefixed it.
pub(crate) fn tool_of(name: &str, tools: &[String]) -> Option<String> {
    let has = |wanted: &str| tools.iter().any(|tool| tool == wanted);
    let prefix = regress::Regex::with_flags(PREFIX, "iu").ok()?;
    let bare = match prefix.find(name) {
        Some(found) => &name[found.end()..],
        None => name,
    };
    if has(bare) {
        return Some(bare.to_owned());
    }
    // OpenCode 2 prefixes tools with `t3-code-<thread>_`: the longest name wins.
    let start = name.get(..8)?;
    if !start.eq_ignore_ascii_case("t3-code-") {
        return None;
    }
    let ends = tools.iter().filter(|tool| {
        name.strip_suffix(tool.as_str())
            .is_some_and(|rest| rest.ends_with('_'))
    });
    ends.max_by_key(|tool| tool.len()).cloned()
}

pub(crate) fn resolve(value: &str, tools: &[String]) -> String {
    let subject = talia_prims::js::trim(value);
    if !subject.is_empty() && COMMANDS.split('|').any(|it| it == subject) {
        return subject.to_owned();
    }
    tool_of(subject, tools).unwrap_or_else(|| "general".to_owned())
}
