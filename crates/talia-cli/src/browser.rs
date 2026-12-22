//! `talia browser open` (`cli/browser.ts`): a link opens in the browser of the
//! thread whose terminal runs this, or else in this machine's browser. It is
//! what `$BROWSER` can name, so it prints the URL and succeeds either way.
//!
//! `browser setup` is not here.

use std::os::unix::process::CommandExt as _;
use std::process::{Command, Stdio};
use std::time::Duration;

use axum::http::{Method, header};
use serde_json::{Value, json};
use talia_contracts::AuthEnvironmentScope as Scope;

use crate::Around;
use crate::failure::Failure;
use crate::http;
use crate::server::{self, Purpose};
use crate::spec::Line;

/// Past this the server may still open the page, so the page can show twice.
const OPEN_IN_THREAD: Duration = Duration::from_secs(30);
const LONGEST_URL: usize = 2048;

/// `EnvironmentPreviewOpenUrl`: a page the app's browser takes.
fn page(url: &str) -> Option<String> {
    let url = talia_prims::js::trim(url);
    let web = url::Url::parse(url).is_ok_and(|url| matches!(url.scheme(), "http" | "https"));
    (web && url.encode_utf16().count() <= LONGEST_URL).then(|| url.to_owned())
}

/// Whether the server put the page in a tab of the thread. An error is the
/// command being told to end, after which no browser is to be opened.
async fn in_thread(
    around: &Around,
    named: Option<&str>,
    thread: &str,
    url: &str,
) -> Result<bool, Failure> {
    let Ok(base_dir) = server::data_dir(around, named) else {
        return Ok(false);
    };
    // Looked at first: with no server there is no use for a session.
    let Some(running) = server::running(&base_dir) else {
        return Ok(false);
    };
    let body = json!({ "threadId": thread, "url": url }).to_string();
    let asked = server::signed_in(
        around,
        &base_dir,
        Purpose::Client("talia cli", &[Scope::PreviewOperate]),
        |token, mut stop| async move {
            let authorization = format!("Bearer {token}");
            let headers = [
                (header::AUTHORIZATION.as_str(), authorization.as_str()),
                (header::CONTENT_TYPE.as_str(), "application/json"),
            ];
            let sent = http::request(
                &*around.env.clock,
                &running.origin,
                Method::POST,
                "/api/preview/open",
                &headers,
                Some(body.into_bytes()),
            );
            let sent = async {
                talia_prims::timeout(&*around.env.clock, OPEN_IN_THREAD, sent)
                    .await
                    .and_then(Result::ok)
                    .filter(|answer| answer.status.is_success())
                    .ok_or_else(|| Failure::new(String::new()))
            };
            let answer = stop.or(sent).await?;
            let body: Value = serde_json::from_slice(&answer.body).unwrap_or_default();
            Ok(body.get("target").and_then(Value::as_str) == Some("app"))
        },
    )
    .await;
    match asked {
        // 129 and 130: a signal. Anything else leaves this machine's browser.
        Err(told) if told.code > 128 => Err(told),
        asked => Ok(asked.unwrap_or_default()),
    }
}

/// Opens `url` with this machine's opener. `$BROWSER` is this command, so the
/// opener must not see it.
fn on_host(url: &str) -> bool {
    let program = if cfg!(target_os = "macos") {
        "open"
    } else {
        "xdg-open"
    };
    let mut command = Command::new(program);
    command
        .arg(url)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        // A group of its own: Ctrl+C, or the terminal closing, is not for the
        // browser this may start.
        .process_group(0);
    for (name, _) in std::env::vars_os() {
        if name.eq_ignore_ascii_case("BROWSER") {
            command.env_remove(name);
        }
    }
    command.spawn().is_ok()
}

pub(crate) async fn run(line: &Line, around: &Around) -> Result<(), Failure> {
    let url = line.argument(0);
    let thread = around
        .thread
        .as_deref()
        .map(talia_prims::js::trim)
        .filter(|thread| !thread.is_empty());
    if let (Some(thread), Some(page)) = (thread, page(url))
        && in_thread(around, line.get("base-dir"), thread, &page).await?
    {
        crate::complain(&format!(
            "Opened in talia's browser. If the page does not load, use this URL: {url}"
        ));
        return Ok(());
    }
    crate::complain(&if on_host(url) {
        format!("Opened in this host's default browser. If no page opens, use this URL: {url}")
    } else {
        format!("No browser could open the page. Use this URL: {url}")
    });
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_web_pages_go_to_the_apps_browser() {
        assert_eq!(
            page(" https://a.test/x ").as_deref(),
            Some("https://a.test/x")
        );
        assert_eq!(page("file:///etc/hosts"), None);
        assert_eq!(page("not a url"), None);
        assert_eq!(page(&format!("http://a.test/{}", "x".repeat(2048))), None);
    }
}
