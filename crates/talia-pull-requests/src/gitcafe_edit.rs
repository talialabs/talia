//! The title, the body and a comment of a `GitCafe` pull request, rewritten
//! (`GitCafePullRequestProvider.updateChangeRequest`, `updateComment`).

use serde_json::{Value, json};

use crate::act::Refused;
use crate::gitcafe::unreadable;
use crate::gitcafe_write::{Written, slug};

impl Written<'_> {
    pub(crate) async fn update(&self, input: &Value) -> Result<(), Refused> {
        if !input["maintainerCanModify"].is_null() {
            return self.refuse("This host does not support maintainer edits.");
        }
        let (title, body) = (input["title"].as_str(), input["body"].as_str());
        if title.is_none() && body.is_none() {
            return self.refuse("Nothing was changed.");
        }
        // Hosts let authors edit without saying so, so nothing is asked.
        let pull = self.pull().await?;
        let mut change = json!({ "expectedVersion": pull["version"] });
        if let Some(title) = title {
            change["title"] = json!(title);
        }
        if let Some(body) = body {
            change["description"] = json!(body);
        }
        self.write("PATCH", &self.path, &change).await.map(drop)
    }

    pub(crate) async fn edit_comment(&self, input: &Value) -> Result<(), Refused> {
        let id = input["commentId"].as_str().unwrap_or_default();
        if !slug(id) {
            return self.refuse("GitCafe comment ids are opaque slugs.");
        }
        let path = format!("{}/comments/{id}", self.path);
        let host = &self.repository.host;
        let detail = self.api.get(host, &format!("{path}/detail")).await;
        let detail = detail.map_err(|error| self.failed(&error))?;
        let Some(version) = detail["version"].as_u64() else {
            return Err(self.failed(&unreadable()));
        };
        let change = json!({ "body": input["body"], "expectedVersion": version });
        self.write("PATCH", &path, &change).await.map(drop)
    }
}
