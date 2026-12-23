//! Giving an agent in another app this server's MCP URL: the apps, what each takes, and what the
//! agent may do. As the web app's `mcp/mcpApps.ts` and `mcp/UseInAnotherAppDialog.tsx` have them,
//! with talia's name where the web app has its own. No logos: the brands' pictures are not ours.
//!
//! The web app's app links (`grokbot://`) are not here: a link with a scheme of its own is not
//! opened, so the app's page on the web is.

use crate::catalog::MODES;

/// How an app takes the URL. `{url}` stands for it.
#[derive(Clone, Copy, Debug)]
pub enum Handoff {
    /// A page that adds the URL by itself; `{url}` in it is percent-encoded.
    Open(&'static str),
    /// The URL is copied, and the page opened where it is pasted.
    CopyUrl(&'static str),
    /// A message to the app's agent is copied, and the page opened where it is sent.
    CopyMessage {
        link: &'static str,
        message: &'static str,
    },
    /// Commands to run where the app runs.
    Commands(&'static [&'static str]),
}

#[derive(Clone, Copy, Debug)]
pub struct AgentApp {
    pub id: &'static str,
    pub name: &'static str,
    pub handoff: Handoff,
    /// "Set up another way", next to the URL.
    pub steps: &'static [&'static str],
    /// One line under the main action.
    pub note: Option<&'static str>,
    pub docs: Option<&'static str>,
}

/// In the order of the web app's grid; the one it hides is not here.
pub const APPS: &[AgentApp] = &[
    AgentApp {
        id: "poke",
        name: "Poke",
        handoff: Handoff::Open("https://poke.com/integrations/new?name=talia&url={url}"),
        steps: &[
            "Open poke.com/integrations/new.",
            "Paste the URL and add the integration.",
        ],
        note: None,
        docs: Some("https://poke.com/docs/mcp-servers"),
    },
    AgentApp {
        id: "claude",
        name: "Claude",
        handoff: Handoff::Open(
            "https://claude.ai/customize/connectors?modal=add-custom-connector&connectorName=talia\
             &connectorUrl={url}",
        ),
        steps: &[
            "In Claude, open Customize, then Connectors.",
            "Choose Add custom connector and paste the URL.",
            "The Free plan allows one custom connector.",
        ],
        note: None,
        docs: Some("https://claude.com/docs/connectors/building/directory-vs-custom"),
    },
    AgentApp {
        id: "chatgpt",
        name: "ChatGPT",
        handoff: Handoff::CopyUrl("https://chatgpt.com/plugins"),
        steps: &[
            "Open chatgpt.com/plugins on the web, then + and Add custom MCP server.",
            "Paste the URL. Choose OAuth.",
            "Create it as a plugin, then install it.",
        ],
        note: None,
        docs: Some("https://developers.openai.com/api/docs/guides/custom-mcp-server"),
    },
    AgentApp {
        id: "grok-bot",
        name: "Grok Bot",
        handoff: Handoff::CopyMessage {
            link: "https://x.ai/bot",
            message: "Add the MCP server {url} and connect it.",
        },
        steps: &["Send this message to any of your Grok Bots."],
        note: Some("Shared with all your Grok Bots."),
        docs: Some("https://docs.x.ai/grok-bot/computer-and-apps"),
    },
    AgentApp {
        id: "muse",
        name: "Muse",
        handoff: Handoff::CopyMessage {
            link: "https://muse.ai",
            message: "Create a custom connector for the MCP server {url}.",
        },
        steps: &["Send this message to Muse."],
        note: None,
        docs: Some("https://www.meta.com/help/artificial-intelligence/1687253048996149/"),
    },
    AgentApp {
        id: "instinct",
        name: "Instinct",
        handoff: Handoff::CopyMessage {
            link: "https://app.instinct.com",
            message: "Connect the MCP server {url}.",
        },
        steps: &["In Instinct, open Settings, then MCP connections, if your account has it."],
        note: None,
        docs: None,
    },
    AgentApp {
        id: "openclaw",
        name: "OpenClaw",
        handoff: Handoff::Commands(&[
            // Its MCP commands refuse to write while the Gateway runs.
            "openclaw gateway stop",
            "openclaw mcp add talia --url {url} --transport streamable-http --auth oauth",
            "openclaw mcp login talia",
            "openclaw gateway start",
        ]),
        steps: &[
            "Open the Control UI, then + and Plugins, and choose Add MCP server.",
            "Paste the URL, and choose Streamable HTTP and OAuth.",
            "Select Sign in for it under Settings \u{2192} MCP.",
        ],
        note: None,
        docs: Some("https://docs.openclaw.ai/tools/mcp"),
    },
    AgentApp {
        id: "hermes-agent",
        name: "Hermes Agent",
        // `add` signs in on its first connection (30 s by default, too short to get a code).
        handoff: Handoff::Commands(&[
            "hermes mcp add talia --url {url} --auth oauth --connect-timeout 315",
        ]),
        steps: &[
            "Add talia under mcp_servers in ~/.hermes/config.yaml, with the URL and auth: oauth.",
            "Run hermes mcp login talia.",
        ],
        note: Some("On a remote host, paste the final URL back when asked."),
        docs: Some("https://hermes-agent.nousresearch.com/docs/user-guide/features/mcp"),
    },
];

/// The steps of "Something else…".
pub const OTHER_STEPS: &[&str] = &["Add a remote MCP server with OAuth."];

/// What the main button does: what it copies first, and the page it opens.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Handover {
    pub label: String,
    pub link: String,
    /// What is copied, and what the message then says.
    pub copy: Option<(String, &'static str)>,
}

/// As JavaScript's `encodeURIComponent` for what a URL or a message holds.
fn encoded(text: &str) -> String {
    let form: String = url::form_urlencoded::byte_serialize(text.as_bytes()).collect();
    // A plus of the text is already `%2B`.
    form.replace('+', "%20")
}

impl AgentApp {
    /// Whether it is set up with commands where it runs, which needs no address a cloud reaches.
    #[must_use]
    pub fn runs_commands(&self) -> bool {
        matches!(self.handoff, Handoff::Commands(_))
    }

    #[must_use]
    pub fn commands(&self, mcp_url: &str) -> Vec<String> {
        match self.handoff {
            Handoff::Commands(commands) => commands
                .iter()
                .map(|command| command.replace("{url}", mcp_url))
                .collect(),
            _ => Vec::new(),
        }
    }

    /// The message that is sent to its agent, if that is how it takes the URL.
    #[must_use]
    pub fn message(&self, mcp_url: &str) -> Option<String> {
        match self.handoff {
            Handoff::CopyMessage { message, .. } => Some(message.replace("{url}", mcp_url)),
            _ => None,
        }
    }

    /// The main action. None for an app that is set up with commands.
    #[must_use]
    pub fn handover(&self, mcp_url: &str) -> Option<Handover> {
        let name = self.name;
        Some(match self.handoff {
            Handoff::Open(link) => Handover {
                label: format!("Open in {name}"),
                link: link.replace("{url}", &encoded(mcp_url)),
                copy: None,
            },
            Handoff::CopyUrl(link) => Handover {
                label: format!("Copy URL and open {name}"),
                link: link.to_owned(),
                copy: Some((mcp_url.to_owned(), "URL copied")),
            },
            Handoff::CopyMessage { link, .. } => Handover {
                label: format!("Copy message and open {name}"),
                link: link.to_owned(),
                copy: Some((self.message(mcp_url)?, "Message copied")),
            },
            Handoff::Commands(_) => return None,
        })
    }
}

/// What an agent may do, the least first: `AuthMcpClientAccess`.
pub fn levels() -> impl Iterator<Item = (&'static str, &'static str)> {
    std::iter::once(("read-only", "Read only")).chain(MODES)
}

/// The level's name.
#[must_use]
pub fn level_said(level: &str) -> &'static str {
    let found = levels().find(|(id, _)| *id == level);
    found.map_or("", |(_, said)| said)
}

/// The scopes an agent of the level has (`mcpClientScopes`): this session needs them to give it.
#[must_use]
pub fn level_scopes(level: &str) -> &'static [&'static str] {
    const READ: &str = "orchestration:read";
    const OPERATE: &str = "orchestration:operate";
    match level {
        "read-only" => &[READ],
        "full-access" => &[READ, OPERATE, "settings:write", "source-control:write"],
        _ => &[READ, OPERATE],
    }
}

/// The level chosen when the person chose none: the first of these that can be given.
pub const DEFAULT_LEVELS: [&str; 4] = [
    "auto",
    "auto-accept-edits",
    "approval-required",
    "read-only",
];

#[cfg(test)]
mod tests {
    use super::*;

    fn app(id: &str) -> &'static AgentApp {
        APPS.iter().find(|one| one.id == id).unwrap()
    }

    #[test]
    fn each_app_gets_the_url_as_it_takes_it() {
        let url = "https://box.example/mcp";
        let open = app("claude").handover(url).unwrap();
        assert_eq!(
            open.link,
            "https://claude.ai/customize/connectors?modal=add-custom-connector&connectorName=talia\
             &connectorUrl=https%3A%2F%2Fbox.example%2Fmcp"
        );
        assert_eq!(open.label, "Open in Claude");
        assert_eq!(open.copy, None);
        let copied = app("chatgpt").handover(url).unwrap();
        assert_eq!(copied.copy, Some((url.to_owned(), "URL copied")));
        let sent = app("muse").handover(url).unwrap();
        assert_eq!(
            sent.copy.unwrap().0,
            "Create a custom connector for the MCP server https://box.example/mcp."
        );
        assert_eq!(app("openclaw").handover(url), None);
        assert!(app("openclaw").commands(url)[1].contains("--url https://box.example/mcp "));
        assert_eq!(encoded("a b+c"), "a%20b%2Bc");
    }

    #[test]
    fn the_levels_are_the_server_s() {
        let ids: Vec<_> = levels().map(|(id, _)| id).collect();
        assert_eq!(
            ids,
            [
                "read-only",
                "approval-required",
                "auto-accept-edits",
                "auto",
                "full-access"
            ]
        );
        assert!(DEFAULT_LEVELS.iter().all(|one| ids.contains(one)));
        assert_eq!(level_scopes("read-only"), ["orchestration:read"]);
        assert_eq!(level_scopes("full-access").len(), 4);
    }
}
