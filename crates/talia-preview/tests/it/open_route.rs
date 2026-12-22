//! `POST /api/preview/open`: who may put a page in a thread's browser, and
//! what may be opened. The answers are upstream's route's own
//! (`tests/upstream/open_route.record.ts`).

use http_body_util::{BodyExt as _, Full};
use hyper::body::Bytes;
use hyper::header::{AUTHORIZATION, CONTENT_TYPE};
use hyper_util::client::legacy::Client;
use hyper_util::rt::TokioExecutor;
use serde_json::{Value, json};

use crate::support::Server;

const RECORDED: &str = include_str!("../fixtures/open_route.json");

/// The status, the answer's type and its body.
async fn post(
    server: &Server,
    query: &str,
    headers: &[(hyper::header::HeaderName, &str)],
    body: String,
) -> anyhow::Result<(u16, Value, String)> {
    let mut request =
        hyper::Request::post(format!("http://{}/api/preview/open{query}", server.address));
    for (name, value) in headers {
        request = request.header(name, *value);
    }
    let client = Client::builder(TokioExecutor::new()).build_http();
    let response = client
        .request(request.body(Full::new(Bytes::from(body)))?)
        .await?;
    let status = response.status().as_u16();
    let answered = response.headers().get(CONTENT_TYPE);
    let answered = answered.map(|value| value.to_str()).transpose()?;
    let answered = json!(answered);
    let body = response.into_body().collect().await?.to_bytes();
    Ok((status, answered, String::from_utf8(body.to_vec())?))
}

/// The body with the one thing that differs every time taken out.
fn without_trace(body: &str) -> anyhow::Result<String> {
    let Some(start) = body.find(r#""traceId":""#) else {
        return Ok(body.to_owned());
    };
    let from = start + r#""traceId":""#.len();
    let length = body[from..]
        .find('"')
        .ok_or_else(|| anyhow::anyhow!("an open string in {body}"))?;
    Ok(format!("{}-{}", &body[..from], &body[from + length..]))
}

#[tokio::test]
async fn answers_as_upstream_for_every_recorded_request() -> anyhow::Result<()> {
    let server = Server::start(None).await?;
    let cases: Vec<Value> = serde_json::from_str(RECORDED)?;
    assert!(cases.len() > 10);
    for case in cases {
        let name = &case["name"];
        let token = match case["scope"].as_str() {
            Some("orchestration:read") => "Bearer reader",
            _ => "Bearer operator",
        };
        let mut headers = vec![(AUTHORIZATION, token)];
        if let Some(content_type) = case["contentType"].as_str() {
            headers.push((CONTENT_TYPE, content_type));
        }
        let padding = usize::try_from(case["padding"].as_u64().unwrap_or(0))?;
        let body = case["body"].as_str().unwrap_or_default().to_owned() + &" ".repeat(padding);
        let (status, answered, answer) = post(&server, "", &headers, body).await?;
        assert_eq!(
            (json!(status), answered, without_trace(&answer)?),
            (
                case["status"].clone(),
                case["answerType"].clone(),
                case["answer"].as_str().unwrap_or_default().to_owned()
            ),
            "{name}"
        );
    }
    server.stop().await
}

#[tokio::test]
async fn only_a_session_that_may_operate_the_preview_opens_a_tab() -> anyhow::Result<()> {
    let server = Server::start(None).await?;
    let url = "http://localhost:1/";
    let body = json!({ "threadId": "t1", "url": format!("  {url} ") }).to_string();
    let as_json = (CONTENT_TYPE, "application/json");
    // A ticket is for sockets.
    let ticket = post(
        &server,
        "?wsTicket=operator",
        std::slice::from_ref(&as_json),
        body.clone(),
    )
    .await?;
    assert_eq!(ticket.0, 401);
    let reader = [as_json.clone(), (AUTHORIZATION, "Bearer reader")];
    assert_eq!(post(&server, "", &reader, body.clone()).await?.0, 403);
    assert_eq!(server.tab().await?, Value::Null);

    let operator = [as_json, (AUTHORIZATION, "Bearer operator")];
    assert_eq!(post(&server, "", &operator, body).await?.0, 200);
    let tab = server.tab().await?;
    assert_eq!(
        (&tab["runtime"], &tab["reveal"], &tab["navStatus"]["url"]),
        (&json!("server"), &json!(true), &json!(url))
    );
    assert_eq!(tab["automationOwner"], Value::Null);
    server.stop().await
}
