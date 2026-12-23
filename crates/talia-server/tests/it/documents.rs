//! An attached document is read by the program itself, run once more for it.

use serde_json::json;
use talia_contracts_rpc::AttachmentsCreateUploadUrlRpc;
use talia_documents::extracted;

use crate::client::Client;
use crate::first_turn::upload;
use crate::server::{Home, Server};

#[tokio::test]
async fn an_uploaded_document_gets_its_text_and_a_broken_one_ends_nothing() {
    let home = Home::new();
    let server = Server::start(&home).await;
    let mut client = Client::connect(&server).await;
    for (name, bytes, text) in [
        ("broken.docx", "not an archive", None),
        (
            "note.rtf",
            "{\\rtf1 Hello from a document}",
            Some("Hello from a document"),
        ),
    ] {
        let ticket = client
            .call::<AttachmentsCreateUploadUrlRpc>(json!({
                "type": "file", "name": name, "mimeType": "application/octet-stream",
                "sizeBytes": bytes.len(),
            }))
            .await;
        let ticket = serde_json::to_value(ticket.expect("a ticket")).expect("JSON");
        let path = ticket["relativeUrl"].as_str().expect("a path");
        upload(&server, path, bytes.as_bytes()).await;
        let id = ticket["attachmentId"].as_str().expect("an id");
        let extension = name.rsplit('.').next().expect("an extension");
        let file = home
            .state_dir()
            .join("attachments")
            .join(format!("{id}.{extension}"));
        let found = extracted(&file).and_then(|text| std::fs::read_to_string(text).ok());
        assert_eq!(found.as_deref(), text, "{name}");
    }
}
