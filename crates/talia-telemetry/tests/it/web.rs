//! A web server on this machine for the calls that ask one.

use std::sync::{Arc, Mutex, PoisonError};

use anyhow::Result;
use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt as _, AsyncReadExt as _, AsyncWriteExt as _, BufReader};
use tokio::net::{TcpListener, TcpStream};

/// The status and body for a path with its query; nothing to stay silent.
pub(super) type Answers = Arc<dyn Fn(&str) -> Option<(u16, String)> + Send + Sync>;

pub(super) struct Web {
    pub(super) port: u16,
    received: Arc<Mutex<Vec<Value>>>,
}

impl Web {
    pub(super) async fn start(answers: Answers) -> Result<Self> {
        let listener = TcpListener::bind("127.0.0.1:0").await?;
        let port = listener.local_addr()?.port();
        let received = Arc::new(Mutex::new(Vec::new()));
        let record = Arc::clone(&received);
        tokio::spawn(async move {
            while let Ok((stream, _)) = listener.accept().await {
                tokio::spawn(serve(stream, Arc::clone(&answers), Arc::clone(&record)));
            }
        });
        Ok(Self { port, received })
    }

    /// The requests since the last time this was asked.
    pub(super) fn received(&self) -> Vec<Value> {
        let mut received = self.received.lock().unwrap_or_else(PoisonError::into_inner);
        received.drain(..).collect()
    }
}

async fn serve(stream: TcpStream, answers: Answers, record: Arc<Mutex<Vec<Value>>>) -> Result<()> {
    let mut stream = BufReader::new(stream);
    let mut first = String::new();
    stream.read_line(&mut first).await?;
    let mut words = first.split_whitespace();
    let method = words.next().unwrap_or_default().to_owned();
    let path = words.next().unwrap_or_default().to_owned();
    let mut kind = Value::Null;
    let (mut authorization, mut key, mut version) = (Value::Null, Value::Null, Value::Null);
    let mut length = 0;
    loop {
        let mut line = String::new();
        stream.read_line(&mut line).await?;
        let Some((name, value)) = line.trim().split_once(':') else {
            break;
        };
        match name.to_ascii_lowercase().as_str() {
            "content-type" => kind = json!(value.trim()),
            "content-length" => length = value.trim().parse()?,
            "authorization" => authorization = json!(value.trim()),
            "x-api-key" => key = json!(value.trim()),
            "anthropic-version" => version = json!(value.trim()),
            _ => {}
        }
    }
    let mut body = vec![0; length];
    stream.read_exact(&mut body).await?;
    record
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .push(json!({
            "method": method,
            "path": path,
            "type": kind,
            "authorization": authorization,
            "key": key,
            "version": version,
            "body": String::from_utf8_lossy(&body),
        }));
    let Some((status, body)) = answers(&path) else {
        // Silent until the other end gives up.
        let _ = stream.read(&mut [0]).await;
        return Ok(());
    };
    let moved = if (300..400).contains(&status) {
        "location: /ok\r\n"
    } else {
        ""
    };
    let length = if status == 204 { 0 } else { body.len() };
    let head = format!(
        "HTTP/1.1 {status} x\r\n{moved}content-length: {length}\r\nconnection: close\r\n\r\n"
    );
    stream.write_all(head.as_bytes()).await?;
    stream.write_all(&body.as_bytes()[..length]).await?;
    Ok(())
}
