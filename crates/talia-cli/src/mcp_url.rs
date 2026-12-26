//! `talia mcp url` (`cli/connect.ts`): the address a person gives an agent. That
//! of the machine's Talia Connect tunnel while it is open, else the server's own.

use std::time::Duration;

use axum::http::Method;
use serde_json::json;
use talia_connect::{NoAddressNow, open_address};
use url::{Host, Url};

use crate::Around;
use crate::failure::Failure;
use crate::http;
use crate::server;
use crate::spec::Line;

const REPLY: Duration = Duration::from_secs(10);

/// `isLocalLoopbackHost`.
fn loopback(host: &Host<&str>) -> bool {
    match host {
        Host::Domain(name) => *name == "localhost",
        Host::Ipv4(address) => address.is_loopback(),
        Host::Ipv6(address) => address.is_loopback(),
    }
}

pub(crate) async fn run(line: &Line, around: &Around) -> Result<(), Failure> {
    let base_dir = server::data_dir(around, line.get("base-dir"))?;
    let Some(running) = server::running(&base_dir) else {
        return Err(Failure::new(format!(
            "No running talia server uses {}. Start talia, then retry.",
            base_dir.display()
        )));
    };
    let unreachable = || Failure::new("Could not reach the running talia server.");
    let clock = &*around.env.clock;
    let described = http::request(
        clock,
        &running.origin,
        Method::GET,
        "/.well-known/t3/environment",
        &[],
        None,
    );
    let described = talia_prims::timeout(clock, REPLY, described).await;
    if !matches!(described, Some(Ok(answer)) if answer.status.is_success()) {
        return Err(unreachable());
    }
    let local = Url::parse(&running.origin).map_err(|_| unreachable())?;
    let here = local.host().is_some_and(|host| loopback(&host));
    let pid = u32::try_from(running.pid).unwrap_or_default();
    let far = open_address(&base_dir.join("userdata"), pid);
    let connect = far.is_ok();
    let origin = match far {
        Ok(address) => address,
        Err(why) => {
            // What is there and does not work is not to be turned on.
            let (before, turn_on) = match why {
                NoAddressNow::NotLinked => (String::new(), true),
                why => (format!("{why} "), false),
            };
            if local.scheme() != "https" && !here {
                let after = if turn_on {
                    "Turn on Talia Connect and retry."
                } else {
                    "`talia connect status` says how it is."
                };
                let says = format!("{before}MCP sign-in requires HTTPS or localhost. {after}");
                return Err(Failure::new(says));
            }
            if here {
                let after = if turn_on {
                    " Turn on Talia Connect for hosted agents."
                } else {
                    ""
                };
                let says = "Only agents on this machine can reach this URL.";
                crate::complain(&format!("{before}{says}{after}"));
            }
            local.origin().ascii_serialization()
        }
    };
    let url = format!("{origin}/mcp");
    if line.switch("json") {
        let said = json!({ "url": url, "connect": connect });
        crate::print(&talia_json::stringify(&said));
    } else {
        crate::print(&url);
    }
    Ok(())
}
