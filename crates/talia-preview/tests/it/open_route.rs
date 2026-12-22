//! `POST /api/preview/open`: who may put a page in a thread's browser, and
//! what may be opened (`preview/http.test.ts`).

use http_body_util::{BodyExt as _, Full};
use hyper::body::Bytes;
use hyper_util::client::legacy::Client;
use hyper_util::rt::TokioExecutor;
use serde_json::{Value, json};

use crate::support::Server;

async fn post(
    server: &Server,
    ticket: &str,
    content_type: &str,
    body: String,
) -> anyhow::Result<(u16, String)> {
    let request = hyper::Request::post(format!(
        "http://{}/api/preview/open?wsTicket={ticket}",
        server.address
    ))
    .header("content-type", content_type)
    .body(Full::new(Bytes::from(body)))?;
    let client = Client::builder(TokioExecutor::new()).build_http();
    let response = client.request(request).await?;
    let status = response.status().as_u16();
    let body = response.into_body().collect().await?.to_bytes();
    Ok((status, String::from_utf8(body.to_vec())?))
}

async fn open(server: &Server, ticket: &str, url: &str) -> anyhow::Result<(u16, String)> {
    let body = json!({ "threadId": "t1", "url": url }).to_string();
    post(server, ticket, "application/json", body).await
}

#[tokio::test]
async fn opens_web_pages_for_sessions_that_may_operate_the_preview() -> anyhow::Result<()> {
    let server = Server::start(None).await?;
    let long = format!("http://localhost/{}", "a".repeat(2048));
    for refused in [
        "file:///etc/passwd",
        "javascript:alert(1)",
        "data:text/html,x",
        "example.com",
        " ",
        "",
        &long,
    ] {
        let (status, body) = open(&server, "operator", refused).await?;
        assert_eq!((status, body.as_str()), (400, ""), "{refused}");
    }
    for body in [
        "[\"t1\",\"http://localhost/\"]",
        "{\"url\":\"http://a\"}",
        "{",
    ] {
        let (status, _) = post(&server, "operator", "application/json", body.into()).await?;
        assert_eq!(status, 400, "{body}");
    }
    let asked = json!({ "threadId": "t1", "url": "http://localhost/" }).to_string();
    let (status, _) = post(&server, "operator", "text/plain", asked).await?;
    assert_eq!(status, 415);

    let url = "http://localhost:1/login/device?code=AB&next=/";
    assert_eq!(open(&server, "nobody", url).await?.0, 401);
    let (status, body) = open(&server, "reader", url).await?;
    let body: Value = serde_json::from_str(&body)?;
    assert_eq!(
        (status, &body["_tag"], &body["requiredScope"]),
        (
            403,
            &json!("EnvironmentScopeRequiredError"),
            &json!("preview:operate")
        )
    );
    assert_eq!(server.tab().await?, Value::Null);

    let (status, body) = open(&server, "operator", &format!("  {url} ")).await?;
    assert_eq!((status, body.as_str()), (200, r#"{"target":"app"}"#));
    let tab = server.tab().await?;
    assert_eq!(
        (&tab["runtime"], &tab["reveal"], &tab["navStatus"]["url"]),
        (&json!("server"), &json!(true), &json!(url))
    );
    assert_eq!(tab["automationOwner"], Value::Null);
    server.stop().await
}
