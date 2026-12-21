//! Which paths a turn wrote itself, when HEAD moved during it.

use super::*;

impl GitDriver {
    async fn authored_lines(
        &self,
        cwd: &Path,
        command: &[&str],
        stdin: Option<&str>,
        timeout: Option<Duration>,
    ) -> Result<Vec<String>> {
        // log.showSignature prints verification text into the output.
        let mut invoke = Invoke::new(
            AUTHORED,
            cwd,
            args([&["-c", "log.showSignature=false"], command]),
        )
        .max_output(CHECKPOINT_DIFF_MAX_OUTPUT_BYTES)
        .fail_over_limit();
        invoke.stdin = stdin.map(str::as_bytes);
        if let Some(timeout) = timeout {
            invoke = invoke.timeout(timeout);
        }
        let done = self.vcs.run(invoke).await?;
        Ok(done
            .stdout
            .split('\n')
            .filter(|line| !line.is_empty())
            .map(str::to_owned)
            .collect())
    }

    async fn authored_paths(
        &self,
        cwd: &Path,
        command: &[&str],
        stdin: Option<&str>,
    ) -> Result<Vec<String>> {
        let mut invoke = Invoke::new(
            AUTHORED,
            cwd,
            args([
                &["-c", "diff.relative=false", "-c", "log.showSignature=false"],
                command,
                &["--name-only", "-z", "--no-renames", "--no-ext-diff"],
            ]),
        )
        .max_output(CHECKPOINT_DIFF_MAX_OUTPUT_BYTES)
        .fail_over_limit();
        invoke.stdin = stdin.map(str::as_bytes);
        let done = self.vcs.run(invoke).await?;
        Ok(split_nul(&done.stdout, false))
    }

    /// The paths the turn itself wrote, when HEAD moved during it. `None`
    /// rules nothing out.
    pub async fn list_authored_paths(
        &self,
        cwd: &Path,
        from_ref: &str,
        to_ref: &str,
        range: Option<&CheckpointRange>,
    ) -> Result<Option<HashSet<String>>> {
        let (turn_start, to, captured_at, start_head, end_head) = match range {
            Some(range) => (
                range.from.clone(),
                range.to.clone(),
                range.from_captured_at.clone(),
                range.start_head.clone(),
                range.end_head.clone(),
            ),
            None => {
                let turn_start = self.resolve_turn_start(cwd, from_ref, to_ref).await?;
                let from_spec = format!("{turn_start}^{{commit}}");
                let to_spec = format!("{to_ref}^{{commit}}");
                let heads = self
                    .git(
                        AUTHORED,
                        cwd,
                        args([&[
                            "log",
                            "--no-walk=unsorted",
                            "--format=%ct %P",
                            &from_spec,
                            &to_spec,
                        ]]),
                    )
                    .await?;
                let mut lines = heads.stdout.trim_end().split('\n');
                let mut from_line = lines.next().unwrap_or_default().split(' ');
                let captured_at = from_line.next().unwrap_or_default().to_owned();
                let start_head = from_line.next().unwrap_or_default().to_owned();
                let end_head = lines
                    .next()
                    .and_then(|l| l.split(' ').nth(1))
                    .unwrap_or_default()
                    .to_owned();
                (
                    turn_start,
                    to_ref.to_owned(),
                    captured_at,
                    start_head,
                    end_head,
                )
            }
        };
        if start_head.is_empty() || end_head.is_empty() || start_head == end_head {
            return Ok(None);
        }
        let remerge = self.supports_remerge_diff(cwd).await?;
        let max_age = format!("--max-age={captured_at}");
        let between = format!("{start_head}..{end_head}");
        let discarded = format!("{end_head}..{start_head}");
        let start_commit = format!("{turn_start}^{{commit}}");
        let end_commit = format!("{to}^{{commit}}");
        let recent_args = ["rev-list", &max_age, &between];
        let before_args = ["diff", &start_head, &start_commit];
        let after_args = ["diff", &end_head, &end_commit];
        let discarded_args = [discarded.as_str()];
        let (recent, mut paths, after, dropped) = tokio::try_join!(
            self.authored_lines(cwd, &recent_args, None, None),
            self.authored_paths(cwd, &before_args, None),
            self.authored_paths(cwd, &after_args, None),
            self.commit_paths(cwd, &discarded_args, None, remerge),
        )?;
        paths.extend(after);
        paths.extend(dropped);

        // Local creation evidence already overrides fetched history.
        let mut unproven: HashSet<String> = recent.iter().cloned().collect();
        if !recent.is_empty() && recent.len() <= HEAD_MOVES_SCAN_LIMIT {
            let max_count = format!("--max-count={HEAD_MOVES_SCAN_LIMIT}");
            let since = format!("--since=@{captured_at}");
            let probe = self
                .authored_lines(
                    cwd,
                    &[
                        "log",
                        "--walk-reflogs",
                        &max_count,
                        "HEAD",
                        &since,
                        "--format=%H %gD %gs",
                    ],
                    None,
                    Some(Duration::from_secs(1)),
                )
                .await;
            match probe {
                Ok(lines) => {
                    for entry in lines.iter().map(|l| ReflogEntry::parse(l)) {
                        if entry.is_local_creation() {
                            unproven.remove(&entry.commit);
                        }
                    }
                }
                Err(error) => ignore_unless_cancelled(error)?,
            }
        }
        // Without readable reflogs every recent commit stays attributed.
        let imported = if unproven.is_empty() {
            HashSet::new()
        } else {
            match self
                .imported_commits(cwd, &unproven, &max_age, &start_head)
                .await
            {
                Ok(imported) => imported,
                Err(error) if error.is_cancelled() => return Err(error),
                Err(_) => HashSet::new(),
            }
        };
        let own: Vec<&str> = recent
            .iter()
            .filter(|commit| !imported.contains(*commit))
            .map(String::as_str)
            .collect();
        if !own.is_empty() {
            let input = own.join("\n") + "\n";
            paths.extend(
                self.commit_paths(
                    cwd,
                    &["--no-walk=unsorted", "--stdin"],
                    Some(&input),
                    remerge,
                )
                .await?,
            );
        }
        Ok(Some(paths.into_iter().filter(|p| !p.is_empty()).collect()))
    }

    /// `--diff-merges=remerge` needs git 2.36.
    async fn supports_remerge_diff(&self, cwd: &Path) -> Result<bool> {
        if let Some(&known) = self.remerge.get() {
            return Ok(known);
        }
        let done = match self
            .git("GitVcsDriver.version", cwd, args([&["version"]]))
            .await
        {
            Ok(done) => done,
            Err(error) if error.is_cancelled() => return Err(error),
            Err(_) => return Ok(false),
        };
        let mut numbers = done
            .stdout
            .strip_prefix("git version ")
            .unwrap_or_default()
            .split('.')
            .map(|part| part.parse::<u32>().ok());
        let supported = match (numbers.next().flatten(), numbers.next().flatten()) {
            (Some(major), Some(minor)) => major > 2 || (major == 2 && minor >= 36),
            _ => false,
        };
        Ok(*self.remerge.get_or_init(async || supported).await)
    }

    /// Paths the listed commits wrote: conflict fixes, not clean merges.
    async fn commit_paths(
        &self,
        cwd: &Path,
        revisions: &[&str],
        stdin: Option<&str>,
        remerge: bool,
    ) -> Result<Vec<String>> {
        let merges = if remerge {
            "--diff-merges=remerge"
        } else {
            "--cc"
        };
        let mut command = vec!["log"];
        command.extend(revisions);
        command.extend(["--format=", merges]);
        let mut paths = self.authored_paths(cwd, &command, stdin).await?;
        if remerge {
            return Ok(paths);
        }
        // Dense combined diffs miss a conflict resolved to one side, so also
        // keep what more than one parent changed since the merge base.
        let mut command = vec!["rev-list", "--merges", "--parents"];
        command.extend(revisions);
        for merge in self.authored_lines(cwd, &command, stdin, None).await? {
            let parents: Vec<&str> = merge.split(' ').skip(1).collect();
            let mut base_command = vec!["merge-base", "--octopus"];
            base_command.extend(&parents);
            let base = match self.authored_lines(cwd, &base_command, None, None).await {
                Ok(lines) => lines.into_iter().next(),
                Err(error) if error.is_cancelled() => return Err(error),
                // Unrelated histories have no merge base.
                Err(_) => None,
            };
            let Some(base) = base else { continue };
            let mut counts: HashMap<String, usize> = HashMap::new();
            for parent in parents {
                let changed: HashSet<String> = self
                    .authored_paths(cwd, &["diff", &base, parent], None)
                    .await?
                    .into_iter()
                    .collect();
                for path in changed {
                    *counts.entry(path).or_default() += 1;
                }
            }
            paths.extend(
                counts
                    .into_iter()
                    .filter(|(_, count)| *count > 1)
                    .map(|(path, _)| path),
            );
        }
        Ok(paths)
    }

    /// The refs under `namespace` containing any of `commits`, as arguments to
    /// a reflog walk: revision options and ref names.
    async fn refs_containing(
        &self,
        cwd: &Path,
        commits: &HashSet<String>,
        namespace: &str,
    ) -> Result<(Option<&'static str>, Vec<String>)> {
        let input = commits.iter().map(|c| format!("{c}\n")).collect::<String>();
        // Only the oldest commits: a ref holding a descendant holds them too.
        let roots: Vec<String> = self
            .authored_lines(
                cwd,
                &["rev-list", "--no-walk=unsorted", "--parents", "--stdin"],
                Some(&input),
                None,
            )
            .await?
            .into_iter()
            .filter_map(|line| {
                let mut fields = line.split(' ');
                let commit = fields.next()?;
                (!fields.any(|parent| commits.contains(parent))).then(|| commit.to_owned())
            })
            .collect();
        let mut refs = Vec::new();
        let mut seen = HashSet::new();
        for chunk in roots.chunks(256) {
            let mut command = args([&["for-each-ref", "--format=%(refname)"]]);
            for commit in chunk {
                command.extend(["--contains".into(), commit.into()]);
            }
            command.push(namespace.into());
            let done = self
                .vcs
                .run(
                    Invoke::new(AUTHORED, cwd, command)
                        .max_output(CHECKPOINT_DIFF_MAX_OUTPUT_BYTES)
                        .fail_over_limit(),
                )
                .await?;
            // A name that is not UTF-8 would not survive the round trip.
            if done.stdout_invalid_utf8 {
                let option = if namespace == "refs/heads" {
                    "--branches"
                } else {
                    "--remotes"
                };
                return Ok((Some(option), Vec::new()));
            }
            for name in done.stdout.split('\n').filter(|n| !n.is_empty()) {
                if seen.insert(name.to_owned()) {
                    refs.push(name.to_owned());
                }
            }
        }
        Ok((None, refs))
    }

    async fn walk_reflogs(
        &self,
        cwd: &Path,
        revisions: &[&str],
        refs: &[String],
        max_age: &str,
    ) -> Result<Vec<ReflogEntry>> {
        // With --walk-reflogs, --max-age compares each entry's own time.
        let mut command = vec!["log", "--walk-reflogs"];
        command.extend(revisions);
        command.extend([
            max_age,
            "--format=%H %gD %gs",
            "--ignore-missing",
            "--stdin",
        ]);
        let input = refs.join("\n") + "\n";
        let lines = self
            .authored_lines(cwd, &command, Some(&input), None)
            .await?;
        Ok(lines.iter().map(|line| ReflogEntry::parse(line)).collect())
    }

    /// Commits a fetch delivered since the previous checkpoint that no reflog
    /// shows this repository creating.
    async fn imported_commits(
        &self,
        cwd: &Path,
        candidates: &HashSet<String>,
        max_age: &str,
        start_head: &str,
    ) -> Result<HashSet<String>> {
        let (option, refs) = self
            .refs_containing(cwd, candidates, "refs/remotes")
            .await?;
        if option.is_none() && refs.is_empty() {
            return Ok(HashSet::new());
        }
        // A push records commits this repository already had.
        let tips: HashSet<String> = self
            .walk_reflogs(cwd, option.as_slice(), &refs, max_age)
            .await?
            .into_iter()
            .filter(|entry| entry.fetched && entry.subject != "update by push")
            .map(|entry| entry.commit)
            .collect();
        if tips.is_empty() {
            return Ok(tips);
        }
        let mut input: String = tips.iter().map(|tip| format!("{tip}\n")).collect();
        input.push_str(&format!("^{start_head}\n"));
        let fetched: HashSet<String> = self
            .authored_lines(cwd, &["rev-list", max_age, "--stdin"], Some(&input), None)
            .await?
            .into_iter()
            .filter(|commit| candidates.contains(commit))
            .collect();
        if fetched.is_empty() {
            return Ok(fetched);
        }
        // A fetch can bring back a commit made here and pushed. --all with
        // refs/* excluded yields every worktree's HEAD.
        let (option, refs) = self.refs_containing(cwd, &fetched, "refs/heads").await?;
        let mut revisions = vec!["--exclude=refs/*", "--all"];
        revisions.extend(option);
        let created: HashSet<String> = self
            .walk_reflogs(cwd, &revisions, &refs, max_age)
            .await?
            .into_iter()
            .filter(ReflogEntry::is_local_creation)
            .map(|entry| entry.commit)
            .collect();
        Ok(fetched
            .into_iter()
            .filter(|commit| !created.contains(commit))
            .collect())
    }
}

/// Reflog subjects that only point a ref at an existing commit. Anything else
/// counts as creating one.
fn is_ref_move(subject: &str) -> bool {
    let lower = subject.to_ascii_lowercase();
    if lower.is_empty() {
        return true;
    }
    let word = |name: &str| {
        lower
            .strip_prefix(name)
            .is_some_and(|rest| !rest.starts_with(|c: char| c.is_ascii_alphanumeric() || c == '_'))
    };
    if ["checkout", "reset", "branch", "clone", "fetch"]
        .iter()
        .any(|name| word(name))
    {
        return true;
    }
    // `^[^:]*\((start|finish|abort|reset)\): `
    if let Some((head, rest)) = lower.split_once(':')
        && rest.starts_with(' ')
        && ["(start)", "(finish)", "(abort)", "(reset)"]
            .iter()
            .any(|suffix| head.ends_with(suffix))
    {
        return true;
    }
    // `^(merge|pull|rebase|cherry-pick)\b[^()]*: fast-forward$`
    ["merge", "pull", "rebase", "cherry-pick"]
        .iter()
        .any(|name| word(name))
        && lower
            .strip_suffix(": fast-forward")
            .is_some_and(|head| !head.contains(['(', ')']))
}

struct ReflogEntry {
    commit: String,
    fetched: bool,
    subject: String,
}

impl ReflogEntry {
    fn parse(line: &str) -> Self {
        let mut fields = line.splitn(3, ' ');
        let commit = fields.next().unwrap_or_default().to_owned();
        let selector = fields.next().unwrap_or_default();
        Self {
            commit,
            fetched: selector.starts_with("refs/remotes/"),
            subject: fields.next().unwrap_or_default().to_owned(),
        }
    }

    fn is_local_creation(&self) -> bool {
        !self.fetched && !is_ref_move(&self.subject)
    }
}
