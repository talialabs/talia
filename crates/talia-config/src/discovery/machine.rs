//! What discovery asks the computer. Tests give a made-up one.

use std::net::{IpAddr, SocketAddr};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;

use async_trait::async_trait;

use super::interfaces::{self, Interface};

/// Long enough for `tailscale status` on a busy machine.
const TAILSCALE_TIMEOUT: Duration = Duration::from_millis(3_500);
const SSH_TIMEOUT: Duration = Duration::from_millis(250);
const METADATA_TIMEOUT: Duration = Duration::from_millis(300);
/// The instance metadata of the big cloud providers.
const METADATA: ([u8; 4], u16) = ([169, 254, 169, 254], 80);

#[async_trait]
pub trait Machine: Send + Sync {
    fn interfaces(&self) -> Vec<Interface>;
    /// `/sys/class/net`, asked which bridges lead nowhere.
    fn sysfs_net(&self) -> &Path;
    /// What the machine's own name resolves to, which holds addresses no
    /// interface lists (Debian's `127.0.1.1`).
    async fn resolved_addresses(&self) -> Vec<IpAddr>;
    /// Whether something answers at `address`.
    async fn listens(&self, address: &str, port: u16) -> bool;
    /// What `tailscale` prints; `None` when there is none or it fails.
    async fn tailscale(&self, args: &[&str]) -> Option<String>;
    /// macOS's Bonjour name.
    async fn local_host_name(&self) -> Option<String>;
    /// Whether this is a machine of a cloud provider.
    async fn in_a_cloud(&self) -> bool;
    fn hostname(&self) -> String;
    fn username(&self) -> Option<String>;
    fn linux(&self) -> bool {
        cfg!(target_os = "linux")
    }
}

/// The computer the server runs on.
pub struct ThisMachine {
    tailscale: PathBuf,
}

impl Default for ThisMachine {
    fn default() -> Self {
        Self::with_tailscale(PathBuf::from("tailscale"))
    }
}

impl ThisMachine {
    /// Another program in place of `tailscale`.
    #[must_use]
    pub fn with_tailscale(tailscale: PathBuf) -> Self {
        Self { tailscale }
    }
}

/// A program's output when it ends well in time; it is killed when it does not.
async fn output_of(program: &Path, args: &[&str], limit: Duration) -> Option<String> {
    let run = tokio::process::Command::new(program)
        .args(args)
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .kill_on_drop(true)
        .output();
    let output = tokio::time::timeout(limit, run).await.ok()?.ok()?;
    output
        .status
        .success()
        .then(|| String::from_utf8_lossy(&output.stdout).into_owned())
}

#[async_trait]
impl Machine for ThisMachine {
    fn interfaces(&self) -> Vec<Interface> {
        interfaces::of_this_machine()
    }

    fn sysfs_net(&self) -> &Path {
        Path::new("/sys/class/net")
    }

    async fn resolved_addresses(&self) -> Vec<IpAddr> {
        let name = self.hostname();
        tokio::net::lookup_host((name.as_str(), 0))
            .await
            .map(|found| found.map(|address| address.ip()).collect())
            .unwrap_or_default()
    }

    async fn listens(&self, address: &str, port: u16) -> bool {
        let Ok(ip) = address.parse::<IpAddr>() else {
            return false;
        };
        let connect = tokio::net::TcpStream::connect(SocketAddr::new(ip, port));
        matches!(tokio::time::timeout(SSH_TIMEOUT, connect).await, Ok(Ok(_)))
    }

    async fn tailscale(&self, args: &[&str]) -> Option<String> {
        output_of(&self.tailscale, args, TAILSCALE_TIMEOUT).await
    }

    async fn local_host_name(&self) -> Option<String> {
        if !cfg!(target_os = "macos") {
            return None;
        }
        let name = output_of(
            Path::new("scutil"),
            &["--get", "LocalHostName"],
            Duration::from_secs(5),
        )
        .await?;
        Some(name.trim().to_owned())
    }

    async fn in_a_cloud(&self) -> bool {
        // A plain connect skips HTTP proxies, which would answer for a machine
        // in no cloud.
        let connect = tokio::net::TcpStream::connect(SocketAddr::from(METADATA));
        matches!(
            tokio::time::timeout(METADATA_TIMEOUT, connect).await,
            Ok(Ok(_))
        )
    }

    fn hostname(&self) -> String {
        let name = std::fs::read_to_string("/proc/sys/kernel/hostname")
            .or_else(|_| std::fs::read_to_string("/etc/hostname"));
        #[cfg(target_os = "macos")]
        let name = name.or_else(|_| talia_mac::host_name());
        name.map(|name| name.trim().to_owned())
            .unwrap_or_default()
    }

    fn username(&self) -> Option<String> {
        let user = nix::unistd::User::from_uid(nix::unistd::getuid()).ok()??;
        let name = talia_prims::js::trim(&user.name).to_owned();
        (!name.is_empty()).then_some(name)
    }
}

/// A computer with no network: tests that are about something else.
pub(crate) struct NoMachine;

#[async_trait]
impl Machine for NoMachine {
    fn interfaces(&self) -> Vec<Interface> {
        Vec::new()
    }
    fn sysfs_net(&self) -> &Path {
        Path::new("/nonexistent")
    }
    async fn resolved_addresses(&self) -> Vec<IpAddr> {
        Vec::new()
    }
    async fn listens(&self, _: &str, _: u16) -> bool {
        false
    }
    async fn tailscale(&self, _: &[&str]) -> Option<String> {
        None
    }
    async fn local_host_name(&self) -> Option<String> {
        None
    }
    async fn in_a_cloud(&self) -> bool {
        false
    }
    fn hostname(&self) -> String {
        String::new()
    }
    fn username(&self) -> Option<String> {
        None
    }
}
