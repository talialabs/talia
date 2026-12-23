//! Upstream's bytes: what `tests/upstream/checkout_cache.mjs` recorded of its
//! index rewriting and fingerprint, and the cases of `gitIndexStat.test.ts`
//! that are about the rewriting.

use std::fs;
use std::path::Path;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use serde_json::Value;

use super::super::index_stat::{EntryStat, Kind, parse_index, restat_index};
use super::Fixture;

fn recorded() -> Value {
    let text = include_str!("../../../tests/upstream/expected/checkout_cache.json");
    serde_json::from_str(text).unwrap()
}

fn decoded(value: &Value) -> Option<Vec<u8>> {
    value.as_str().map(|text| STANDARD.decode(text).unwrap())
}

fn stat(value: &Value) -> Option<EntryStat> {
    let number = |name: &str| u32::try_from(value[name].as_u64().unwrap()).unwrap();
    value.is_object().then(|| EntryStat {
        ctime_seconds: number("ctimeSeconds"),
        ctime_nanoseconds: number("ctimeNanoseconds"),
        mtime_seconds: number("mtimeSeconds"),
        mtime_nanoseconds: number("mtimeNanoseconds"),
        dev: number("dev"),
        ino: number("ino"),
        uid: number("uid"),
        gid: number("gid"),
        size: number("size"),
        kind: match value["kind"].as_str().unwrap() {
            "file" => Kind::File,
            "executable" => Kind::Executable,
            "symlink" => Kind::Symlink,
            "directory" => Kind::Directory,
            _ => Kind::Other,
        },
    })
}

#[test]
fn reads_and_rewrites_every_index_as_upstream_does() {
    let recorded = recorded();
    let cases = recorded["indexes"].as_array().unwrap();
    assert!(cases.len() >= 13);
    for case in cases {
        let name = &case["name"];
        let parsed = parse_index(decoded(&case["index"]).unwrap());
        let paths = parsed.as_ref().map(|parsed| {
            let paths = parsed.entries.iter().map(|entry| entry.path.clone());
            Value::from(paths.collect::<Vec<_>>())
        });
        assert_eq!(paths.unwrap_or(Value::Null), case["paths"], "{name}");
        let Some(parsed) = parsed else { continue };
        for restated in case["restated"].as_array().unwrap() {
            let stats: Vec<_> = restated["stats"]
                .as_array()
                .unwrap()
                .iter()
                .map(stat)
                .collect();
            let verify = restated["verify"].as_bool().unwrap();
            assert_eq!(
                restat_index(&parsed, &stats, verify),
                decoded(&restated["bytes"]),
                "{name}: {} verify={verify}",
                restated["variant"]
            );
        }
    }
}

#[tokio::test]
async fn fingerprints_checkout_settings_as_upstream_does() {
    for case in recorded()["fingerprints"].as_array().unwrap() {
        let fixture = Fixture::new();
        let home = fixture.root.join("home");
        fs::write(
            fixture.repo.join(".git/config"),
            case["config"].as_str().unwrap(),
        )
        .unwrap();
        let write = |path: &Path, name: &str| {
            if let Some(contents) = decoded(&case[name]) {
                fs::create_dir_all(path.parent().unwrap()).unwrap();
                fs::write(path, contents).unwrap();
            }
        };
        write(&fixture.repo.join(".git/info/attributes"), "info");
        write(&home.join(".config/git/attributes"), "xdg");
        write(&home.join("mine"), "mine");
        let mut env = fixture.env.clone();
        env.insert("GIT_ATTR_NOSYSTEM".into(), "1".into());
        let driver = crate::GitDriver::new(
            crate::GitSettings::new(env),
            std::sync::Arc::new(super::Ids::default()),
        );
        let found = fixture
            .cache
            .fingerprint(&driver, &fixture.repo, &fixture.repo.join(".git"))
            .await
            .unwrap();
        assert_eq!(
            found.as_deref(),
            case["fingerprint"].as_str(),
            "{}",
            case["name"]
        );
    }
}

/// `makes Git trust copied files without reading them` and `rejects a copy
/// whose file no longer matches what Git recorded`.
#[tokio::test]
async fn makes_git_trust_copied_files_without_reading_them() {
    let fixture = Fixture::new();
    let runs = fixture.root.join("clean-runs");
    fixture.git(&[
        "config",
        "filter.probe.clean",
        &format!("echo read >> {}; cat", runs.display()),
    ]);
    fixture.write(".gitattributes", "*.txt filter=probe\n");
    fixture.write("a.txt", "alpha\n");
    fixture.write("\u{FEFF}notes.txt", "notes\n");
    fixture.commit("probe");
    let source = fixture.root.join("source");
    let source_index = fixture.root.join("source.index");
    fs::create_dir(&source).unwrap();
    let with_index = |index: &Path, work_tree: &Path, args: &[&str]| {
        let work_tree = format!("--work-tree={}", work_tree.display());
        let mut all = vec!["-c", "index.version=2", work_tree.as_str()];
        all.extend_from_slice(args);
        let output = std::process::Command::new("git")
            .args(all)
            .current_dir(&fixture.repo)
            .env_clear()
            .envs(&fixture.env)
            .env("GIT_INDEX_FILE", index)
            .output()
            .unwrap();
        assert!(output.status.success(), "{output:?}");
        String::from_utf8(output.stdout).unwrap()
    };
    with_index(
        &source_index,
        &source,
        &["read-tree", "--reset", "-u", "HEAD"],
    );
    // Old times keep every entry clear of git's racy-clean re-read.
    for name in [
        "a.txt",
        "\u{FEFF}notes.txt",
        "README.md",
        "run.bat",
        "src/tool.sh",
        ".gitattributes",
    ] {
        let file = fs::File::options()
            .write(true)
            .open(source.join(name))
            .unwrap();
        let old = std::time::UNIX_EPOCH + std::time::Duration::from_secs(1_000_000);
        file.set_times(fs::FileTimes::new().set_modified(old))
            .unwrap();
    }
    with_index(&source_index, &source, &["update-index", "-q", "--refresh"]);
    let copy = fixture.root.join("copy");
    super::cloner().clone_path(&source, &copy).unwrap();
    // Setup ran the filter itself; only reads after this count.
    let _ = fs::remove_file(&runs);

    let parsed = parse_index(fs::read(&source_index).unwrap()).unwrap();
    let stats = || {
        let stat = |path: &str| {
            let metadata = fs::symlink_metadata(copy.join(path)).ok()?;
            Some(EntryStat::of(&metadata))
        };
        parsed
            .entries
            .iter()
            .map(|e| stat(&e.path))
            .collect::<Vec<_>>()
    };
    let restated = restat_index(&parsed, &stats(), true).unwrap();
    let copy_index = fixture.root.join("copy.index");
    fs::write(&copy_index, restated).unwrap();
    let status = with_index(
        &copy_index,
        &copy,
        &["status", "--porcelain", "--untracked-files=no"],
    );
    assert_eq!(status, "");
    assert!(!runs.exists());

    fs::write(copy.join("a.txt"), "ALPHA\n").unwrap();
    assert_eq!(restat_index(&parsed, &stats(), true), None);
    assert!(restat_index(&parsed, &stats(), false).is_some());
}
