//! `pullRequests.changeBreakdown`: how many of a pull request's lines are
//! code, tests, mocks, generated files and prose, told by each file's path
//! (`changedFileKind.ts`).

use std::sync::LazyLock;

use regex::Regex;
use serde_json::{Map, Value, json};

use crate::answers::About;
use crate::detail::ref_key;
use crate::github::GitHubError;
use crate::list::{Listing, Repository};
use crate::summary::ReadFailure;

const TTL_MS: i64 = 60_000;
const MERGED_TTL_MS: i64 = 10 * 60_000;
const MAX_PAGES: usize = 5;
const QUERY: &str = include_str!("github/queries/file_stats.graphql");

/// The buckets, in the order upstream writes them.
const KINDS: [&str; 5] = ["code", "tests", "mocks", "generated", "docs"];

fn pattern(source: &str) -> Regex {
    #[allow(clippy::unwrap_used, reason = "the patterns are constants")]
    Regex::new(source).unwrap()
}

const GENERATED_FILES: &[&str] = &[
    ".terraform.lock.hcl",
    "bun.lock",
    "bun.lockb",
    "cargo.lock",
    "composer.lock",
    "deno.lock",
    "flake.lock",
    "gemfile.lock",
    "go.sum",
    "go.work.sum",
    "gradle.lockfile",
    "mix.lock",
    "module.bazel.lock",
    "npm-shrinkwrap.json",
    "package-lock.json",
    "package.resolved",
    "packages.lock.json",
    "pdm.lock",
    "pipfile.lock",
    "pixi.lock",
    "pnpm-lock.yaml",
    "podfile.lock",
    "poetry.lock",
    "pubspec.lock",
    "uv.lock",
    "yarn.lock",
];
static GENERATED_NAME: LazyLock<Regex> = LazyLock::new(|| {
    pattern(
        r"(?i)(^zz_generated\.|\.generated\.|\.gen\.|\.(g|freezed)\.dart$|\.designer\.cs$|\.g(\.i)?\.cs$|\.pb\.(gw\.)?go$|\.(pb|grpc)\.swift$|\.pb(grpc|enum|json|server)?\.dart$|_pb2(_grpc)?\.pyi?$|_pb\.(js|ts|d\.ts)$|\.pb\.(cc|h)$|\.min\.(js|css)$|\.([cm]?js|jsx|d\.[cm]?ts|css)\.map$)",
    )
});
const GENERATED_DIRS: &[&str] = &["__generated__", "_generated", "generated"];

static MOCK_NAME: LazyLock<Regex> =
    LazyLock::new(|| pattern(r"(?i)(\.snap$|\.(mocks?|fixtures?|stubs?|fakes?)\.[^.]+$)"));
/// Case matters after the prefix: `MockClock.ts` is a mock, `Mockup.ts` is not.
static MOCK_PREFIX: LazyLock<Regex> =
    LazyLock::new(|| pattern(r"^([Mm]ocks?|[Ff]ixtures?|[Ss]tubs?|[Ff]akes?)([-_.A-Z]|$)"));
const MOCK_DIRS: &[&str] = &[
    "__fixtures__",
    "__mocks__",
    "__snapshots__",
    "fakes",
    "fixture",
    "fixtures",
    "mock",
    "mocks",
    "stubs",
    "testdata",
];

static TEST_NAME: LazyLock<Regex> = LazyLock::new(|| {
    pattern(
        r"(?i)(\.(test|spec|e2e|eval|stories)\.[^.]+$|\.(test|spec)-d\.[cm]?[jt]sx?$|\.cy\.[cm]?[jt]sx?$|_(tests?|spec)\.[^.]+$|^test_.+\.py$|^tests\.py$|^conftest\.py$|^(vitest|jest)\.setup\.[^.]+$)",
    )
});
/// Case matters: `FooTest.java` is a test class, `Latest.java` is not.
static CLASS_TEST_NAME: LazyLock<Regex> =
    LazyLock::new(|| pattern(r"(Tests?|Spec)\.(java|kt|kts|scala|groovy|cs|php|swift|m)$"));
static STANDALONE_JS_TEST: LazyLock<Regex> =
    LazyLock::new(|| pattern(r"(?i)^(test|spec)\.([cm]?[jt]s|[jt]sx)$"));
const TEST_DIRS: &[&str] = &[
    "__tests__",
    "__test__",
    "cypress",
    "e2e",
    "evals",
    "spec",
    "specs",
    "test",
    "tests",
];

static DOCS_NAME: LazyLock<Regex> = LazyLock::new(|| {
    pattern(
        r"(?i)^(?:readme|changelog|contributing|authors|contributors|license|licence|copying|notice)$|\.(md|mdx|markdown|rst|adoc|txt)$",
    )
});
/// Plain text that tools read as settings or input, not prose.
static NOT_DOCS_NAME: LazyLock<Regex> = LazyLock::new(|| {
    pattern(
        r"(?i)^(requirements.*|(dev|test)-requirements|constraints.*|CMakeLists|robots|llms)\.txt$",
    )
});
static REQUIREMENTS_PATH: LazyLock<Regex> =
    LazyLock::new(|| pattern(r"(?i)(^|/)requirements/[^/]+\.txt$"));

/// `classifyChangedFile`: the bucket of a path, by the usual names.
fn kind(path: &str) -> &'static str {
    let (dirs, name) = path.rsplit_once('/').unwrap_or(("", path));
    let dirs: Vec<String> = dirs.split('/').map(str::to_lowercase).collect();
    let in_dir = |set: &[&str]| dirs.iter().any(|dir| set.contains(&dir.as_str()));
    if GENERATED_FILES.contains(&name.to_lowercase().as_str())
        || GENERATED_NAME.is_match(name)
        || in_dir(GENERATED_DIRS)
    {
        "generated"
    } else if MOCK_NAME.is_match(name) || MOCK_PREFIX.is_match(name) || in_dir(MOCK_DIRS) {
        "mocks"
    } else if TEST_NAME.is_match(name)
        || CLASS_TEST_NAME.is_match(name)
        || STANDALONE_JS_TEST.is_match(name)
        || in_dir(TEST_DIRS)
    {
        "tests"
    } else if DOCS_NAME.is_match(name)
        && !NOT_DOCS_NAME.is_match(name)
        && !REQUIREMENTS_PATH.is_match(path)
    {
        "docs"
    } else {
        "code"
    }
}

pub(crate) fn summarized(files: &[Value]) -> Value {
    let mut buckets = [[0_u64; 2]; KINDS.len()];
    for file in files {
        let kind = kind(file["path"].as_str().unwrap_or_default());
        if let Some(at) = KINDS.iter().position(|one| *one == kind) {
            buckets[at][0] += file["additions"].as_u64().unwrap_or_default();
            buckets[at][1] += file["deletions"].as_u64().unwrap_or_default();
        }
    }
    let written = KINDS
        .iter()
        .zip(buckets)
        .map(|(kind, [additions, deletions])| {
            let lines = json!({ "additions": additions, "deletions": deletions });
            ((*kind).to_owned(), lines)
        });
    Value::Object(written.collect::<Map<_, _>>())
}

impl Listing {
    /// `None` of upstream, a null, when GitHub does not list every file, and
    /// for a Bitbucket pull request, whose files upstream does not count.
    pub async fn change_breakdown(&self, input: &Value) -> Result<Value, Value> {
        if self.on_bitbucket(input).await.is_some()
            || self.on_gitcafe(input).await.is_some()
            || self.on_origin(input).await.is_some()
        {
            return Ok(Value::Null);
        }
        if let Some((api, repository)) = self.on_tanstack(input).await {
            let number = input["number"].as_u64().unwrap_or_default();
            let key = ref_key("breakdown", &repository, number);
            if let Some(held) = self.held(&key, TTL_MS, TTL_MS) {
                return Ok(held);
            }
            let about = About::of(&repository, number);
            let mark = self.mark(&about);
            let breakdown = self.tanstack_breakdown(api, &repository, number).await?;
            self.hold_read(key, about, mark, breakdown.clone());
            return Ok(breakdown);
        }
        let repository = self.addressed(input).await?;
        let number = input["number"].as_u64().unwrap_or_default();
        let merged = self
            .held(
                &ref_key("detail", &repository, number),
                MERGED_TTL_MS,
                MERGED_TTL_MS,
            )
            .is_some_and(|detail| detail["state"] == "merged");
        let ttl = if merged { MERGED_TTL_MS } else { TTL_MS };
        let key = ref_key("breakdown", &repository, number);
        if let Some(held) = self.held(&key, ttl, ttl) {
            return Ok(held);
        }
        let breakdown = self.read_breakdown(&repository, number).await;
        let breakdown = breakdown.map_err(|error| {
            let mut error = ReadFailure::from(error).wire();
            if error["_tag"] == "PullRequestOperationError" {
                error["operation"] = json!("changeBreakdown");
            }
            error
        })?;
        self.hold_about(key, About::of(&repository, number), breakdown.clone());
        Ok(breakdown)
    }

    async fn read_breakdown(
        &self,
        repository: &Repository,
        number: u64,
    ) -> Result<Value, GitHubError> {
        let (owner, name) = repository.name.split_once('/').unwrap_or_default();
        let mut files = Vec::new();
        let mut after: Option<String> = None;
        for _ in 0..MAX_PAGES {
            let mut variables = json!({ "owner": owner, "name": name, "number": number });
            if let Some(after) = &after {
                variables["after"] = json!(after);
            }
            let operation = "getPullRequestFileStats";
            let data = self
                .graphql(
                    &repository.host,
                    operation,
                    "PullRequestFileStats",
                    QUERY,
                    variables,
                )
                .await?;
            let listed = &data["repository"]["pullRequest"]["files"];
            let nodes = listed["nodes"].as_array().into_iter().flatten();
            files.extend(
                nodes
                    .filter(|file| file["path"].as_str().is_some_and(|path| !path.is_empty()))
                    .cloned(),
            );
            let info = &listed["pageInfo"];
            let next = info["endCursor"]
                .as_str()
                .filter(|cursor| info["hasNextPage"] == true && !cursor.is_empty());
            let Some(next) = next else {
                return Ok(summarized(&files));
            };
            // A cursor handed back unchanged would page forever.
            if after.as_deref() == Some(next) {
                break;
            }
            after = Some(next.to_owned());
        }
        // Part of the files would be read as all of them.
        Ok(Value::Null)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Paths and the kind upstream gives each (`record.sh breakdown`).
    const RECORDED: &str = include_str!("../tests/upstream/expected/kinds.json");

    #[test]
    fn each_path_is_of_the_kind_upstream_says() -> Result<(), serde_json::Error> {
        let recorded: Vec<(String, String)> = serde_json::from_str(RECORDED)?;
        assert!(recorded.len() > 60);
        for (path, expected) in recorded {
            assert_eq!(kind(&path), expected, "{path}");
        }
        Ok(())
    }
}
