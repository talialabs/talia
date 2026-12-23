//! Who and what is put on a `GitCafe` pull request: labels, reviewers and
//! reactions, and what may be chosen (`GitCafePullRequestProvider`).

use serde_json::{Value, json};

use crate::act::Refused;
use crate::gitcafe::unreadable;
use crate::gitcafe_json as said;
use crate::gitcafe_page::unavailable;
use crate::gitcafe_write::{Written, list, slug};

const REVIEWER_REFUSAL: &str = "You need write access on this repository to ask for a review.";
const LABEL_REFUSAL: &str = "You need triage access on this repository to change its labels.";

impl Written<'_> {
    /// The pull request, where a refusal of the read is not one of what was
    /// asked for: `failed` words a 403 as a lack of the reviewer scopes.
    async fn plain_pull(&self) -> Result<Value, Refused> {
        let (host, name) = (&self.repository.host, &self.repository.name);
        let pull = self.api.pull(host, name, self.number).await;
        pull.map_err(|error| Refused(unavailable(&error, self.operation)))
    }

    /// Upstream's service looks at what this person may do before the provider
    /// is asked, for the menus too.
    async fn permitted(&self, may: &str, refusal: &str) -> Result<(), Refused> {
        let pull = self.plain_pull().await?;
        if said::viewer_permissions(&pull)[may] == true {
            return Ok(());
        }
        self.refuse(refusal)
    }

    pub(crate) async fn react(&self, input: &Value) -> Result<(), Refused> {
        let content = input["content"].as_str().unwrap_or_default();
        let Some(emoji) = said::reaction_emoji(content) else {
            return self.refuse("This host has no such reaction.");
        };
        let subject = match input["subjectId"].as_str() {
            Some(id) => json!({ "kind": "pull_request_comment", "id": id }),
            None => {
                let pull = self.pull().await?;
                json!({ "kind": "pull_request", "id": pull["id"] })
            }
        };
        let path = format!("{}/reactions/", self.path);
        let (reactions, more) = self.pages(&path).await?;
        let mine = reactions.iter().find(|item| {
            item["subject"]["kind"] == subject["kind"]
                && item["subject"]["id"] == subject["id"]
                && item["emoji"]["kind"] == "unicode"
                && item["emoji"]["value"]
                    .as_str()
                    .and_then(said::reaction_content)
                    == Some(content)
        });
        let mine = mine.and_then(|item| item["viewerReactionId"].as_str());
        let reacted = input["reacted"] == true;
        if reacted == mine.is_some() {
            // Not found among a list cut short is not the same as not there.
            if !reacted && more {
                return self.refuse("GitCafe has too many reactions here to find yours.");
            }
            return Ok(());
        }
        if reacted {
            let body = json!({
                "subject": subject,
                "emoji": { "kind": "unicode", "value": emoji },
            });
            return self.done("POST", &path, Some(&body)).await;
        }
        let Some(mine) = mine.filter(|mine| slug(mine)) else {
            return self.refuse("GitCafe returned an unreadable reaction id.");
        };
        self.done("DELETE", &format!("{path}{mine}"), None).await
    }

    /// Puts `ids` on the pull request's list of `name`, or takes them off it
    /// (`toggleListed`). The host takes the whole list, at the version read
    /// before the list, so a change made meanwhile is refused, not undone.
    async fn toggle(&self, name: &str, key: &str, ids: &[String], on: bool) -> Result<(), Refused> {
        let path = format!("{}/{name}", self.path);
        let pull = self.pull().await?;
        let (listed, more) = self.pages(&path).await?;
        // What was not read would be taken off.
        if more {
            return self.refuse(format!(
                "GitCafe lists too many {name} here to change them."
            ));
        }
        let current: Vec<&str> = listed
            .iter()
            .filter_map(|item| item["id"].as_str())
            .collect();
        if current.len() != listed.len() {
            return Err(self.failed(&unreadable()));
        }
        let mut next = current.clone();
        if on {
            for id in ids {
                if !next.contains(&id.as_str()) {
                    next.push(id);
                }
            }
        } else {
            next.retain(|current| !ids.iter().any(|id| id == current));
        }
        if next.len() == current.len() {
            return Ok(());
        }
        let mut change = json!({ "expectedVersion": pull["version"] });
        change[key] = json!(next);
        self.write("PUT", &path, &change).await.map(drop)
    }

    pub(crate) async fn label(&self, input: &Value) -> Result<(), Refused> {
        self.permitted("labels", LABEL_REFUSAL).await?;
        let (labels, _) = self.pages(&format!("{}/labels", self.base()?)).await?;
        let asked = list(&input["labels"]);
        let selected: Vec<String> = labels
            .iter()
            .filter(|label| asked.contains(&label["name"]))
            .filter_map(|label| label["id"].as_str().map(str::to_owned))
            .collect();
        if selected.len() != asked.len() {
            return self.refuse("One or more requested labels could not be found.");
        }
        let on = input["applied"] == true;
        self.toggle("labels", "labelIds", &selected, on).await
    }

    pub(crate) async fn ask_review(&self, input: &Value) -> Result<(), Refused> {
        self.permitted("requestReviewers", REVIEWER_REFUSAL).await?;
        let ids: Vec<String> = list(&input["reviewers"])
            .iter()
            .filter_map(|reviewer| reviewer["id"].as_str().map(str::to_owned))
            .collect();
        let on = input["requested"] == true;
        self.toggle("reviewers", "actorIds", &ids, on).await
    }

    pub(crate) async fn label_candidates(&self) -> Result<Value, Refused> {
        self.permitted("labels", LABEL_REFUSAL).await?;
        let labels = format!("{}/labels", self.base()?);
        let applied = format!("{}/labels", self.path);
        let (labels, applied) = futures_util::join!(self.pages(&labels), self.pages(&applied));
        let ((labels, more), (applied, _)) = (labels?, applied?);
        let candidates: Vec<Value> = labels
            .iter()
            .map(|label| {
                json!({
                    "name": label["name"],
                    "color": label["color"],
                    "description": label["description"],
                    "isApplied": applied.iter().any(|one| one["id"] == label["id"]),
                })
            })
            .collect();
        Ok(json!({ "candidates": candidates, "truncated": more }))
    }

    pub(crate) async fn reviewer_candidates(&self) -> Result<Value, Refused> {
        let candidates = format!("{}/reviewer-candidates", self.path);
        let reviewers = format!("{}/reviewers", self.path);
        self.permitted("requestReviewers", REVIEWER_REFUSAL).await?;
        let (pull, candidates, reviewers) = futures_util::join!(
            self.plain_pull(),
            self.pages(&candidates),
            self.pages(&reviewers)
        );
        let pull = pull?;
        let ((candidates, more), (reviewers, _)) = (candidates?, reviewers?);
        let author = pull["author"]["actorId"].as_str();
        let host = &self.repository.host;
        let candidates: Vec<Value> = candidates
            .iter()
            .filter(|entry| entry["id"].as_str() != author)
            .filter_map(|entry| {
                let mut candidate = said::actor(&entry["actor"], host)?;
                candidate["id"] = entry["id"].clone();
                candidate["kind"] = json!("user");
                candidate["isRequested"] =
                    json!(reviewers.iter().any(|one| one["id"] == entry["id"]));
                Some(candidate)
            })
            .collect();
        Ok(json!({ "candidates": candidates, "truncated": more }))
    }
}
