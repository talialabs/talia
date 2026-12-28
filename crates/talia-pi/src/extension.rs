//! The extension every Pi loads, with talia's names. `data/t3-mcp-extension.ts`
//! stays as upstream wrote it; what differs here is done to it when it is first
//! needed.

use std::sync::LazyLock;

/// `PI_T3_MCP_EXTENSION_SOURCE`: Supervised mode asks through it, and the
/// server's own tools come with it.
const RECORDED: &str = include_str!("../data/t3-mcp-extension.ts");

/// What the names alone do not change. Upstream registers every tool a second
/// time under the name that Pi itself makes of `t3-code`, so that no server of
/// the person's gets it. Pi leaves `talia` as it is: the one name is enough,
/// and the place of the second is taken by the name of before. A model that
/// still calls that one, as it reads it in an older thread, calls the tool.
const CHANGES: [(&str, &str); 4] = [
    (
        r#"const ALIAS_PREFIX = "mcp__talia__";"#,
        r#"const ALIAS_PREFIX = "mcp__t3-code__";
  const currentName = (name: string) =>
    Object.hasOwn(piOldToolNames, name) ? piOldToolNames[name] : name;"#,
    ),
    (
        r#"supportsExposure ? ["mcp__talia__", ALIAS_PREFIX] : ["mcp__talia__"]"#,
        r#"["mcp__talia__"]"#,
    ),
    (
        r#""mcp__talia__" + part.name.slice(ALIAS_PREFIX.length)"#,
        r#""mcp__talia__" + currentName(part.name.slice(ALIAS_PREFIX.length))"#,
    ),
    // `WHOSE_TOOLS`, beside the names of the tools, and `ASK_ANY`.
    (
        "    const instructions =\n      orchestration +",
        "    const instructions =\n      piWhoseTools +\n      \"\\n\\n\" +\n      piAsking +\n      \"\\n\\n\" +\n      orchestration +",
    ),
];

static EXTENSION: LazyLock<String> = LazyLock::new(|| {
    let mut source = talia_agent_names::text(RECORDED).into_owned();
    for (from, to) in CHANGES {
        source = source.replacen(from, to, 1);
    }
    let renamed: serde_json::Map<_, _> = talia_agent_names::tools()
        .filter(|(stored, shown)| stored != shown)
        .map(|(stored, shown)| (stored.to_owned(), shown.into()))
        .collect();
    let renamed = talia_json::stringify(&renamed.into());
    source.push_str(&format!(
        "\nconst piOldToolNames: Record<string, string> = {renamed};\nconst piWhoseTools = {};\n\
         const piAsking = {};\n",
        talia_json::stringify(&talia_agent_names::WHOSE_TOOLS.into()),
        talia_json::stringify(&talia_agent_names::ASK_ANY.into()),
    ));
    source
});

pub(crate) fn source() -> &'static str {
    &EXTENSION
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_change_still_finds_its_place() {
        let named = talia_agent_names::text(RECORDED);
        for (from, _) in CHANGES {
            assert_eq!(named.matches(from).count(), 1, "{from}");
        }
    }

    #[test]
    fn the_words_have_no_old_name() {
        // Only where calls of an older thread are turned into the new ones.
        let old = [
            r#"const ALIAS_PREFIX = "mcp__t3-code__";"#,
            "piOldToolNames",
        ];
        for line in source().lines() {
            if old.iter().any(|it| line.contains(it)) {
                continue;
            }
            // Pi's own process reads these, no model does.
            let words = line.replace("t3code/no-global", "");
            assert_eq!(talia_agent_names::old_name(&words), None, "{line}");
        }
    }
}
