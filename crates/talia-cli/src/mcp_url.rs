//! `talia mcp url` (`cli/connect.ts`): the address agents of this machine give
//! their MCP client. talia has no T3 Connect, so it is always the server's own.

use std::time::Duration;

use axum::http::Method;
use serde_json::json;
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
    if local.scheme() != "https" && !here {
        return Err(Failure::new("MCP sign-in requires HTTPS or localhost."));
    }
    if here {
        crate::complain("Only agents on this machine can reach this URL.");
    }
    let url = format!("{}/mcp", local.origin().ascii_serialization());
    if line.switch("json") {
        let said = json!({ "url": url, "connect": false });
        crate::print(&talia_json::stringify(&said));
    } else {
        crate::print(&url);
    }
    Ok(())
}
