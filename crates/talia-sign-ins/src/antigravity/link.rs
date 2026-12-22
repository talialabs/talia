//! Brings an agent the answer of Google's sign-in (`antigravityCallback.ts`).

use tokio::io::{AsyncBufRead, AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use url::Url;

/// Of what the agent answers to the address the browser ended on.
const MAX_ANSWER: u64 = 1024 * 1024;

/// Visits `callback` in the browser's place: whether the agent took it. Speaks
/// to this machine only, through no proxy, and writes nothing down.
pub async fn forward(callback: &Url) -> bool {
    let Some(port) = callback.port_or_known_default() else {
        return false;
    };
    let answer = async {
        let mut agent = tokio::net::TcpStream::connect(("127.0.0.1", port)).await?;
        let query = callback.query().map(|query| format!("?{query}"));
        let request = format!(
            "GET {}{} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nConnection: close\r\n\r\n",
            callback.path(),
            query.unwrap_or_default()
        );
        agent.write_all(request.as_bytes()).await?;
        let mut agent = BufReader::new(agent.take(MAX_ANSWER));
        let mut status = Vec::new();
        agent.read_until(b'\n', &mut status).await?;
        // To its end, so that the agent is not cut off while it answers. It has
        // the answer by now, however the connection ends.
        let _ = read_rest(&mut agent).await;
        Ok::<_, std::io::Error>(status)
    };
    // "HTTP/1.1 200 OK"
    answer.await.is_ok_and(|status| {
        status.starts_with(b"HTTP/1.") && status.get(8..10).is_some_and(|code| code == b" 2")
    })
}

/// Reads the headers and as much more as they announce.
async fn read_rest(answer: &mut (impl AsyncBufRead + Unpin)) -> std::io::Result<()> {
    let mut length = None;
    loop {
        let mut line = Vec::new();
        let read = answer.read_until(b'\n', &mut line).await?;
        let line = String::from_utf8_lossy(&line);
        let Some((name, value)) = line.split_once(':') else {
            if read > 0 && line.trim().is_empty() {
                break;
            }
            return Ok(());
        };
        if name.eq_ignore_ascii_case("content-length") {
            length = value.trim().parse::<u64>().ok();
        }
    }
    let mut body = answer.take(length.unwrap_or(MAX_ANSWER));
    tokio::io::copy(&mut body, &mut tokio::io::sink()).await?;
    Ok(())
}
