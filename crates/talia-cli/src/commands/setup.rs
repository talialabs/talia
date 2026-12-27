//! The commands that set up this machine. `talia-server` reads their lines and has their help;
//! here they are for the completions, the wizard and what a wrong word may have meant.

use super::{BASE_DIR, group, leaf};
use crate::spec::{Flag, Kind, Positional, Spec};

const fn switch(name: &'static str, description: &'static str) -> Flag {
    Flag {
        name,
        kind: Kind::Switch,
        description,
    }
}

const fn text(name: &'static str, description: &'static str) -> Flag {
    Flag {
        name,
        kind: Kind::Text,
        description,
    }
}

const HEADLESS: Flag = switch("headless", "Sign in with a code on any device.");
const BROWSER: Flag = switch(
    "browser",
    "Sign in with a browser that comes back to this machine.",
);
const SCRIPTS: Flag = switch("json", "Print one JSON object for scripts and agents.");
const FOR: Flag = text(
    "for",
    "Ask the account with this email address to add this machine, instead of signing in here.",
);

const LINK_FLAGS: &[Flag] = &[
    HEADLESS,
    BROWSER,
    FOR,
    SCRIPTS,
    switch("yes", "Ask nothing."),
    BASE_DIR,
];

const CONNECT: Spec = Spec {
    flags: LINK_FLAGS,
    ..group(
        "connect",
        "Reach this machine from anywhere through Talia Connect.",
        &[
            leaf(
                "link",
                "Turn on Talia Connect. Same as `talia connect`.",
                &[],
                LINK_FLAGS,
            ),
            leaf(
                "status",
                "Show the account, and whether other devices can reach this machine.",
                &[],
                &[SCRIPTS, BASE_DIR],
            ),
            group(
                "request",
                "Check or cancel a request made with `talia connect --for`.",
                &[
                    leaf(
                        "status",
                        "Show this machine's request.",
                        &[],
                        &[SCRIPTS, BASE_DIR],
                    ),
                    leaf(
                        "cancel",
                        "Cancel this machine's request.",
                        &[],
                        &[SCRIPTS, BASE_DIR],
                    ),
                ],
            ),
            leaf(
                "login",
                "Sign in, without turning on Talia Connect.",
                &[],
                &[HEADLESS, BROWSER, BASE_DIR],
            ),
            leaf(
                "unlink",
                "Turn off Talia Connect and stay signed in.",
                &[],
                &[BASE_DIR],
            ),
            leaf(
                "logout",
                "Turn off Talia Connect and sign out.",
                &[],
                &[BASE_DIR],
            ),
        ],
    )
};

const TUNNEL: Spec = group(
    "tunnel",
    "Reach talia through a Cloudflare tunnel of your own.",
    &[
        leaf(
            "setup",
            "Take up a tunnel, or make one.",
            &[],
            &[
                text("token-file", "A file with the tunnel's run token."),
                text("address", "The tunnel's public address, https://<host>."),
                text(
                    "domain",
                    "Make a tunnel, for this domain in your Cloudflare account.",
                ),
                text("name", "The name before that domain. Default: talia."),
                text(
                    "api-token-file",
                    "A file with an API token, or - for standard input.",
                ),
                BASE_DIR,
            ],
        ),
        leaf("status", "Show how the tunnel is.", &[], &[BASE_DIR]),
        leaf(
            "remove",
            "End the tunnel and forget its token.",
            &[],
            &[
                text(
                    "api-token-file",
                    "Also take the tunnel and its DNS record out of Cloudflare, with this token.",
                ),
                BASE_DIR,
            ],
        ),
    ],
);

pub(super) static SETUP: &[Spec] = &[
    leaf(
        "up",
        "Set how other devices reach this machine, and run talia in the background.",
        &[],
        &[
            switch(
                "connect",
                "Through Talia Connect with your account. Turn off with --no-connect.",
            ),
            switch(
                "lan",
                "From the local network and the tailnet, with a pairing code. Turn off with --no-lan.",
            ),
            switch("yes", "Ask nothing, and keep what is not named."),
            HEADLESS,
            BASE_DIR,
        ],
    ),
    leaf(
        "status",
        "Show whether talia runs in the background and who can reach this machine.",
        &[],
        &[SCRIPTS, BASE_DIR],
    ),
    CONNECT,
    TUNNEL,
    leaf(
        "update",
        "Install the newest release and restart the service with it.",
        &[],
        &[
            Flag {
                name: "channel",
                kind: Kind::Choice(&["stable", "nightly", "preview"]),
                description: "The releases to follow. Default: those of the installed version.",
            },
            switch(
                "allow-downgrade",
                "Also install a version that is older than the installed one.",
            ),
            switch("yes", "Restart the service without asking."),
            text(
                "github-token",
                "For releases that are not public. Better set GH_TOKEN or GITHUB_TOKEN.",
            ),
            BASE_DIR,
        ],
    ),
    leaf(
        "install",
        "Make the command `talia` for the installed version.",
        &[],
        &[],
    ),
    leaf(
        "uninstall",
        "Remove the service, the command and every installed version. Your data stays.",
        &[],
        &[switch("yes", "Ask nothing.")],
    ),
];

pub(super) const SERVICE_UPDATE: Spec = leaf(
    "update",
    "Install the package in a folder and restart with it.",
    &[Positional {
        name: "package",
        description: "The folder of the package.",
        optional: false,
    }],
    &[],
);

pub(super) const SERVICE_PROTECT: Spec = leaf(
    "protect",
    "Keep the server's memory for it when agents fill the machine's (Linux). Uses sudo.",
    &[],
    &[
        switch("undo", "Remove the protection."),
        switch("yes", "Ask nothing."),
    ],
);
