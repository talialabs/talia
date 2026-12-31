//! `assets.createUrl` (`assets/AssetAccess.ts`, `ws.ts:4734-4815`): what a
//! signed URL names. [`crate::serve`] answers it. Which files of the machine
//! may be named is `talia-files`' to say. Without somebody to look for icons,
//! every project gets the answer upstream gives one without, and the app draws
//! its initials.

use std::path::Path;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD_NO_PAD;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use talia_app::RpcError;
use talia_kernel::{AssetSource, Favicon, FaviconSource};
use talia_model::{ThreadId, TurnItem, TurnItemId};
use talia_rules::{IMAGE_HEADER_BYTES, image_dimensions};
use tokio::io::AsyncReadExt as _;

use crate::Web;
use crate::app_icons::App;
use crate::host_media;
use crate::input::Fields;
use crate::mime;
use crate::serve::plain_mime;
use crate::shrink::Fit;
use crate::store;

pub(crate) const ROUTE: &str = "/api/assets/";

const URL_TTL_MILLIS: i64 = 60 * 60_000;
/// HTML URLs are rounded up to this, so reloads hit the cache.
const HTML_BUCKET_MILLIS: i64 = 30 * 60_000;
const KIND: &str = "attachment";
const FAVICON: &str = "project-favicon";
/// An icon outside its project's folder.
const EXTERNAL_FAVICON: &str = "project-favicon-external";
/// `PROJECT_FAVICON_FALLBACK_MARKER`: the app reads it and does not ask.
const NO_FAVICON: &str = "project-favicon-missing";
/// Icon URLs last to the end of the next half hour, so reloads hit the cache.
const FAVICON_BUCKET_MILLIS: i64 = 30 * 60_000;
const MCP_APP: &str = "mcp-app";
const MEDIA_FILE: &str = "media-file";
const WORKSPACE_FILE: &str = "workspace-file";
const DRAFT_FILE: &str = "draft-workspace-file";
const EXACT_MEDIA: &str = "media-file-exact";
const EXACT_WORKSPACE: &str = "workspace-file-exact";
const TOOL_IMAGE: &str = "tool-output-image";
const THEME_BACKGROUND: &str = "environment-theme-background";
/// The tag of `AssetSourceControlMediaUrlValidationError`.
const NO_HOST_MEDIA: &str = "AssetGitHubMediaUrlValidationError";
const HOST_MEDIA: &str = "github-media";
const APP_ICON: &str = "native-app-icon";
const MAX_URL: usize = 2048;
const MAX_REPOSITORY: usize = 512;
const MAX_PATH: usize = 4096;
const MAX_TOOL_IMAGES: usize = 8;
/// `MAX_TOOL_OUTPUT_IMAGE_BASE64_LENGTH`.
const MAX_TOOL_IMAGE: usize = (10 * 1024 * 1024usize).div_ceil(3) * 4;

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Claims {
    version: u8,
    kind: String,
    pub(crate) attachment_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) download: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) file_name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) mime_type: Option<String>,
    /// `mcp-app`: the document of an MCP app, served with what it runs on.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) render_intent: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) mcp_app_document_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    fit: Option<Fit>,
    expires_at: i64,
}

fn inline_preview_type(extension: &str) -> Option<&'static str> {
    match extension {
        "svg" => Some("image/svg+xml"),
        "pdf" => Some("application/pdf"),
        "html" | "htm" => Some("text/html"),
        _ => mime::preview(&format!("file.{extension}")),
    }
}

/// `encodeURIComponent`, for a name in a URL path.
fn encode(name: &str) -> String {
    talia_prims::js::encode_uri_component(name).unwrap_or_default()
}

/// `downloadContentDisposition`.
pub fn content_disposition(file_name: Option<&str>) -> String {
    let Some(name) = file_name else {
        return "attachment".to_owned();
    };
    let sanitized: String = name
        .chars()
        .map(|c| {
            if c.is_control() || c == '"' || c == '\\' {
                '_'
            } else {
                c
            }
        })
        .collect();
    // Some clients decode percent escapes in the plain form.
    let chars: Vec<char> = sanitized.chars().collect();
    let fallback: String = chars
        .iter()
        .enumerate()
        .map(|(at, &c)| {
            let escape = c == '%'
                && chars
                    .get(at + 1..at + 3)
                    .is_some_and(|pair| pair.iter().all(char::is_ascii_hexdigit));
            if !(' '..='~').contains(&c) || escape {
                // One replacement for each UTF-16 unit, as JavaScript sees it
                // without the `u` flag.
                "_".repeat(c.len_utf16())
            } else {
                c.to_string()
            }
        })
        .collect();
    if fallback == sanitized {
        return format!("attachment; filename=\"{fallback}\"");
    }
    let extended = encode(&sanitized)
        .replace('\'', "%27")
        .replace('(', "%28")
        .replace(')', "%29")
        .replace('*', "%2A");
    format!("attachment; filename=\"{fallback}\"; filename*=UTF-8''{extended}")
}

fn internal(error: impl std::fmt::Display) -> RpcError {
    tracing::error!(%error, "could not issue an asset URL");
    RpcError::Die("Failed to load the asset signing key.".to_owned())
}

async fn header_of(path: &Path) -> std::io::Result<Vec<u8>> {
    let file = tokio::fs::File::open(path).await?;
    let mut bytes = Vec::new();
    file.take(IMAGE_HEADER_BYTES)
        .read_to_end(&mut bytes)
        .await?;
    Ok(bytes)
}

/// The signed claims of an icon's URL.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct FaviconClaims<'a> {
    version: u8,
    kind: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    workspace_root: Option<&'a str>,
    /// `null` for a project without an icon, absent for an external one.
    #[serde(skip_serializing_if = "Option::is_none")]
    relative_path: Option<Option<&'a str>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    file_path: Option<&'a str>,
    expires_at: i64,
}

fn favicon_expiry(web: &Web) -> i64 {
    (web.env
        .get()
        .clock
        .now_millis()
        .div_euclid(FAVICON_BUCKET_MILLIS)
        + 2)
        * FAVICON_BUCKET_MILLIS
}

async fn favicon_url(web: &Web, favicon: &Favicon) -> Result<Value, RpcError> {
    let expires_at = favicon_expiry(web);
    let (kind, workspace_root, relative_path, file_path) = match &favicon.source {
        FaviconSource::Workspace { root, relative } => (
            FAVICON,
            Some(root.as_str()),
            Some(relative.as_deref()),
            None,
        ),
        FaviconSource::External { path } => (EXTERNAL_FAVICON, None, None, Some(path.as_str())),
    };
    let claims = talia_json::to_vec(&FaviconClaims {
        version: 1,
        kind,
        workspace_root,
        relative_path,
        file_path,
        expires_at,
    })
    .map_err(internal)?;
    let token = web.signer.token(&claims).await.map_err(internal)?;
    let mut result = json!({
        "relativeUrl": format!("{ROUTE}{token}/{}", encode(&favicon.name)),
        "expiresAt": expires_at,
    });
    if let Some(source_path) = &favicon.source_path {
        result["sourcePath"] = source_path.as_str().into();
    }
    // talia's own; upstream's web app drops what its schema does not have.
    if let Some(changed_at) = favicon.changed_at {
        result["sourceChangedAt"] = changed_at.into();
    }
    Ok(result)
}

/// The answer for a `project-favicon` resource.
async fn favicon(web: &Web, payload: &Value, resource: &Fields<'_>) -> Result<Value, RpcError> {
    let found = match web.favicons.get() {
        Some(favicons) => favicons
            .locate(&payload["resource"])
            .await
            .map_err(RpcError::Fail)?,
        // Nobody looks: fetching the URL finds nothing, there as here.
        None => Favicon {
            source: FaviconSource::Workspace {
                root: resource.string("cwd")?.to_owned(),
                relative: None,
            },
            name: NO_FAVICON.to_owned(),
            source_path: None,
            changed_at: None,
        },
    };
    favicon_url(web, &found).await
}

/// The image beside a published theme; whether there is one is seen when the
/// URL is fetched.
async fn theme_background(web: &Web, resource: &Fields<'_>) -> Result<Value, RpcError> {
    let theme_id = resource.name("themeId", 48)?;
    let mut values = claims_of(THEME_BACKGROUND);
    values.insert("themeId".into(), theme_id.into());
    answer(web, values, &format!("{theme_id}-background")).await
}

/// A URL for a picture the source control host gives only to a login.
async fn host_media_url(web: &Web, resource: &Fields<'_>) -> Result<Value, RpcError> {
    let cwd = resource.name("cwd", MAX_PATH)?;
    let url = resource.name("url", MAX_URL)?;
    let repository = match resource.optional("repository")? {
        Some(_) => Some(resource.name("repository", MAX_REPOSITORY)?),
        None => None,
    };
    // Where nothing reads that address, the app loads it as it was written.
    let claimed = web.host_media.get().and_then(|host| host.claim(url));
    let Some(media) = claimed else {
        return Err(RpcError::Fail(json!({ "_tag": NO_HOST_MEDIA })));
    };
    let mut values = claims_of(HOST_MEDIA);
    values.insert("cwd".into(), cwd.into());
    values.insert("url".into(), media.fetch_url.into());
    if let Some(repository) = repository {
        values.insert("repository".into(), repository.into());
    }
    answer(web, values, &media.file_name).await
}

/// `assets.createUrl`.
pub(crate) async fn create_url(web: &Web, payload: &Value) -> Result<Value, RpcError> {
    let resource = Fields::of(payload)?.object("resource")?;
    let tag = resource.string("_tag")?;
    match tag {
        FAVICON => return favicon(web, payload, &resource).await,
        MEDIA_FILE | WORKSPACE_FILE | DRAFT_FILE => {
            return file(web, &resource, tag, Fit::of(&payload["fit"])).await;
        }
        TOOL_IMAGE => return tool_image_url(web, &resource).await,
        // Looked for when it is fetched, not now.
        APP_ICON => {
            let app = App::of(&resource.object("app")?)?;
            let mut values = claims_of(APP_ICON);
            values.insert("app".into(), app.value());
            return answer(web, values, "native-app-icon.png").await;
        }
        // Published themes go to every client, so any may read their images.
        THEME_BACKGROUND => return theme_background(web, &resource).await,
        HOST_MEDIA => return host_media_url(web, &resource).await,
        KIND => {}
        _ => {
            return Err(RpcError::Die(format!(
                "Assets of kind {tag} are not available on this server yet"
            )));
        }
    }
    let id = resource.name("attachmentId", 256)?;
    let Some(path) = store::path_by_id(&web.attachments_dir(), id).await else {
        return Err(RpcError::Fail(json!({
            "_tag": "AssetAttachmentNotFoundError",
            "resource": payload["resource"],
        })));
    };
    let claimed = resource.optional("mimeType")?;
    let asked_inline = resource.optional("disposition")? == Some("inline");
    let file_name = resource.optional("fileName")?;

    let extension = store::parse_id(id).and_then(|parsed| parsed.extension);
    let video = claimed
        .map(|m| talia_prims::js::trim(m.split(';').next().unwrap_or_default()))
        .filter(|m| {
            m.split_once('/').is_some_and(|(kind, sub)| {
                kind.eq_ignore_ascii_case("video") && plain_mime(&format!("video/{sub}"))
            })
        });
    let inline = extension
        .as_deref()
        .filter(|_| asked_inline)
        .and_then(inline_preview_type);
    let dimensions = match extension {
        Some(_) => None,
        None => header_of(&path)
            .await
            .ok()
            .and_then(|bytes| image_dimensions(&bytes)),
    };
    let download = extension.is_some() && video.is_none() && inline.is_none();
    // A type the client names is kept only where it cannot make the bytes
    // render as a document.
    let mime_type = inline.or(video).or(if download { claimed } else { None });

    let mut expires_at = web.env.get().clock.now_millis() + URL_TTL_MILLIS;
    if mime_type == Some("text/html") {
        expires_at = (expires_at + HTML_BUCKET_MILLIS - 1).div_euclid(HTML_BUCKET_MILLIS)
            * HTML_BUCKET_MILLIS;
    }
    let app = resource.optional("renderIntent")? == Some(MCP_APP) && inline == Some("text/html");
    let document = resource.optional("mcpAppDocumentId")?.filter(|_| app);
    let claims = talia_json::to_vec(&Claims {
        version: 1,
        kind: KIND.to_owned(),
        attachment_id: id.to_owned(),
        download: download.then_some(true),
        file_name: file_name.map(str::to_owned),
        mime_type: mime_type.map(str::to_owned),
        render_intent: app.then(|| MCP_APP.to_owned()),
        mcp_app_document_id: document.map(str::to_owned),
        fit: dimensions.and_then(|_| Fit::of(&payload["fit"])),
        expires_at,
    })
    .map_err(internal)?;
    let token = web.signer.token(&claims).await.map_err(internal)?;
    let name = match file_name {
        Some(name) => name.to_owned(),
        None => path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default(),
    };
    let mut result = json!({
        "relativeUrl": format!("{ROUTE}{token}/{}", encode(&name)),
        "expiresAt": expires_at,
    });
    if document.is_some() {
        result["mcpAppDocumentProof"] = document_proof(web, &token).await.map_err(internal)?.into();
    }
    if let Some((width, height)) = dimensions {
        result["imageDimensions"] = json!({ "width": width, "height": height });
    }
    Ok(result)
}

/// `resource` as upstream decodes it: trimmed, and nothing it does not know.
fn decoded(resource: &Fields<'_>, tag: &str) -> Result<Value, RpcError> {
    let mut fields = Map::new();
    fields.insert("_tag".into(), tag.into());
    if tag == DRAFT_FILE {
        fields.insert("cwd".into(), resource.name("cwd", MAX_PATH)?.into());
    } else {
        let thread = resource.name("threadId", usize::MAX)?;
        fields.insert("threadId".into(), thread.into());
    }
    fields.insert("path".into(), resource.name("path", MAX_PATH)?.into());
    if tag != WORKSPACE_FILE {
        match resource.optional("disposition")? {
            None => {}
            Some("attachment") => {
                fields.insert("disposition".into(), "attachment".into());
            }
            Some(_) => {
                return Err(RpcError::Die(
                    "Expected \"attachment\"\n  at [\"disposition\"]".to_owned(),
                ));
            }
        }
    }
    if tag == MEDIA_FILE && resource.flag("hostOnly")? {
        fields.insert("hostOnly".into(), true.into());
    }
    Ok(fields.into())
}

async fn dimensions_of(file: std::fs::File) -> Option<(u32, u32)> {
    let mut bytes = Vec::new();
    tokio::fs::File::from_std(file)
        .take(IMAGE_HEADER_BYTES)
        .read_to_end(&mut bytes)
        .await
        .ok()?;
    image_dimensions(&bytes)
}

/// The claims of `values`, signed, as the answer for `name`.
async fn answer(web: &Web, mut values: Map<String, Value>, name: &str) -> Result<Value, RpcError> {
    let expires_at = web.env.get().clock.now_millis() + URL_TTL_MILLIS;
    values.insert("expiresAt".into(), expires_at.into());
    let claims = talia_json::to_vec(&values).map_err(internal)?;
    let token = web.signer.token(&claims).await.map_err(internal)?;
    Ok(json!({
        "relativeUrl": format!("{ROUTE}{token}/{}", encode(name)),
        "expiresAt": expires_at,
    }))
}

fn claims_of(kind: &str) -> Map<String, Value> {
    let mut values = Map::new();
    values.insert("version".into(), 1.into());
    values.insert("kind".into(), kind.into());
    values
}

/// A file of the machine: `media-file`, `workspace-file`, `draft-workspace-file`.
async fn file(
    web: &Web,
    resource: &Fields<'_>,
    tag: &str,
    fit: Option<Fit>,
) -> Result<Value, RpcError> {
    let Some(files) = web.files.get() else {
        return Err(RpcError::Die(
            "Files are not served on this server".to_owned(),
        ));
    };
    let located = files
        .locate(&decoded(resource, tag)?)
        .await
        .map_err(RpcError::Fail)?;
    let values = match located.source {
        AssetSource::MediaFile {
            path,
            download,
            device,
            inode,
        } => {
            let mut values = claims_of(EXACT_MEDIA);
            values.insert("filePath".into(), path.into());
            if download {
                values.insert("download".into(), true.into());
            } else if let Some(fit) = fit {
                values.insert("fit".into(), json!(fit));
            }
            values.insert("device".into(), device.into());
            values.insert("inode".into(), inode.into());
            values
        }
        AssetSource::WorkspaceFile { root, relative } => {
            let mut values = claims_of(EXACT_WORKSPACE);
            values.insert("workspaceRoot".into(), root.into());
            values.insert("relativePath".into(), relative.into());
            values
        }
        AssetSource::Preview { root, base, entry } => {
            let mut values = claims_of(WORKSPACE_FILE);
            values.insert("workspaceRoot".into(), root.into());
            values.insert("baseRelativePath".into(), base.into());
            if let Some(entry) = entry {
                values.insert("entryFileName".into(), entry.into());
            }
            values
        }
    };
    let dimensions = match located.image {
        Some(file) => dimensions_of(file).await,
        None => None,
    };
    let mut result = answer(web, values, &located.name).await?;
    if let Some((width, height)) = dimensions {
        result["imageDimensions"] = json!({ "width": width, "height": height });
    }
    if let Some(revision) = located.revision {
        result["fileRevision"] = revision.into();
    }
    Ok(result)
}

/// One image in the output of a tool.
#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ToolImage {
    thread_id: String,
    item_id: String,
    index: u64,
}

/// `readToolOutputImage`.
fn output_image(block: &Value) -> Option<(String, Option<&str>)> {
    if block.get("type")? != "image" {
        return None;
    }
    let source = block.get("source").filter(|source| source.is_object());
    if source.is_some_and(|source| source["type"] != "base64") {
        return None;
    }
    let (mime_type, data) = match source {
        Some(source) => (source.get("media_type"), source.get("data")),
        None => (block.get("mimeType"), block.get("data")),
    };
    let mime_type = mime_type?.as_str()?.to_lowercase();
    matches!(
        mime_type.as_str(),
        "image/gif" | "image/jpeg" | "image/png" | "image/webp"
    )
    .then_some((mime_type, data.and_then(Value::as_str)))
}

/// `toolOutputImages` (`shared/toolOutput.ts`): the raster images of a result,
/// with their data where they carry it. Agent SVG or HTML is never one.
pub(crate) fn output_images(output: &Value) -> Vec<(String, Option<&str>)> {
    let blocks: &[Value] = match output {
        Value::Array(blocks) => blocks,
        _ => match output.get("content") {
            Some(Value::Array(blocks)) => blocks,
            _ => std::slice::from_ref(output),
        },
    };
    blocks
        .iter()
        .filter_map(output_image)
        .take(MAX_TOOL_IMAGES)
        .collect()
}

/// `Buffer.from(text, "base64")`: what is not of the alphabet is skipped.
fn lenient_base64(text: &str) -> Option<Vec<u8>> {
    let mut clean: Vec<u8> = text
        .bytes()
        .take_while(|&b| b != b'=')
        .filter_map(|b| match b {
            b'-' => Some(b'+'),
            b'_' => Some(b'/'),
            _ => (b.is_ascii_alphanumeric() || b == b'+' || b == b'/').then_some(b),
        })
        .collect();
    if clean.len() % 4 == 1 {
        clean.pop();
    }
    let engine = base64::engine::GeneralPurpose::new(
        &base64::alphabet::STANDARD,
        STANDARD_NO_PAD
            .config()
            .with_decode_allow_trailing_bits(true),
    );
    engine.decode(clean).ok()
}

/// The type and bytes of the image, `None` when there is no such one. `Err` when
/// the item could not be read.
pub(crate) async fn tool_image(
    web: &Web,
    wanted: &ToolImage,
) -> Result<Option<(String, Vec<u8>)>, String> {
    let Some(reads) = web.reads.get() else {
        return Ok(None);
    };
    let (Ok(thread), Ok(item)) = (
        ThreadId::new(wanted.thread_id.clone()),
        TurnItemId::new(wanted.item_id.clone()),
    ) else {
        return Ok(None);
    };
    let item = reads
        .turn_item(&thread, &item)
        .await
        .map_err(|error| error.to_string())?;
    let Some(TurnItem::DynamicTool(tool)) = item else {
        return Ok(None);
    };
    let Some(output) = tool.output.flatten() else {
        return Ok(None);
    };
    let index = usize::try_from(wanted.index).unwrap_or(usize::MAX);
    Ok(output_images(&output)
        .into_iter()
        .nth(index)
        .and_then(|(mime_type, data)| {
            let data = data.filter(|data| data.len() <= MAX_TOOL_IMAGE)?;
            Some((mime_type, lenient_base64(data)?))
        }))
}

async fn tool_image_url(web: &Web, resource: &Fields<'_>) -> Result<Value, RpcError> {
    let wanted = ToolImage {
        thread_id: resource.name("threadId", usize::MAX)?.to_owned(),
        item_id: resource.name("itemId", usize::MAX)?.to_owned(),
        index: resource.integer("index", 0, (1 << 53) - 1)?,
    };
    let echoed = json!({
        "_tag": TOOL_IMAGE,
        "threadId": wanted.thread_id,
        "itemId": wanted.item_id,
        "index": wanted.index,
    });
    let image = tool_image(web, &wanted).await.map_err(|error| {
        RpcError::Fail(json!({
            "_tag": "AssetWorkspaceAssetInspectionError",
            "resource": echoed,
            "cause": { "name": "OrchestratorProjectionError", "message": error },
        }))
    })?;
    let Some((mime_type, bytes)) = image else {
        return Err(RpcError::Fail(json!({
            "_tag": "AssetWorkspaceAssetNotFoundError",
            "resource": echoed,
        })));
    };
    let mut values = claims_of(TOOL_IMAGE);
    values.insert("threadId".into(), wanted.thread_id.into());
    values.insert("itemId".into(), wanted.item_id.into());
    values.insert("index".into(), wanted.index.into());
    let name = format!(
        "image-{}.{}",
        wanted.index + 1,
        mime_type.get("image/".len()..).unwrap_or_default()
    );
    let mut result = answer(web, values, &name).await?;
    if let Some((width, height)) = image_dimensions(&bytes) {
        result["imageDimensions"] = json!({ "width": width, "height": height });
    }
    Ok(result)
}

/// What the frame's host and the document it frames both know: the host asked
/// for this document.
pub(crate) async fn document_proof(web: &Web, token: &str) -> std::io::Result<String> {
    let payload = token.split('.').next().unwrap_or_default();
    let text = format!("mcp-app-document:{payload}");
    web.signer.sign(&text).await
}

/// What a token was signed for.
pub(crate) enum Signed {
    Attachment(Claims),
    Favicon(FaviconSource),
    File(AssetSource),
    ToolImage(ToolImage),
    /// The id of the theme.
    ThemeBackground(String),
    HostMedia(host_media::Wanted),
    AppIcon(App),
}

/// With the room the client has for it, if it is a picture that may be sent smaller.
pub(crate) async fn signed(web: &Web, token: &str) -> Option<(Signed, Option<Fit>)> {
    let mut parts = token.split('.');
    let payload = parts.next().filter(|p| !p.is_empty())?;
    let signature = parts.next().filter(|p| !p.is_empty())?;
    let claims = web.signer.open(payload, signature).await?;
    let claims: Value = serde_json::from_slice(&claims).ok()?;
    let usable =
        claims["version"] == 1 && claims["expiresAt"].as_i64()? > web.env.get().clock.now_millis();
    if !usable {
        return None;
    }
    let fit = Fit::of(&claims["fit"]);
    let text = |name: &str| claims[name].as_str().map(str::to_owned);
    let signed = match claims["kind"].as_str()? {
        KIND => serde_json::from_value(claims).ok().map(Signed::Attachment),
        FAVICON => Some(Signed::Favicon(FaviconSource::Workspace {
            root: text("workspaceRoot")?,
            relative: text("relativePath"),
        })),
        EXTERNAL_FAVICON => Some(Signed::Favicon(FaviconSource::External {
            path: text("filePath")?,
        })),
        EXACT_MEDIA => Some(Signed::File(AssetSource::MediaFile {
            path: text("filePath")?,
            download: claims["download"] == true,
            device: text("device")?,
            inode: text("inode")?,
        })),
        EXACT_WORKSPACE => Some(Signed::File(AssetSource::WorkspaceFile {
            root: text("workspaceRoot")?,
            relative: text("relativePath")?,
        })),
        WORKSPACE_FILE => Some(Signed::File(AssetSource::Preview {
            root: text("workspaceRoot")?,
            base: text("baseRelativePath")?,
            entry: text("entryFileName"),
        })),
        TOOL_IMAGE => serde_json::from_value(claims).ok().map(Signed::ToolImage),
        THEME_BACKGROUND => Some(Signed::ThemeBackground(
            claims["themeId"].as_str()?.to_owned(),
        )),
        HOST_MEDIA => Some(Signed::HostMedia(host_media::Wanted {
            url: text("url")?,
            cwd: text("cwd")?,
            repository: text("repository"),
            expires_at: claims["expiresAt"].as_i64()?,
        })),
        APP_ICON => App::of(&Fields::of(&claims["app"]).ok()?)
            .ok()
            .map(Signed::AppIcon),
        _ => None,
    };
    Some((signed?, fit))
}
