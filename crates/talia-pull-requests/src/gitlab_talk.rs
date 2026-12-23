//! A merge request's conversation: its notes, the threads on its lines, the
//! reactions and its commits (`getChangeRequestActivity`).

use std::collections::{HashMap, HashSet};

use futures_util::future::join5;
use serde_json::{Map, Value, json};

use crate::act::Refused;
use crate::gitlab::{Glab, GlabError};
use crate::gitlab_act::{AWARDS, Call, failed};
use crate::gitlab_page::{actor, trimmed};
use crate::list::{Listing, Repository};

const PAGE: usize = 100;
/// How many pages of a conversation are read.
const PAGES: usize = 10;

const AWARDS_QUERY: &str = "query($fullPath: ID!, $iid: String!, $cursor: String) {
  currentUser { username }
  project(fullPath: $fullPath) {
    mergeRequest(iid: $iid) {
      awardEmoji { nodes { name user { username } } }
      notes(first: 100, after: $cursor) {
        pageInfo { hasNextPage endCursor }
        nodes { id author { username bot } lastEditedAt lastEditedBy { username } resolved awardEmoji { nodes { name user { username } } } }
      }
    }
  }
}";

/// What `glab` printed of a list, or that it could not be read.
async fn list(call: &Call<'_>, path: &str) -> Result<Vec<Value>, Refused> {
    match call.get(path).await? {
        Value::Array(listed) => Ok(listed),
        _ => Err(failed(GlabError::Unreadable, call.operation)),
    }
}

/// Every page of a list, and whether it was longer than is read.
async fn pages(call: &Call<'_>, rest: &str) -> Result<(Vec<Value>, bool), Refused> {
    let mut found = Vec::new();
    for page in 1..=PAGES {
        let path = call.one(&format!("/{rest}").replace("{page}", &page.to_string()));
        let listed = list(call, &path).await?;
        let full = listed.len() >= PAGE;
        found.extend(listed);
        if !full {
            return Ok((found, false));
        }
    }
    Ok((found, true))
}

/// The reactions of a list of awards, grouped as they came.
fn reactions(awards: &Value, viewer: Option<&str>) -> Vec<Value> {
    let viewer = viewer.map(str::to_lowercase);
    let mut groups: Vec<(&str, usize, Vec<&str>, bool)> = Vec::new();
    for award in awards["nodes"].as_array().into_iter().flatten() {
        let name = trimmed(&award["name"]).map(str::to_lowercase);
        let content = AWARDS
            .iter()
            .find(|(_, gitlab)| name.as_deref() == Some(*gitlab));
        let (Some((content, _)), Some(user)) = (content, trimmed(&award["user"]["username"]))
        else {
            continue;
        };
        let at = match groups.iter().position(|group| group.0 == *content) {
            Some(at) => at,
            None => {
                groups.push((content, 0, Vec::new(), false));
                groups.len() - 1
            }
        };
        let group = &mut groups[at];
        group.1 += 1;
        if viewer.as_deref() == Some(user.to_lowercase().as_str()) {
            group.3 = true;
        } else {
            group.2.push(user);
        }
    }
    groups
        .into_iter()
        .map(|(content, count, actors, mine)| {
            json!({
                "content": content,
                "count": count,
                "actors": actors,
                "viewerHasReacted": mine,
            })
        })
        .collect()
}

/// What only GraphQL says of the notes.
#[derive(Default)]
struct Awards {
    reactions: Vec<Value>,
    by_note: HashMap<String, Vec<Value>>,
    edited: HashMap<String, String>,
    bots: HashSet<String>,
}

async fn awards(call: &Call<'_>) -> Result<Awards, Refused> {
    let mut read = Awards::default();
    let mut cursor: Option<String> = None;
    for page in 1..=PAGES {
        let variables = json!({
            "fullPath": call.repository.name,
            "iid": call.number.to_string(),
            "cursor": cursor,
        });
        let answer = call.graphql(AWARDS_QUERY, variables).await?;
        let data = &answer["data"];
        if !data.is_object() {
            return Err(failed(GlabError::Unreadable, call.operation));
        }
        let viewer = trimmed(&data["currentUser"]["username"]);
        let merge_request = &data["project"]["mergeRequest"];
        if page == 1 {
            read.reactions = reactions(&merge_request["awardEmoji"], viewer);
        }
        let notes = &merge_request["notes"];
        for note in notes["nodes"].as_array().into_iter().flatten() {
            if let Some(author) = trimmed(&note["author"]["username"])
                && note["author"]["bot"] == true
            {
                read.bots.insert(author.to_lowercase());
            }
            let id = trimmed(&note["id"]).and_then(|gid| gid.rsplit('/').next());
            let Some(id) = id.filter(|id| !id.is_empty() && id.bytes().all(|b| b.is_ascii_digit()))
            else {
                continue;
            };
            let on_note = reactions(&note["awardEmoji"], viewer);
            if !on_note.is_empty() {
                read.by_note.insert(id.to_owned(), on_note);
            }
            // Resolving a thread moves `lastEditedAt` on its notes; only
            // `lastEditedBy` marks a change of the text.
            if let Some(at) = trimmed(&note["lastEditedAt"])
                && trimmed(&note["lastEditedBy"]["username"]).is_some()
                && note["resolved"] != true
            {
                read.edited.insert(id.to_owned(), at.to_owned());
            }
        }
        let info = &notes["pageInfo"];
        cursor = trimmed(&info["endCursor"])
            .filter(|_| info["hasNextPage"] == true)
            .map(str::to_owned);
        if cursor.is_none() {
            break;
        }
    }
    Ok(read)
}

/// The commits, oldest first; GitLab names the newest first.
fn commits(listed: &[Value]) -> Vec<Value> {
    listed
        .iter()
        .rev()
        .filter_map(|commit| {
            let date =
                trimmed(&commit["committed_date"]).or_else(|| trimmed(&commit["created_at"]))?;
            let name = trimmed(&commit["author_name"]);
            let login = name.or_else(|| trimmed(&commit["author_email"]));
            let authors = login.map_or_else(Vec::new, |login| {
                vec![json!({ "login": login, "name": name, "avatarUrl": null })]
            });
            let mut said = Map::new();
            said.insert("oid".to_owned(), json!(trimmed(&commit["id"])?));
            let headline = commit["title"].as_str().unwrap_or_default();
            said.insert("messageHeadline".to_owned(), json!(headline));
            said.insert("committedDate".to_owned(), json!(date));
            if commit["stats"].is_object() {
                for key in ["additions", "deletions"] {
                    let count = commit["stats"][key].as_u64().unwrap_or(0);
                    said.insert(key.to_owned(), json!(count));
                }
            }
            said.insert("authors".to_owned(), json!(authors));
            Some(Value::Object(said))
        })
        .collect()
}

/// A discussion on a line, or one started on the overview.
struct Thread {
    fields: Map<String, Value>,
    comments: Vec<Value>,
    /// The diff GitLab last moved it onto.
    refs: Option<[String; 3]>,
}

fn refs_of(value: &Value) -> Option<[String; 3]> {
    let sha = |name: &str| {
        value[name]
            .as_str()
            .filter(|sha| !sha.is_empty())
            .map(str::to_owned)
    };
    Some([sha("base_sha")?, sha("start_sha")?, sha("head_sha")?])
}

/// The threads, and the first notes of the unresolved ones on the merge request
/// itself (`decodeDiscussionsJson`).
fn threads(discussions: &[Value]) -> (Vec<Thread>, HashSet<String>) {
    let mut found = Vec::new();
    let mut findings = HashSet::new();
    for discussion in discussions {
        let Some(id) = discussion["id"].as_str() else {
            continue;
        };
        let notes: Vec<&Value> = discussion["notes"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|note| note["system"] != true && note["id"].is_u64())
            .collect();
        let Some(root) = notes.first() else {
            continue;
        };
        let position = &root["position"];
        let resolved = root["resolved"] == true;
        let (path, line, side) = if position.is_null() {
            // Resolvable, unlike a single comment.
            if root["resolvable"] != true {
                continue;
            }
            if !resolved {
                findings.insert(root["id"].to_string());
            }
            (None, None, "right")
        } else {
            let text = |name: &str| position[name].as_str().filter(|text| !text.is_empty());
            let (path, line, side) = match position["position_type"].as_str() {
                Some("text") => {
                    if position["new_line"].is_null() {
                        (text("old_path"), position["old_line"].as_u64(), "left")
                    } else {
                        (text("new_path"), position["new_line"].as_u64(), "right")
                    }
                }
                Some("file" | "image") => {
                    (text("new_path").or_else(|| text("old_path")), None, "right")
                }
                _ => continue,
            };
            if path.is_none() {
                continue;
            }
            (path, line.filter(|line| *line > 0), side)
        };
        let comments = notes
            .iter()
            .map(|note| {
                json!({
                    "id": note["id"].to_string(),
                    "author": actor(&note["author"]),
                    "body": note["body"].as_str().unwrap_or_default(),
                    "createdAt": note["created_at"],
                })
            })
            .collect();
        let mut fields = Map::new();
        fields.insert("id".to_owned(), json!(id));
        fields.insert("path".to_owned(), json!(path));
        fields.insert("line".to_owned(), json!(line));
        fields.insert("side".to_owned(), json!(side));
        fields.insert("isResolved".to_owned(), json!(resolved));
        fields.insert("isOutdated".to_owned(), json!(false));
        found.push(Thread {
            fields,
            comments,
            refs: path.and_then(|_| refs_of(position)),
        });
    }
    (found, findings)
}

/// An error that leaves a part out, not one that says `glab` cannot be used.
fn part<T>(read: Result<T, Refused>) -> Result<Option<T>, Refused> {
    match read {
        Ok(read) => Ok(Some(read)),
        Err(refused) if refused.0["_tag"] == "PullRequestUnavailableError" => Err(refused),
        Err(_) => Ok(None),
    }
}

impl Listing {
    /// `pullRequests.activity` of a merge request.
    pub(crate) async fn gitlab_activity(
        &self,
        glab: &Glab,
        repository: &Repository,
        input: &Value,
    ) -> Result<Value, Value> {
        let call = Call {
            glab,
            repository,
            number: input["number"].as_u64().unwrap_or_default(),
            operation: "getChangeRequestActivity",
        };
        said(&call).await.map_err(|mut refused| {
            if refused.0["operation"].is_string() {
                refused.0["operation"] = json!("activity");
            }
            refused.0
        })
    }
}

async fn said(call: &Call<'_>) -> Result<Value, Refused> {
    let commits_path = call.one(&format!("/commits?per_page={PAGE}&with_stats=true"));
    let notes_path = format!("notes?per_page={PAGE}&page={{page}}&order_by=created_at&sort=asc");
    let discussions_path = format!("discussions?per_page={PAGE}&page={{page}}");
    let (notes, listed, discussions, awarded, raw) = join5(
        pages(call, &notes_path),
        list(call, &commits_path),
        pages(call, &discussions_path),
        awards(call),
        call.raw(),
    )
    .await;
    let (notes, notes_cut) = part(notes)?.unwrap_or_else(|| (Vec::new(), true));
    let listed = part(listed)?.unwrap_or_default();
    let (discussions, threads_cut) = part(discussions)?.unwrap_or_else(|| (Vec::new(), true));
    let awarded = part(awarded)?.unwrap_or_default();
    let raw = part(raw)?;

    let web = raw.as_ref().and_then(|raw| trimmed(&raw["web_url"]));
    let current = raw.as_ref().and_then(|raw| refs_of(&raw["diff_refs"]));
    let (threads, findings) = threads(&discussions);
    let detailed = |comment: &mut Value| {
        let id = comment["id"].as_str().unwrap_or_default().to_owned();
        if let Some(at) = awarded.edited.get(&id) {
            comment["editedAt"] = json!(at);
        }
        let login = comment["author"]["login"].as_str();
        if login.is_some_and(|login| awarded.bots.contains(&login.to_lowercase())) {
            comment["author"]["isBot"] = json!(true);
        }
        comment["url"] = json!(web.map(|web| format!("{web}#note_{id}")));
        comment["reactions"] = json!(awarded.by_note.get(&id).map_or(&[][..], Vec::as_slice));
    };
    let comments: Vec<Value> = notes
        .iter()
        .filter(|note| note["system"] != true)
        .filter_map(|note| {
            let id = note["id"].as_u64()?.to_string();
            let body = note["body"].as_str()?;
            if talia_prims::js::trim(body).is_empty() {
                return None;
            }
            let line = trimmed(&note["type"]) == Some("DiffNote");
            let place = &note["position"];
            let path = |name: &str| place[name].as_str().filter(|path| !path.is_empty());
            let kind = if line || findings.contains(&id) {
                "review-comment"
            } else {
                "issue-comment"
            };
            let mut comment = json!({
                "id": id,
                "kind": kind,
                "author": actor(&note["author"]),
                "body": body,
                "createdAt": note["created_at"],
                "url": null,
                "path": path("new_path").or_else(|| path("old_path")),
                "reviewState": null,
            });
            detailed(&mut comment);
            Some(comment)
        })
        .collect();
    let mut on_lines = Vec::new();
    let mut overview = Vec::new();
    for mut thread in threads {
        for comment in &mut thread.comments {
            comment["url"] = Value::Null;
            detailed(comment);
        }
        // GitLab keeps a thread on the latest diff while its line survives,
        // so older bases mean the code moved.
        if let (Some(at), Some(current)) = (&thread.refs, &current) {
            thread
                .fields
                .insert("isOutdated".to_owned(), json!(at != current));
        }
        let on_line = thread.fields["path"].is_string();
        thread
            .fields
            .insert("comments".to_owned(), Value::Array(thread.comments));
        let thread = Value::Object(thread.fields);
        if on_line {
            on_lines.push(thread);
        } else {
            overview.push(thread);
        }
    }
    Ok(json!({
        "reactions": awarded.reactions,
        "commentCount": comments.len(),
        "comments": comments,
        "commentsTruncated": notes_cut || threads_cut,
        "reviewThreads": on_lines,
        "overviewThreads": overview,
        "commits": commits(&listed),
    }))
}
