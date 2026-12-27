//! Several issues of one repository in one request, which upstream has for GitLab alone: there each
//! linked issue on GitHub is read whole. What is asked of each is what a listing asks, so that the
//! same issue reads the same in both.

use std::fmt::Write as _;

use serde_json::{Map, Value, json};
use talia_pull_requests::github::{Context, GitHubError, GraphQlAnswer, GraphQlRequest};

use super::replies::Found;
use super::{
    GitHubIssues, LAST_NUMBER, Repository, asks_statuses, failure, not_found, read, repository,
    shape, statuses_refused,
};
use crate::tracker::{Scope, TrackerError};

const ROW: &str = "number title url state stateReason createdAt updatedAt closedAt \
    author{__typename login avatarUrl...on User{name}}\
    assignees(first:20){nodes{login name avatarUrl}}labels(first:20){nodes{name color}}\
    comments{totalCount}";
const STATUS: &str = "status{id name category{key state stateReason}}";

/// Each issue has a name of its own in the answer: `i` and its place among `numbers`.
fn query(numbers: &[i64], statuses: bool) -> String {
    let mut query = "query IssueSummaries($owner:String!$name:String!".to_owned();
    for at in 0..numbers.len() {
        let _ = write!(query, "$n{at}:Int!");
    }
    query.push_str("){rateLimit{cost} repository(owner:$owner name:$name){");
    for at in 0..numbers.len() {
        let _ = write!(query, "i{at}:issue(number:$n{at}){{...Summary}}");
    }
    let status = if statuses { STATUS } else { "" };
    let _ = write!(query, "}}}}fragment Summary on Issue{{{ROW} {status}}}");
    query
}

/// The answer without the issues that are not there, which GitHub names as errors.
fn found(answer: GraphQlAnswer) -> Result<Value, GitHubError> {
    let missing = answer.problems.iter().all(|problem| {
        let path = problem.path.as_deref().unwrap_or_default();
        problem.kind.as_deref() == Some("NOT_FOUND")
            && matches!(path, [repository, _] if repository == "repository")
    });
    if missing {
        return Ok(answer.data);
    }
    answer.strict()
}

impl GitHubIssues {
    async fn ask_for(
        &self,
        context: &Context<'_>,
        numbers: &[i64],
        variables: &Value,
        statuses: bool,
    ) -> Result<Value, GitHubError> {
        let request = GraphQlRequest {
            query: query(numbers, statuses),
            operation_name: "IssueSummaries".to_owned(),
            variables: variables.clone(),
            max_bytes: None,
            timeout: None,
        };
        found(self.client.github().graphql(context, request).await?)
    }

    /// An issue that is not there is not in the answer.
    pub(super) async fn read_summaries(
        &self,
        at: Scope<'_>,
        keys: &[&str],
    ) -> Result<Vec<Map<String, Value>>, TrackerError> {
        let Repository { owner, name } = repository(at.scope)?;
        let mut numbers: Vec<i64> = Vec::new();
        for key in keys {
            let number = key.parse::<i64>().ok();
            let number = number.filter(|n| (1..=LAST_NUMBER).contains(n) && n.to_string() == *key);
            numbers.extend(number.filter(|number| !numbers.contains(number)));
        }
        if numbers.is_empty() {
            return Ok(Vec::new());
        }
        let mut variables = json!({ "owner": owner, "name": name });
        for (at, number) in numbers.iter().enumerate() {
            variables[format!("n{at}")] = json!(number);
        }
        let context = Context::new(at.host, "getIssueSummaries");
        let statuses = asks_statuses(at.host);
        let mut answered = self.ask_for(&context, &numbers, &variables, statuses).await;
        if statuses && answered.as_ref().is_err_and(statuses_refused) {
            answered = self.ask_for(&context, &numbers, &variables, false).await;
        }
        let mut data = answered.map_err(failure)?;
        let Value::Object(mut issues) = data["repository"].take() else {
            return Err(not_found());
        };
        let mut items = Vec::new();
        for (at, number) in numbers.iter().enumerate() {
            // `None` stands where nothing was found.
            let issue = issues.remove(&format!("i{at}")).unwrap_or_default();
            let issue: Option<Found> = read(issue, context.operation)?;
            // One that was moved to another repository has another number there.
            let (issue, key) = (issue.map(shape::found), number.to_string());
            items.extend(issue.filter(|issue| issue["key"].as_str() == Some(key.as_str())));
        }
        Ok(items)
    }
}
