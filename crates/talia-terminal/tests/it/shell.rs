use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use talia_terminal::shell::{
    Environment, EnvironmentInput, candidates, environment, find, normalize_command,
};

fn labels(configured: Option<&str>, own: Option<&str>) -> Vec<String> {
    candidates(configured, own)
        .iter()
        .map(talia_terminal::shell::Shell::label)
        .collect()
}

#[test]
fn a_shell_value_loses_its_flags_and_quotes() {
    let cases = [
        ("bash", Some("bash")),
        ("  /bin/sh -l  ", Some("/bin/sh")),
        ("'/opt/my shell/bin' -l", Some("/opt/my shell/bin")),
        ("\"fish\"", Some("fish")),
        ("zsh --login -i", Some("zsh")),
        ("/no/such dir/sh", Some("/no/such dir/sh")),
        ("   ", None),
        ("''", None),
    ];
    for (value, expected) in cases {
        assert_eq!(normalize_command(value).as_deref(), expected, "{value:?}");
    }
}

#[test]
fn a_path_with_spaces_is_taken_whole_when_it_is_a_file() -> anyhow::Result<()> {
    let folder = tempfile::tempdir()?;
    let program = folder.path().join("my -shell");
    std::fs::write(&program, "")?;
    let value = format!("{} -l", program.display());
    assert_eq!(
        normalize_command(&value),
        program.to_str().map(str::to_owned)
    );
    Ok(())
}

#[test]
fn the_configured_shell_comes_first_and_none_is_tried_twice() {
    let zsh = if cfg!(target_os = "macos") {
        " -l -o nopromptsp"
    } else {
        " -o nopromptsp"
    };
    let bash = if cfg!(target_os = "macos") { " -l" } else { "" };
    assert_eq!(
        labels(Some(" /opt/a b/fish "), Some("/bin/bash --norc")),
        [
            "/opt/a b/fish".to_owned(),
            format!("/bin/bash{bash}"),
            format!("/bin/zsh{zsh}"),
            "/bin/sh".to_owned(),
            format!("zsh{zsh}"),
            format!("bash{bash}"),
            "sh".to_owned(),
        ]
    );
    assert_eq!(labels(Some("  "), None)[0], format!("bash{bash}"));
}

#[test]
fn a_command_is_looked_up_from_the_working_folder() -> anyhow::Result<()> {
    use std::os::unix::fs::PermissionsExt;

    let folder = tempfile::tempdir()?;
    let tools = folder.path().join("tools");
    std::fs::create_dir(&tools)?;
    let program = tools.join("mysh");
    std::fs::write(&program, "#!/bin/sh\n")?;
    let env = |path: &str| -> Environment { [("PATH".into(), path.into())].into_iter().collect() };
    assert_eq!(find("mysh", folder.path(), &env("tools")), None);
    std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755))?;
    assert_eq!(
        find("mysh", folder.path(), &env("\"tools\":/bin")),
        Some(program.clone())
    );
    assert_eq!(find("tools/mysh", folder.path(), &env("")), Some(program));
    assert!(find("mysh", &tools, &env("")).is_some());
    assert!(find("sh", folder.path(), &Environment::new()).is_some());
    assert_eq!(find("/no/such/sh", folder.path(), &env("/bin")), None);
    Ok(())
}

#[test]
fn a_shell_gets_the_servers_environment_without_what_is_the_servers_alone() {
    let base: Environment = [
        ("PATH", "/bin"),
        ("PORT", "3773"),
        ("t3code_home", "/x"),
        ("VITE_DEV", "1"),
        ("TALIA_AGENT_SCOPES", "1"),
        ("TMUX", "1"),
        ("TERM_PROGRAM", "Apple_Terminal"),
        ("SECRET", "s"),
        ("COLORTERM", ""),
        ("fish_features", "qmark-noglob"),
    ]
    .into_iter()
    .map(|(name, value)| (name.into(), value.into()))
    .collect();
    let runtime = BTreeMap::from([
        ("CODEX_HOME".to_owned(), "~/codex".to_owned()),
        ("OTHER".to_owned(), "~/kept".to_owned()),
        ("T3CODE_MODE".to_owned(), "x".to_owned()),
    ]);
    let env = environment(EnvironmentInput {
        base: &base,
        runtime: &runtime,
        unset: &BTreeSet::from(["SECRET".to_owned()]),
        home: Path::new("/home/someone"),
        thread_id: "thread-1",
        server_version: "1.2.3",
        browser: None,
    });
    let got: Vec<(&str, &str)> = env
        .iter()
        .filter_map(|(name, value)| Some((name.to_str()?, value.to_str()?)))
        .filter(|(name, _)| *name != "LC_CTYPE")
        .collect();
    assert_eq!(
        got,
        [
            ("CODEX_HOME", "/home/someone/codex"),
            ("COLORTERM", "truecolor"),
            ("OTHER", "~/kept"),
            ("PATH", "/bin"),
            ("T3CODE_MODE", "x"),
            ("T3CODE_THREAD_ID", "thread-1"),
            ("TERM_PROGRAM", "t3code"),
            ("TERM_PROGRAM_VERSION", "1.2.3"),
            ("fish_features", "qmark-noglob,no-query-term"),
        ]
    );
}

#[test]
fn a_client_that_sets_no_colors_gets_none() {
    let runtime = BTreeMap::from([("COLORTERM".to_owned(), String::new())]);
    let env = environment(EnvironmentInput {
        base: &Environment::new(),
        runtime: &runtime,
        unset: &BTreeSet::new(),
        home: Path::new("/"),
        thread_id: "t",
        server_version: "0",
        browser: None,
    });
    assert_eq!(env.get(std::ffi::OsStr::new("COLORTERM")), Some(&"".into()));
}

#[test]
fn terminals_open_links_in_the_app_unless_someone_chose_a_browser() {
    let browser = Path::new("/data/userdata/bin/talia-browser");
    let none = BTreeSet::new();
    let removed = BTreeSet::from(["BROWSER".to_owned()]);
    let chosen = BTreeMap::from([("BROWSER".to_owned(), String::new())]);
    let mine = Environment::from([("BROWSER".into(), "firefox".into())]);
    let cases = [
        (
            &Environment::new(),
            &BTreeMap::new(),
            &none,
            Some(browser.as_os_str()),
        ),
        (&mine, &BTreeMap::new(), &none, Some("firefox".as_ref())),
        (&Environment::new(), &chosen, &none, Some("".as_ref())),
        (&mine, &BTreeMap::new(), &removed, None),
    ];
    for (base, runtime, unset, expected) in cases {
        let env = environment(EnvironmentInput {
            base,
            runtime,
            unset,
            home: Path::new("/"),
            thread_id: "t",
            server_version: "0",
            browser: Some(browser),
        });
        let got = env.get(std::ffi::OsStr::new("BROWSER"));
        assert_eq!(got.map(std::ffi::OsString::as_os_str), expected);
    }
}

#[test]
fn a_shell_gets_the_switch_of_the_scopes_only_where_it_turns_them_off() {
    for (switch, seen) in [("1", None), ("0", Some("0")), ("", Some(""))] {
        let base: Environment = [("TALIA_AGENT_SCOPES".into(), switch.into())].into();
        let env = environment(EnvironmentInput {
            base: &base,
            runtime: &BTreeMap::new(),
            unset: &BTreeSet::new(),
            home: Path::new("/"),
            thread_id: "thread-1",
            server_version: "1.2.3",
            browser: None,
        });
        let got = env.get(std::ffi::OsStr::new("TALIA_AGENT_SCOPES"));
        assert_eq!(got.and_then(|it| it.to_str()), seen, "{switch:?}");
    }
}
