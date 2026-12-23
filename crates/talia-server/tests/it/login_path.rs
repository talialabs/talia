//! A server started without a terminal has the login shell's `PATH`. It reads
//! its own environment from `/proc`, which macOS does not have.

#![cfg(target_os = "linux")]

use std::os::unix::fs::PermissionsExt as _;

use crate::server::{Home, Server, command, is_name};

#[tokio::test]
async fn the_server_runs_with_what_the_login_shell_adds() {
    let home = Home::new();
    let tools = home.path().join("tools");
    std::fs::create_dir(&tools).unwrap();
    // A "login shell" whose profile adds one folder, and which then runs the
    // command as a shell does, without reading anybody's profile.
    let shell = home.path().join("bash");
    let body = format!(
        "#!/bin/sh\nPATH=\"{}:$PATH\"; export PATH\nJAVA_HOME=/opt/jdk; export JAVA_HOME\nexec /bin/sh -c \"$2\"\n",
        tools.display()
    );
    std::fs::write(&shell, body).unwrap();
    std::fs::set_permissions(&shell, std::fs::Permissions::from_mode(0o755)).unwrap();

    let mut command = command(&home);
    command.env("SHELL", &shell);
    let mut server = Server::spawn(command).await;
    let environ = std::fs::read(format!("/proc/{}/environ", server.pid())).unwrap();
    let environ = String::from_utf8_lossy(&environ);
    let value = |name: &str| {
        let own = |entry: &str| Some(entry.strip_prefix(name)?.strip_prefix('=')?.to_owned());
        environ.split('\0').find_map(own).unwrap_or_default()
    };
    let path = value("PATH");
    // Ahead of it are the names a folder found later is linked at.
    let first = path.split(':').find(|folder| !is_name(folder));
    assert_eq!(first, tools.to_str(), "{path}");
    assert_eq!(value("JAVA_HOME"), "/opt/jdk");
    server.signal(rustix::process::Signal::TERM);
    assert_eq!(server.exit_code().await, Some(0));
}
