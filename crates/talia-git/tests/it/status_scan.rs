//! The config and the git-lfs storage a status scan runs under, as a clean
//! filter of the repository sees them.

use talia_git::LocalStatusOptions;

use crate::support::{driver, env};

#[tokio::test]
async fn a_scan_has_its_own_lfs_storage_and_the_caches_the_repository_asks_for() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().canonicalize().unwrap();
    let repository = root.join("repo");
    let seen = root.join("seen");
    std::fs::create_dir_all(root.join("home")).unwrap();
    std::fs::create_dir_all(&repository).unwrap();
    let env = env(&root.join("home"));
    let shell = |script: &str| {
        let status = std::process::Command::new("sh")
            .args(["-c", &format!("set -e\n{script}")])
            .current_dir(&repository)
            .env_clear()
            .envs(&env)
            .status()
            .unwrap();
        assert!(status.success(), "{script}");
    };
    let probe = format!(
        "#!/bin/sh\n\
         echo \"$(git config core.untrackedCache) $(git config lfs.storage)\" >> {}\n\
         exec cat\n",
        seen.display()
    );
    std::fs::write(root.join("probe"), probe).unwrap();
    shell(&format!(
        "git -c init.defaultBranch=main init -q
         git config user.name Test && git config user.email test@example.com
         git config core.untrackedCache true
         git config filter.probe.clean 'sh {}'
         echo '*.dat filter=probe' > .gitattributes
         echo one > a.dat && git add -A && git commit -qm base",
        root.join("probe").display()
    ));
    let git = driver(env.clone());
    // What a status of each kind runs the filter with, on a file it must hash.
    let scan = async |include_divergence: bool, text: &str| {
        std::fs::write(repository.join("a.dat"), text).unwrap();
        let _ = std::fs::remove_file(&seen);
        let options = LocalStatusOptions {
            include_divergence,
            include_numstat: true,
            include_branch_changes: false,
        };
        git.status_details_local(&repository, options)
            .await
            .unwrap();
        std::fs::read_to_string(&seen).unwrap()
    };

    let own = scan(false, "two two\n").await;
    for line in own.lines() {
        assert!(line.starts_with("true "), "{own}");
        assert!(
            line.contains("/.git/objects/tmp_objdir-talia-status-"),
            "{own}"
        );
    }
    let whole = scan(true, "three three three\n").await;
    assert!(
        whole.lines().all(|line| line.starts_with("false ")),
        "{whole}"
    );

    let left: Vec<_> = std::fs::read_dir(repository.join(".git/objects"))
        .unwrap()
        .map(|entry| entry.unwrap().file_name())
        .filter(|name| name.to_string_lossy().starts_with("tmp_objdir"))
        .collect();
    assert!(left.is_empty(), "{left:?}");

    // With a submodule in the index, the caches stay off.
    shell("git update-index --add --cacheinfo 160000,$(git rev-parse HEAD),sub");
    let linked = scan(false, "four four four four\n").await;
    assert!(
        linked.lines().all(|line| line.starts_with("false ")),
        "{linked}"
    );
}
