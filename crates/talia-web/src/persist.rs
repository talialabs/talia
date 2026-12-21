//! `assets.persistChatAttachments` (`ws.ts:1025-1093`): images a client sends
//! inline become files.

use serde_json::{Value, json};
use talia_app::RpcError;

use crate::Web;
use crate::images;
use crate::input::Fields;
use crate::store;

fn failed(message: String) -> RpcError {
    RpcError::Fail(json!({ "_tag": "PersistChatAttachmentsError", "message": message }))
}

pub(crate) async fn run(web: &Web, payload: &Value) -> Result<Value, RpcError> {
    let input = Fields::of(payload)?;
    let thread_id = input.string("threadId")?;
    let message_id = input.string("messageId")?;
    let mut persisted = Vec::new();
    for (index, attachment) in input.array("attachments")?.iter().enumerate() {
        let attachment = Fields::of(attachment)?;
        let name = attachment.string("name")?;
        let mime_type = attachment.string("mimeType")?;
        let size = attachment.integer("sizeBytes", 0, 10 * 1024 * 1024)?;
        let url = attachment.string("dataUrl")?;
        let data = images::parse_data_url(url)
            .filter(|data| data.mime_type == mime_type.to_lowercase())
            .ok_or_else(|| failed(format!("Attachment {name} has an invalid image payload.")))?;
        let bytes = data
            .decode()
            .ok_or_else(|| failed(format!("Attachment {name} is not valid base64.")))?;
        if bytes.len() as u64 != size {
            return Err(failed(format!(
                "Attachment {name} size does not match its payload."
            )));
        }
        let id = store::deterministic_id(thread_id, message_id, index, &bytes)
            .ok_or_else(|| failed("Could not allocate an attachment identifier.".to_owned()))?;
        let file = format!("{id}{}", store::image_extension(mime_type, Some(name)));
        let directory = web.attachments_dir();
        let written = async {
            tokio::fs::create_dir_all(&directory).await?;
            tokio::fs::write(directory.join(file), &bytes).await
        };
        if let Err(error) = written.await {
            tracing::error!(%error, "could not persist a chat attachment");
            return Err(failed(format!("Could not persist attachment {name}.")));
        }
        persisted.push(json!({
            "type": "image",
            "id": id,
            "name": name,
            "mimeType": mime_type,
            "sizeBytes": size,
        }));
    }
    Ok(json!({ "attachments": persisted }))
}
