//! What `GitCafe`'s answers say, in the pages' shapes
//! (`gitCafePullRequestJson.ts`).

use std::collections::HashMap;

use indexmap::IndexMap;
use serde_json::{Map, Value, json};
use talia_prims::DateTimeUtc;
use url::Url;

use crate::github::rows::ListRow;

fn items(value: &Value) -> impl Iterator<Item = &Value> {
    value.as_array().into_iter().flatten()
}

fn text(value: &Value) -> &str {
    value.as_str().unwrap_or_default()
}

/// An avatar's address; `GitCafe` names its own by path.
pub(crate) fn avatar(url: &Value, host: &str) -> Option<String> {
    let base = Url::parse(&format!("https://{host}")).ok()?;
    Some(base.join(url.as_str()?).ok()?.to_string())
}

pub(crate) fn actor(actor: &Value, host: &str) -> Option<Value> {
    let kind = actor["kind"].as_str()?;
    if kind == "unavailable" {
        return None;
    }
    let local = kind == "local";
    let login = actor[if local { "handle" } else { "login" }].as_str()?;
    let name = if local {
        actor["displayName"].clone()
    } else {
        Value::Null
    };
    let mut found = json!({ "login": login, "name": name });
    // A mirrored GitHub account says it is a bot by its account type.
    if (local && actor["bot"] == true) || (kind == "github" && actor["accountType"] == "bot") {
        found["isBot"] = json!(true);
    }
    found["avatarUrl"] = json!(avatar(&actor["avatarUrl"], host));
    Some(found)
}

/// The actors of `[{actor}]`.
pub(crate) fn actors(entries: &Value, host: &str) -> Vec<Value> {
    items(entries)
        .filter_map(|entry| actor(&entry["actor"], host))
        .collect()
}

/// The logins a review request of one of `entries` goes by.
fn requested(entries: &Value, host: &str) -> Vec<String> {
    let mut logins = Vec::new();
    for entry in items(entries) {
        let who = &entry["actor"];
        let Some(found) = actor(who, host) else {
            continue;
        };
        logins.push(text(&found["login"]).to_owned());
        if who["kind"] == "github"
            && let Some(handle) = who["linkedProfile"]["handle"].as_str()
        {
            logins.push(handle.to_owned());
        }
    }
    logins
}

pub(crate) fn labels(pull: &Value) -> Vec<Value> {
    items(&pull["labels"])
        .map(|label| json!({ "name": label["name"], "color": label["color"] }))
        .collect()
}

pub(crate) fn page_url(host: &str, repository: &str, number: u64) -> String {
    format!("https://{host}/{repository}/pulls/{number}")
}

/// A pull request as a row of the list.
pub(crate) fn row(pull: &Value, host: &str, repository: &str) -> ListRow {
    let number = pull["number"].as_u64().unwrap_or_default();
    let mut fields = Map::new();
    let mut put = |key: &str, value: Value| {
        fields.insert(key.to_owned(), value);
    };
    put("title", pull["title"].clone());
    put("url", json!(page_url(host, repository, number)));
    put("author", json!(actor(&pull["author"], host)));
    put("headBranch", pull["sourceBranch"].clone());
    put("baseBranch", pull["targetBranch"].clone());
    put("state", pull["state"].clone());
    put("isDraft", json!(pull["draft"] == true));
    put("mergeability", json!("unknown"));
    put("additions", json!(0));
    put("deletions", json!(0));
    put("createdAt", pull["createdAt"].clone());
    put("labels", json!(labels(pull)));
    ListRow {
        repository: None,
        number,
        node_id: None,
        updated_at: text(&pull["updatedAt"]).to_owned(),
        is_draft: pull["draft"] == true,
        review_decision: None,
        checks_state: None,
        requested: requested(&pull["reviewers"], host),
        team_requested: false,
        stack: None,
        fields,
    }
}

/// GitHub's merge counts as soon as `GitCafe` records it, ahead of the sync
/// that reports it: when it was merged.
pub(crate) fn settled_merge(pull: &Value) -> Option<&Value> {
    let merge = &pull["providerMerge"];
    (pull["state"] == "open" && merge.is_object()).then(|| &merge["mergedAt"])
}

/// What the viewer may do with a pull request's conversation
/// (`toViewerPermissions`), of what this server does.
pub(crate) fn viewer_permissions(pull: &Value) -> Value {
    let may = &pull["capabilities"];
    let (edit, merge) = (may["edit"] == true, may["merge"] == true);
    let comment = may["comment"] == true && (pull["lockedAt"].is_null() || may["moderate"] == true);
    let (open, draft) = (pull["state"] == "open", pull["draft"] == true);
    let mut actions = Vec::new();
    if edit && open {
        actions.extend([if draft { "ready" } else { "draft" }, "close"]);
    } else if edit && pull["state"] == "closed" {
        actions.push("reopen");
    }
    if merge && open && !draft {
        actions.push("merge");
    }
    // The host refuses an author's approval and request for changes.
    let viewer = pull["viewerActorId"].as_str();
    let author = &pull["author"];
    let authored = viewer.is_some()
        && (author["actorId"].as_str() == viewer
            || (author["kind"] == "github"
                && author["linkedProfile"]["actorId"].as_str() == viewer));
    let verdicts: &[&str] = match (may["review"] == true, authored) {
        (false, _) => &[],
        (true, true) => &["comment"],
        (true, false) => &["approve", "request-changes", "comment"],
    };
    json!({
        "actions": actions,
        "stackRebase": merge,
        "comment": comment,
        "resolve": comment,
        "verdicts": verdicts,
        "requestReviewers": edit && open,
        "labels": edit && open,
        "editChangeRequest": edit,
        "updateMethods": [],
    })
}

fn check_status(check: &Value) -> &'static str {
    if check["status"] != "completed" {
        return "pending";
    }
    match check["conclusion"].as_str() {
        Some("success") => "success",
        Some("neutral") => "neutral",
        Some("skipped") => "skipped",
        Some("cancelled") => "cancelled",
        Some("action_required") => "action-required",
        _ => "failure",
    }
}

/// A check run's id, which grows with each run; a commit status has none.
fn run_order(check: &Value) -> Option<(usize, &str)> {
    let id = check["id"].as_str()?;
    if id.is_empty() || !id.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let id = id.trim_start_matches('0');
    Some((id.len(), id))
}

/// Each check's newest run, failures first (`toChecks`).
pub(crate) fn checks(runs: &[Value]) -> Vec<Value> {
    let mut kept: Vec<&Value> = Vec::new();
    let mut newest: HashMap<String, usize> = HashMap::new();
    for check in runs {
        let Some(order) = run_order(check) else {
            kept.push(check);
            continue;
        };
        let key = json!([check["provider"], check["githubApp"], check["name"]]).to_string();
        match newest.get(&key) {
            None => {
                newest.insert(key, kept.len());
                kept.push(check);
            }
            Some(&at) if run_order(kept[at]).is_some_and(|held| order > held) => kept[at] = check,
            Some(_) => {}
        }
    }
    let mut checks: Vec<Value> = kept
        .into_iter()
        .map(|check| {
            json!({
                "name": check["name"],
                "status": check_status(check),
                "description": check["summary"],
                "url": check["detailsUrl"],
            })
        })
        .collect();
    checks.sort_by_key(|check| !matches!(check["status"].as_str(), Some("failure" | "cancelled")));
    checks
}

/// Whether a strategy may be used (`mergeStrategyOpen`).
pub(crate) fn strategy_open(merge: &Value, strategy: &str) -> bool {
    merge["permitted"] != false
        && items(&merge["strategies"]).any(|each| each == strategy)
        && !items(&merge["blockers"])
            .any(|blocker| items(&blocker["blockedStrategies"]).any(|each| each == strategy))
}

/// The emoji a reaction is made with (`REACTION_EMOJI`).
pub(crate) fn reaction_emoji(content: &str) -> Option<&'static str> {
    Some(match content {
        "thumbs-up" => "👍",
        "thumbs-down" => "👎",
        "laugh" => "😄",
        "hooray" => "🎉",
        "confused" => "😕",
        "heart" => "❤️",
        "rocket" => "🚀",
        "eyes" => "👀",
        _ => return None,
    })
}

pub(crate) fn reaction_content(emoji: &str) -> Option<&'static str> {
    Some(match emoji.replace('\u{FE0F}', "").as_str() {
        "👍" => "thumbs-up",
        "👎" => "thumbs-down",
        "😄" => "laugh",
        "🎉" => "hooray",
        "😕" => "confused",
        "❤" => "heart",
        "🚀" => "rocket",
        "👀" => "eyes",
        _ => return None,
    })
}

/// The reactions to the pull request, and those to each comment.
struct Reactions {
    pull: Vec<Value>,
    comments: HashMap<String, Vec<Value>>,
}

fn reactions(entries: &[Value], host: &str) -> Reactions {
    let mut found = Reactions {
        pull: Vec::new(),
        comments: HashMap::new(),
    };
    for entry in entries {
        let emoji = &entry["emoji"];
        let value = emoji["value"]
            .as_str()
            .filter(|_| emoji["kind"] == "unicode");
        let Some(content) = value.and_then(reaction_content) else {
            continue;
        };
        let logins: Vec<Value> = items(&entry["reactors"])
            .filter_map(|who| Some(actor(who, host)?["login"].clone()))
            .collect();
        let reaction = json!({
            "content": content,
            "count": entry["count"],
            "actors": logins,
            "viewerHasReacted": !entry["viewerReactionId"].is_null(),
        });
        let subject = &entry["subject"];
        match subject["kind"].as_str() {
            Some("pull_request") => found.pull.push(reaction),
            Some("pull_request_comment") => found
                .comments
                .entry(text(&subject["id"]).to_owned())
                .or_default()
                .push(reaction),
            _ => {}
        }
    }
    found
}

/// The parts of a conversation as `GitCafe` answers them.
pub(crate) struct Conversation<'a> {
    pub comments: &'a [Value],
    pub reviews: &'a [Value],
    pub commits: &'a [Value],
    /// Absent where they could not be read.
    pub reactions: Option<&'a [Value]>,
    pub head: Option<&'a str>,
    pub truncated: bool,
}

/// A comment on a line of code.
fn on_a_line(comment: &Value) -> bool {
    !text(&comment["path"]).is_empty()
        && comment["line"].as_u64().is_some_and(|line| line >= 1)
        && !comment["side"].is_null()
}

/// `toActivity`.
pub(crate) fn activity(said: &Conversation<'_>, host: &str) -> Value {
    let reactions = said.reactions.map(|found| reactions(found, host));
    let remark = |comment: &Value| {
        let mut remark = json!({
            "id": comment["id"],
            "author": actor(&comment["author"], host),
            "body": text(&comment["body"]),
            "createdAt": comment["createdAt"],
            "url": null,
        });
        if comment["capabilities"].is_object() {
            remark["canEdit"] = comment["capabilities"]["edit"].clone();
        }
        if let Some(reactions) = &reactions {
            let own = reactions.comments.get(text(&comment["id"]));
            remark["reactions"] = json!(own.cloned().unwrap_or_default());
        }
        remark
    };
    let mut ordered: Vec<&Value> = said.comments.iter().collect();
    ordered.sort_by_key(|comment| text(&comment["createdAt"]));
    let mut threads: IndexMap<&str, Vec<&Value>> = IndexMap::new();
    for comment in ordered.iter().filter(|comment| on_a_line(comment)) {
        threads
            .entry(text(&comment["threadId"]))
            .or_default()
            .push(comment);
    }
    let threads: Vec<Value> = threads
        .into_iter()
        .filter_map(|(id, group)| {
            let (first, latest) = (group.first()?, group.last()?);
            let root = group
                .iter()
                .find(|comment| comment["id"] == comment["threadId"]);
            let latest = latest["commitOid"].as_str();
            let mut thread = json!({
                "id": id,
                "path": first["path"],
                "line": first["line"],
                "side": first["side"],
                "isResolved": root.is_some_and(|root| !root["resolvedAt"].is_null()),
                "isOutdated": said
                    .head
                    .zip(latest)
                    .is_some_and(|(head, latest)| head != latest),
                "comments": group.iter().map(|comment| remark(comment)).collect::<Vec<_>>(),
            });
            if let Some(root) = root
                && root["capabilities"].is_object()
            {
                let resolved = !root["resolvedAt"].is_null();
                let may = if resolved { "unresolve" } else { "resolve" };
                thread["canResolve"] = root["capabilities"][may].clone();
            }
            Some(thread)
        })
        .collect();
    let mut comments: Vec<Value> = ordered
        .iter()
        .map(|comment| {
            let mut entry = remark(comment);
            let path = &comment["path"];
            entry["kind"] = json!(if path.is_null() {
                "issue-comment"
            } else {
                "review-comment"
            });
            entry["path"] = path.clone();
            entry["reviewState"] = Value::Null;
            entry
        })
        .collect();
    comments.extend(said.reviews.iter().map(|review| {
        let state = match review["verdict"].as_str() {
            _ if !review["dismissedAt"].is_null() => "dismissed",
            Some("approve") => "approved",
            Some("request_changes") => "changes_requested",
            _ => "commented",
        };
        json!({
            "id": review["id"],
            "kind": "review",
            "author": actor(&review["author"], host),
            "body": text(&review["body"]),
            "createdAt": review["createdAt"],
            "url": null,
            "path": null,
            "reviewState": state,
        })
    }));
    comments.sort_by(|a, b| text(&a["createdAt"]).cmp(text(&b["createdAt"])));
    let commits: Vec<Value> = said
        .commits
        .iter()
        .map(|commit| {
            let seconds = commit["time"].as_f64().unwrap_or_default();
            let at = DateTimeUtc::from_millis((seconds * 1_000.0) as i64);
            json!({
                "oid": commit["oid"],
                "messageHeadline": commit["summary"],
                "committedDate": at.map(DateTimeUtc::format_iso),
            })
        })
        .collect();
    let mut activity = json!({
        "comments": comments,
        "commentCount": said.comments.len() + said.reviews.len(),
        "commentsTruncated": said.truncated,
        "reviewThreads": threads,
        "commits": commits,
    });
    if let Some(reactions) = reactions {
        activity["reactions"] = json!(reactions.pull);
    }
    activity
}

/// `toStack`.
pub(crate) fn stack(stack: &Value, host: &str, repository: &str) -> Value {
    let mut members: Vec<&Value> = items(&stack["members"]).collect();
    members.sort_by_key(|member| member["position"].as_u64());
    let layers: Vec<Value> = members
        .into_iter()
        .map(|member| {
            let mut layer = json!({
                "number": member["pullRequestNumber"],
                "title": member["title"],
                "headBranch": member["sourceBranch"],
                "state": member["state"],
                "isDraft": member["draft"],
            });
            if member["headOid"].is_string() {
                layer["headSha"] = member["headOid"].clone();
            }
            layer
        })
        .collect();
    json!({
        "id": stack["id"],
        "number": stack["number"],
        "url": format!("https://{host}/{repository}/stacks/{}", stack["number"]),
        "base": stack["landingBase"],
        "layers": layers,
    })
}

pub(crate) fn detailable_paths(files: &[Value]) -> Vec<&str> {
    files
        .iter()
        .filter(|file| file["binary"] != true && file["tooLarge"] != true)
        .filter_map(|file| file["path"].as_str())
        .collect()
}

/// Each of `files` with its hunks, where `details` has them.
pub(crate) fn with_details(files: &[Value], details: &[Value]) -> Vec<Value> {
    let by_path: HashMap<&str, &Value> = details
        .iter()
        .map(|file| (text(&file["path"]), file))
        .collect();
    files
        .iter()
        .map(|file| (*by_path.get(text(&file["path"])).unwrap_or(&file)).clone())
        .collect()
}

/// A path as a patch header writes it (`quoteGitPatchPath`); one ending in
/// white space is quoted too, as diff parsers trim header lines.
fn quoted(path: &str) -> String {
    let plain = !path
        .chars()
        .any(|c| matches!(c, '"' | '\\' | '\0'..='\x1f' | '\x7f'));
    if plain {
        let trailing = path
            .chars()
            .next_back()
            .is_some_and(talia_prims::js::is_js_whitespace);
        return match trailing {
            true => format!("\"{path}\""),
            false => path.to_owned(),
        };
    }
    let mut body = String::from("\"");
    for character in path.chars() {
        match character {
            '"' => body.push_str("\\\""),
            '\\' => body.push_str("\\\\"),
            '\x07' => body.push_str("\\a"),
            '\x08' => body.push_str("\\b"),
            '\t' => body.push_str("\\t"),
            '\n' => body.push_str("\\n"),
            '\x0b' => body.push_str("\\v"),
            '\x0c' => body.push_str("\\f"),
            '\r' => body.push_str("\\r"),
            '\0'..='\x1f' | '\x7f' => body.push_str(&format!("\\{:03o}", u32::from(character))),
            other => body.push(other),
        }
    }
    body.push('"');
    body
}

fn end_marker(origin: &str) -> bool {
    matches!(origin, "=" | ">" | "<")
}

const NO_NEWLINE: &str = "\\ No newline at end of file";

fn hunk_lines(hunk: &Value, lines: &mut Vec<String>) {
    lines.push(format!(
        "@@ -{},{} +{},{} @@",
        hunk["oldStart"], hunk["oldLines"], hunk["newStart"], hunk["newLines"]
    ));
    let within: Vec<&Value> = items(&hunk["lines"]).collect();
    for (index, line) in within.iter().enumerate() {
        let origin = text(&line["origin"]);
        if end_marker(origin) {
            lines.push(NO_NEWLINE.to_owned());
            continue;
        }
        let content = text(&line["content"]);
        let whole = content.strip_suffix('\n');
        lines.push(format!("{origin}{}", whole.unwrap_or(content)));
        let followed = within
            .get(index + 1)
            .is_some_and(|next| end_marker(text(&next["origin"])));
        if matches!(origin, "+" | "-" | " ") && whole.is_none() && !followed {
            lines.push(NO_NEWLINE.to_owned());
        }
    }
}

/// The patch of a page of changed files (`toDiff`).
pub(crate) fn diff(files: &[Value], next: Option<String>) -> Value {
    let mut chunks = Vec::new();
    let mut omitted = Vec::new();
    for file in files {
        let path = text(&file["path"]);
        let old_path = file["oldPath"].as_str().unwrap_or(path);
        let status = text(&file["status"]);
        let a = quoted(&format!("a/{old_path}"));
        let b = quoted(&format!("b/{path}"));
        let before = if status == "added" { "/dev/null" } else { &a };
        let after = if status == "deleted" { "/dev/null" } else { &b };
        let submodule = file["isSubmodule"] == true;
        let mode = if submodule { "160000" } else { "100644" };
        let held_back = file["tooLarge"] == true || file["hunksOmitted"] == true;
        let binary = file["binary"] == true;
        let mut lines = vec![format!("diff --git {a} {b}")];
        if status == "added" {
            lines.push(format!("new file mode {mode}"));
        }
        if status == "deleted" {
            lines.push(format!("deleted file mode {mode}"));
        }
        if matches!(status, "renamed" | "copied") {
            let action = if status == "renamed" {
                "rename"
            } else {
                "copy"
            };
            let changes = items(&file["hunks"]).next().is_some()
                || file["additions"].as_u64().is_some_and(|count| count > 0)
                || file["deletions"].as_u64().is_some_and(|count| count > 0)
                || binary
                || held_back;
            // GitCafe has no similarity score; the page needs the header.
            let alike = if changes { 0 } else { 100 };
            lines.push(format!("similarity index {alike}%"));
            lines.push(format!("{action} from {}", quoted(old_path)));
            lines.push(format!("{action} to {}", quoted(path)));
        }
        if binary {
            lines.push(format!("Binary files {before} and {after} differ"));
        } else if held_back {
            omitted.push(json!({
                "path": path,
                "additions": file["additions"].as_u64().unwrap_or(0),
                "deletions": file["deletions"].as_u64().unwrap_or(0),
            }));
        } else if submodule {
            let old = file["oldOid"].as_str().filter(|_| status != "added");
            let new = file["newOid"].as_str().filter(|_| status != "deleted");
            lines.push(format!("--- {before}"));
            lines.push(format!("+++ {after}"));
            lines.push(format!(
                "@@ -{} +{} @@",
                if old.is_some() { "1" } else { "0,0" },
                if new.is_some() { "1" } else { "0,0" }
            ));
            lines.extend(old.map(|oid| format!("-Subproject commit {oid}")));
            lines.extend(new.map(|oid| format!("+Subproject commit {oid}")));
        } else if items(&file["hunks"]).next().is_some() {
            lines.push(format!("--- {before}"));
            lines.push(format!("+++ {after}"));
            for hunk in items(&file["hunks"]) {
                hunk_lines(hunk, &mut lines);
            }
        }
        chunks.push(lines.join("\n"));
    }
    let patch = match chunks.is_empty() {
        true => String::new(),
        false => format!("{}\n", chunks.join("\n")),
    };
    let mut slice = json!({
        "patch": patch,
        "truncated": !omitted.is_empty(),
        "nextCursor": next,
    });
    if !omitted.is_empty() {
        slice["omittedFileStats"] = json!(omitted);
    }
    slice
}
