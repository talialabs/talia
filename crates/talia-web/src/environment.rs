//! `ExecutionEnvironmentDescriptor`: who this server is
//! (`environment/ServerEnvironment.ts`, `ServerEnvironmentLabel.ts`,
//! `ServerEnvironmentMachine.ts`). The `environmentName` setting renames the
//! server; upstream's variables `T3CODE_ENVIRONMENT_LABEL` and
//! `T3CODE_ENVIRONMENT_MACHINE_KIND` say what it is where none does.

use std::io;
use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use serde_json::{Map, Value, json};
use talia_app::{
    AlwaysOn, Environment, EnvironmentCapabilities, HookError, Need, ServerOptions, ServerUpdates,
    Want,
};
use talia_contracts::{EnvironmentMachineKind, ExecutionEnvironmentDescriptor};
use talia_kernel::{Env, SettingsReader};
use tokio::sync::OnceCell;

use crate::signer::read_or_create;

/// The version upstream's web app is built from, which it compares against.
pub const SERVER_VERSION: &str = "0.1.17";
const ORCHESTRATION_PROTOCOL_VERSION: u32 = 2;
const PROBE_TIMEOUT: Duration = Duration::from_secs(5);

/// What the machine says about itself, as read. Tests fill it in by hand.
#[derive(Clone, Debug, Default)]
pub struct HostFacts {
    /// `std::env::consts::OS`.
    pub os: String,
    /// `std::env::consts::ARCH`.
    pub arch: String,
    pub hostname: String,
    /// `/proc/sys/kernel/osrelease`.
    pub kernel_release: String,
    pub wsl_distro: Option<String>,
    /// `T3CODE_ENVIRONMENT_LABEL`, instead of the machine's name.
    pub label_override: Option<String>,
    /// `T3CODE_ENVIRONMENT_MACHINE_KIND`, instead of what was detected.
    pub machine_override: Option<String>,
    /// `/etc/machine-info`.
    pub machine_info: String,
    /// `hostnamectl --pretty`, or `scutil --get ComputerName` on macOS.
    pub pretty_hostname: String,
    /// The DMI fields under `/sys/class/dmi/id`.
    pub chassis_type: String,
    pub sys_vendor: String,
    pub product_name: String,
    /// macOS: IOKit's product name, or else `hw.model`.
    pub mac_model: Vec<String>,
}

async fn text_of(path: &str) -> String {
    tokio::fs::read_to_string(path)
        .await
        .map(|text| text.trim().to_owned())
        .unwrap_or_default()
}

/// A command's output, empty when it fails or hangs (`hostnamectl` can block on
/// D-Bus).
async fn output_of(command: &str, args: &[&str]) -> String {
    let run = tokio::process::Command::new(command)
        .args(args)
        .stdin(std::process::Stdio::null())
        .kill_on_drop(true)
        .output();
    match tokio::time::timeout(PROBE_TIMEOUT, run).await {
        Ok(Ok(out)) if out.status.success() => {
            String::from_utf8_lossy(&out.stdout).trim().to_owned()
        }
        _ => String::new(),
    }
}

impl HostFacts {
    pub async fn probe() -> Self {
        let mut facts = Self {
            os: std::env::consts::OS.to_owned(),
            arch: std::env::consts::ARCH.to_owned(),
            label_override: std::env::var("T3CODE_ENVIRONMENT_LABEL").ok(),
            machine_override: std::env::var("T3CODE_ENVIRONMENT_MACHINE_KIND").ok(),
            ..Self::default()
        };
        match facts.os.as_str() {
            "linux" => {
                facts.hostname = text_of("/proc/sys/kernel/hostname").await;
                facts.kernel_release = text_of("/proc/sys/kernel/osrelease").await;
                facts.wsl_distro = std::env::var("WSL_DISTRO_NAME").ok();
                facts.machine_info = text_of("/etc/machine-info").await;
                facts.chassis_type = text_of("/sys/class/dmi/id/chassis_type").await;
                facts.sys_vendor = text_of("/sys/class/dmi/id/sys_vendor").await;
                facts.product_name = text_of("/sys/class/dmi/id/product_name").await;
                if pretty_from_machine_info(&facts.machine_info).is_none() {
                    facts.pretty_hostname = output_of("hostnamectl", &["--pretty"]).await;
                }
            }
            "macos" => {
                facts.hostname = output_of("hostname", &[]).await;
                facts.pretty_hostname = output_of("scutil", &["--get", "ComputerName"]).await;
                let ioreg = output_of("ioreg", &["-rd1", "-n", "product"]).await;
                if let Some(name) = ioreg
                    .split_once("\"product-name\"")
                    .and_then(|(_, rest)| rest.split_once("<\""))
                    .and_then(|(_, rest)| rest.split_once('"'))
                {
                    facts.mac_model.push(name.0.to_owned());
                }
                facts
                    .mac_model
                    .push(output_of("sysctl", &["-n", "hw.model"]).await);
            }
            _ => {}
        }
        facts
    }

    fn wsl(&self) -> bool {
        self.os == "linux" && self.kernel_release.to_lowercase().contains("microsoft")
    }

    /// The label when no setting names the server.
    #[must_use]
    pub fn label(&self, cwd_base_name: &str) -> String {
        if let Some(label) = self.label_override.as_deref().and_then(present) {
            return label;
        }
        let friendly = match self.os.as_str() {
            "linux" => pretty_from_machine_info(&self.machine_info)
                .or_else(|| present(&self.pretty_hostname)),
            "macos" => present(&self.pretty_hostname),
            _ => None,
        };
        if let Some(label) = friendly {
            return label;
        }
        if let Some(hostname) = present(&self.hostname) {
            // WSL takes the Windows hostname, so it is told apart.
            if self.wsl() {
                return match self.wsl_distro.as_deref().and_then(present) {
                    Some(distro) => format!("{hostname} WSL ({distro})"),
                    None => format!("{hostname} WSL"),
                };
            }
            return hostname;
        }
        present(cwd_base_name).unwrap_or_else(|| "T3 environment".to_owned())
    }

    /// The kind of machine, which clients draw an icon for.
    #[must_use]
    pub fn machine(&self) -> Option<&'static str> {
        // One upstream does not know is as if there were none.
        let named = self.machine_override.as_deref();
        if let Some(kind) = named.and_then(|kind| {
            serde_json::from_value::<EnvironmentMachineKind>(Value::from(kind)).ok()
        }) {
            return Some(kind.as_str());
        }
        match self.os.as_str() {
            "macos" => self.mac_model.iter().find_map(|name| apple_kind(name)),
            // WSL 2 looks like a virtual machine in DMI.
            "linux" if self.wsl() => Some("linux"),
            "linux" => self.dmi_kind(),
            _ => None,
        }
    }

    fn dmi_kind(&self) -> Option<&'static str> {
        const VIRTUAL: [&str; 18] = [
            "qemu",
            "kvm",
            "bochs",
            "vmware",
            "virtualbox",
            "innotek",
            "xen",
            "parallels",
            "amazon ec2",
            "google compute engine",
            "digitalocean",
            "hetzner",
            "linode",
            "vultr",
            "scaleway",
            "openstack",
            "cloud",
            "virtual machine",
        ];
        let made_by = format!("{} {}", self.sys_vendor, self.product_name).to_lowercase();
        if VIRTUAL.iter().any(|marker| made_by.contains(marker)) {
            return Some("cloud");
        }
        apple_kind(&self.product_name).or(match self.chassis_type.as_str() {
            "3" | "4" | "5" | "6" | "7" | "13" | "15" | "16" | "35" => Some("desktop"),
            "8" | "9" | "10" | "14" | "31" | "32" => Some("laptop"),
            "17" | "18" | "19" | "20" | "21" | "22" | "23" | "24" | "28" => Some("server"),
            _ => None,
        })
    }
}

fn apple_kind(name: &str) -> Option<&'static str> {
    let name: String = name.to_lowercase().split_whitespace().collect();
    [
        ("macmini", "mac-mini"),
        ("macstudio", "mac-studio"),
        ("macbook", "laptop"),
        ("imac", "desktop"),
        ("macpro", "desktop"),
    ]
    .into_iter()
    .find_map(|(prefix, kind)| name.starts_with(prefix).then_some(kind))
}

fn present(text: &str) -> Option<String> {
    let text = talia_prims::js::trim(text);
    (!text.is_empty()).then(|| text.to_owned())
}

/// `PRETTY_HOSTNAME`, quoted as systemd writes it.
fn pretty_from_machine_info(info: &str) -> Option<String> {
    let value = info
        .lines()
        .find_map(|line| line.trim().strip_prefix("PRETTY_HOSTNAME="))?
        .trim();
    let quoted = |quote| {
        value
            .strip_prefix(quote)
            .and_then(|rest| rest.strip_suffix(quote))
    };
    if let Some(inner) = quoted('"') {
        let mut out = String::new();
        let mut chars = inner.chars().peekable();
        while let Some(c) = chars.next() {
            if c == '\\' && chars.peek().is_some_and(|next| "\"\\`$".contains(*next)) {
                out.extend(chars.next());
            } else {
                out.push(c);
            }
        }
        return present(&out);
    }
    present(quoted('\'').unwrap_or(value))
}

struct Fixed {
    environment_id: String,
    label: String,
    platform: Value,
}

pub(crate) struct Descriptor {
    pub options: Need<ServerOptions>,
    pub env: Need<Env>,
    pub settings: Want<dyn SettingsReader>,
    pub capabilities: Need<EnvironmentCapabilities>,
    pub updates: Want<dyn ServerUpdates>,
    pub always_on: Want<dyn AlwaysOn>,
    /// `None` reads the real machine.
    pub host: Option<HostFacts>,
    fixed: OnceCell<Fixed>,
}

impl Descriptor {
    pub(crate) fn new(
        options: Need<ServerOptions>,
        env: Need<Env>,
        settings: Want<dyn SettingsReader>,
        capabilities: Need<EnvironmentCapabilities>,
        updates: Want<dyn ServerUpdates>,
        always_on: Want<dyn AlwaysOn>,
        host: Option<HostFacts>,
    ) -> Arc<Self> {
        Arc::new(Self {
            options,
            env,
            settings,
            capabilities,
            updates,
            always_on,
            host,
            fixed: OnceCell::new(),
        })
    }

    /// The id kept in the state folder, made on the first start.
    async fn environment_id(&self) -> io::Result<String> {
        let state = &self.options.get().state_dir;
        let path = state.join("environment-id");
        let read = |bytes: Vec<u8>| String::from_utf8_lossy(&bytes).trim().to_owned();
        let fresh = format!("{}\n", self.env.get().uuids.v4()).into_bytes();
        let id = read(read_or_create(&path, fresh.clone(), false).await?);
        if !id.is_empty() {
            return Ok(id);
        }
        // An empty file: one recovery file decides the winner.
        let recovery = state.join("environment-id.recovery");
        let winner = read_or_create(&recovery, fresh, false).await?;
        let temporary = state.join(format!(".environment-id-{}", std::process::id()));
        tokio::fs::write(&temporary, &winner).await?;
        tokio::fs::rename(&temporary, &path).await?;
        Ok(read(winner))
    }

    async fn fixed(&self) -> io::Result<&Fixed> {
        self.fixed
            .get_or_try_init(|| async {
                let facts = match &self.host {
                    Some(facts) => facts.clone(),
                    None => HostFacts::probe().await,
                };
                let cwd = &self.options.get().cwd;
                let base = cwd
                    .file_name()
                    .map(|name| name.to_string_lossy().into_owned())
                    .unwrap_or_default();
                let os = match facts.os.as_str() {
                    "macos" => "darwin",
                    "linux" => "linux",
                    "windows" => "windows",
                    _ => "unknown",
                };
                let arch = match facts.arch.as_str() {
                    "aarch64" => "arm64",
                    "x86_64" => "x64",
                    _ => "other",
                };
                let mut platform = json!({ "os": os, "arch": arch });
                if let Some(machine) = facts.machine() {
                    platform["machine"] = json!(machine);
                }
                Ok(Fixed {
                    environment_id: self.environment_id().await?,
                    label: facts.label(&base),
                    platform,
                })
            })
            .await
    }

    pub(crate) async fn prepare(&self) -> io::Result<()> {
        self.fixed().await.map(|_| ())
    }

    pub(crate) async fn read(&self) -> Result<ExecutionEnvironmentDescriptor, HookError> {
        let fixed = self.fixed().await?;
        let named = self
            .settings
            .get()
            .and_then(|settings| present(&settings.current().environment_name));
        let mut capabilities = Map::new();
        capabilities.insert("repositoryIdentity".to_owned(), Value::Bool(true));
        capabilities.extend(self.capabilities.get().0.clone());
        // Upstream's web app offers an update when the version is not its own
        // and is no older or newer one either. So while a newer talia waits, this
        // says that instead (`crates/talia-service/tests/upstream/offer.mjs` has
        // what every reader makes of it).
        let offer = self.updates.get().and_then(|updates| updates.offer());
        let version = match offer {
            Some(offer) => {
                capabilities.extend(offer.capabilities);
                offer.server_version
            }
            None => SERVER_VERSION.to_owned(),
        };
        let mut descriptor = json!({
            "environmentId": fixed.environment_id,
            "label": named.unwrap_or_else(|| fixed.label.clone()),
            "platform": fixed.platform,
            "serverVersion": version,
            "orchestrationProtocolVersion": ORCHESTRATION_PROTOCOL_VERSION,
            // Upstream's `databaseMigrationHead`: this build's newest
            // migration, or a later one in the database, which the store
            // refuses to open.
            "databaseMigration": talia_store::HEAD,
            "capabilities": capabilities,
        });
        if let Some(always_on) = self.always_on.get().and_then(|it| it.always_on()) {
            descriptor["alwaysOn"] = Value::Bool(always_on);
        }
        // Through the contract's type: it checks the values and fixes the order.
        Ok(serde_json::from_value(descriptor)?)
    }

    /// The descriptor as this server tells it: with talia's own capabilities, and
    /// how it was installed, a kind of talia's own. The contract's type knows upstream's kinds only and
    /// reads any other as absent, as upstream's web app does, so it is added
    /// after. talia's own apps read it and offer no `npx t3@…` as its update;
    /// they compare its release with their own, too.
    pub(crate) async fn told(&self) -> Result<Value, HookError> {
        let mut told = serde_json::to_value(self.read().await?)?;
        let mut installation = Map::from_iter([("kind".to_owned(), json!("talia"))]);
        if let Some(updates) = self.updates.get() {
            installation.extend(updates.installation());
        }
        told["capabilities"]["serverInstallation"] = Value::Object(installation);
        let announced = &self.capabilities.get().0;
        for name in talia_contracts::ADDED_CAPABILITIES {
            if let Some(value) = announced.get(*name) {
                told["capabilities"][name] = value.clone();
            }
        }
        Ok(told)
    }
}

/// A descriptor that does not change, for [`environment_beside`].
struct Told(Value);

#[async_trait]
impl Environment for Told {
    async fn descriptor(&self) -> Result<Value, HookError> {
        Ok(self.0.clone())
    }
}

/// This environment, for a program of its user that is not its server (`talia
/// environment link` signs in elsewhere under its name). The id is the data's,
/// made now if it has none; `name` is the one its settings give it.
pub async fn environment_beside(
    options: ServerOptions,
    env: Env,
    name: Option<String>,
) -> Result<Arc<dyn Environment>, HookError> {
    let descriptor = Descriptor::new(
        Need::ready(Arc::new(options)),
        Need::ready(Arc::new(env)),
        Want::absent(),
        Need::ready(Arc::new(EnvironmentCapabilities::default())),
        Want::absent(),
        Want::absent(),
        None,
    );
    let mut read = descriptor.read().await?;
    if let Some(name) = name.as_deref().and_then(present) {
        read.label = name.try_into()?;
    }
    Ok(Arc::new(Told(serde_json::to_value(read)?)))
}

#[async_trait]
impl Environment for Descriptor {
    async fn descriptor(&self) -> Result<Value, HookError> {
        self.told().await
    }
}
