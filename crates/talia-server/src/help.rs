//! What `talia <command> --help` says of the commands that set up this machine.
//! [`crate::options::USAGE`] has all of them in short.

use std::ffi::OsStr;

pub const CONNECT: &str = "\
Usage: talia connect [--headless|--browser] [--yes] [--base-dir <dir>]
       talia connect --for <email> [--json] [--yes] [--base-dir <dir>]
       talia connect status [--json]
       talia connect request status|cancel [--json]
       talia connect login | unlink | logout

Lets you reach this machine from anywhere, with your account of Talia Connect.
It signs you in here, runs talia in the background if it does not run yet, and
waits until other devices can reach the machine. A talia that runs is not
restarted. It fails with the cause when they cannot. A new address that is not
known everywhere yet is no failure; `talia connect status` looks again.

With --for nobody signs in here: this machine asks to join the account with that
email address. You compare a code and approve it on a device that is signed in
to that account, now or hours later. The machine never gets the account's
sign-in, and the command does not wait for the approval.

Examples:
  talia connect
      Sign in here and turn on Talia Connect.
  talia connect --for you@example.com
      Ask to join that account, as on a server without a browser.
  talia connect --for you@example.com --json
      The same for a script or an agent.
  talia connect request status
      Whether that was approved.
  talia connect status
      Who is signed in, and whether other devices can reach this machine now;
      if not, why and what helps.
  talia connect unlink
      End the link. `logout` signs out as well.

  --for <email>    ask that account to add this machine
  --headless       sign in with a code on any device. By itself over SSH,
                   without a terminal, without a screen, and in a terminal
                   of talia or T3 Code
  --browser        sign in with a browser that comes back to 127.0.0.1:34338
                   here, over SSH with `ssh -L 34338:127.0.0.1:34338`
  --yes            ask nothing
  --json           the answer for scripts, of status, --for and request
  --base-dir <dir>  the data directory. Default: ~/.talia
";

pub const UP: &str = "\
Usage: talia up [--connect|--no-connect] [--lan|--no-lan] [--yes] [--headless]
                [--base-dir <dir>]

Sets how your other devices reach this machine, and runs talia in the
background. Without a way named it asks; a way that is not named stays as it is.
It asks before it restarts a talia that runs. Without a terminal it restarts
without asking when that is needed.

Examples:
  talia up
      Choose how this machine can be reached.
  talia up --connect
      Turn on Talia Connect, and keep the rest.
  talia up --lan
      Let devices in your network in, with a pairing code.
  talia up --no-lan
      No longer.
  talia up --yes
      Ask nothing. A new machine gets Talia Connect.

  --connect        through Talia Connect, with your account
  --lan            from the local network and the tailnet. Anyone there can reach
                   the port; a pairing code is the only lock
  --yes            ask nothing, and keep what is not named
  --headless       sign in with a code on any device
  --base-dir <dir>  the data directory. Default: ~/.talia
";

pub const STATUS: &str = "\
Usage: talia status [--json] [--base-dir <dir>]

Shows whether talia runs in the background and who can reach this machine. It
tests no connection: `talia connect status` says how Talia Connect is.

Examples:
  talia status
      Show it.
  talia status --json
      The same for scripts and agents.
";

pub const SERVICE: &str = "\
Usage: talia service install [--port <port>] [--host <host>] [--lan]
                             [--tailscale-serve] [--tailscale-serve-port <port>]
                             [--static-dir <dir>] [--base-dir <dir>]
                             [--log-level <level>]
       talia service status|restart|stop|uninstall
       talia service update <package>
       talia service protect [--undo] [--yes]

Runs the installed talia as a service of your user, by systemd or on a Mac by
launchd: it starts with the machine (on a Mac when you sign in) and comes back
after a crash. `talia up` and `talia connect` install it when it is missing.

Examples:
  talia service install
      Run talia in the background, for this machine only.
  talia service install --port 5000
      With another port. An install says all options anew.
  talia service install --tailscale-serve
      Also reachable over https for everyone on your tailnet.
  talia service status
      Whether it runs, and its last errors.
  talia service restart
      Take what is installed now; also starts one that is stopped.
  talia service uninstall
      Remove the service. Your data stays.

  update <package>  install the package in this folder, and restart with it
  protect          (Linux) keep the server's memory for it when agents fill the
                   machine's. It shows what it changes, asks, and uses sudo

The options of install are those of `talia serve`: see `talia --help`.
";

pub const UPDATE: &str = "\
Usage: talia update [--channel <channel>] [--allow-downgrade] [--yes]
                    [--github-token <token>] [--base-dir <dir>]

Fetches the newest release of talia from GitHub, checks it, installs it and
restarts the service with it. When that does not start, the version from before
runs again. A talia that you started by hand goes on until you start it again.

Examples:
  talia update
      Install the newest version of the channel you have.
  talia update --yes
      The same, and restart the service without asking.
  talia update --channel nightly
      Go to the nightly versions.

  --channel <channel>  stable, nightly or preview. Default: that of the
                   installed version
  --allow-downgrade  also install a version that is older than the installed
                   one, or when that is no release
  --yes, -y        restart the service without asking
  --github-token <token>  for releases that are not public. Others on this
                   machine can see it while this runs: better set GH_TOKEN or
                   GITHUB_TOKEN, which are read too
  --base-dir <dir>  the data directory. Default: ~/.talia
";

pub const INSTALL: &str = "\
Usage: talia install

Makes the command `talia` in ~/.local/bin for the installed version. It installs
no version: `talia update` does, or `scripts/install <package>` in a checkout.

Examples:
  talia install
      Make it, or lead it to the installed version again.
";

pub const UNINSTALL: &str = "\
Usage: talia uninstall [--yes]

Removes the service, the command `talia` and every installed version. Your data
stays. It asks first.

Examples:
  talia uninstall
      Show what goes, and ask.
  talia uninstall --yes
      Remove it without asking, as a script has to.

  --yes, -y        ask nothing
";

pub const TUNNEL: &str = "\
Usage: talia tunnel setup --token-file <file> --address https://<host>
       talia tunnel setup --domain <domain> [--name <name>]
                          [--api-token-file <file>]
       talia tunnel status
       talia tunnel remove [--api-token-file <file>]

Lets you reach talia from anywhere through a Cloudflare tunnel of your own, which
leads https://<host> to http://127.0.0.1:4773 (talia's port). talia keeps a copy
of the tunnel's run token and holds the tunnel open itself, now and whenever it
runs. `talia connect` does the same without a domain of your own.

Examples:
  talia tunnel setup --token-file token --address https://talia.example.org
      Take up a tunnel that you made at Cloudflare.
  talia tunnel setup --domain example.org --api-token-file key
      Make one, with its DNS record, for https://talia.example.org.
  talia tunnel status
      Whether it is open.
  talia tunnel remove
      End it and forget its token.

  --token-file <file>  has the run token, and is not needed afterwards
  --address <url>  the public address, as it is set at Cloudflare
  --domain <domain>  a domain in your Cloudflare account
  --name <name>    for https://<name>.<domain>. Default: talia
  --api-token-file <file>  an API token with Account > Cloudflare Tunnel > Edit
                   and Zone > DNS > Edit; - or none reads standard input. It is
                   not kept. With it `remove` also takes the tunnel and its DNS
                   record out of Cloudflare
  --base-dir <dir>  the data directory. Default: ~/.talia
";

pub const IMPORT: &str = "\
Usage: talia import [--from <dir>] [--to <dir>] [--replace]

Copies the projects, threads and settings of an installed app, to try talia with
them. That app may go on running; nothing of it is changed.

Examples:
  talia import
      Copy ~/.t3 to ~/.talia, where nothing is yet.
  talia import --replace
      Keep what is in ~/.talia as a backup, and import over it.

  --from <dir>     the app's data directory. Default: ~/.t3
  --to <dir>       the new data directory. Default: ~/.talia
  --replace        keep what is in it as a backup, and import over it
";

pub const METHODS: &str = "\
Usage: talia methods [--missing] [--placeholder]

Lists the calls of the web app as built, placeholder (a fixed, empty or refusing
answer) or missing.

Examples:
  talia methods --missing
      Only those that nothing answers.

  --missing        only calls that nothing answers
  --placeholder    only calls with a placeholder's answer
";

/// The commands with a help here.
pub(crate) const OWN: [&str; 10] = [
    "connect",
    "up",
    "status",
    "service",
    "update",
    "install",
    "uninstall",
    "tunnel",
    "import",
    "methods",
];

/// The command that shows the help for one that begins with `first`.
#[must_use]
pub fn of(first: Option<&OsStr>) -> String {
    let own = OWN.into_iter().find(|own| first == Some(OsStr::new(own)));
    own.map_or_else(
        || "talia --help".to_owned(),
        |own| format!("talia {own} --help"),
    )
}
