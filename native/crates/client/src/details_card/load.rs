//! CPU, memory and disk of the server's machine (`server.getHostResources`), and what the card
//! makes of them (`hostStorage.ts`, `formatBytes.ts`).

use serde::Deserialize;

/// Asked while the card shows the machine's load, and again every [`EVERY_MS`].
pub const RESOURCES: &str = "server.getHostResources";
pub const EVERY_MS: i64 = 15_000;

#[derive(Clone, Debug, Default, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", default)]
pub struct Resources {
    pub cpu_utilization: Option<f64>,
    pub cpu_count: u64,
    pub available_memory_bytes: u64,
    pub total_memory_bytes: u64,
    pub disk_free_bytes: Option<u64>,
    pub disk_total_bytes: Option<u64>,
    pub disks: Vec<Disk>,
}

#[derive(Clone, Debug, Default, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", default)]
pub struct Disk {
    pub mount: String,
    pub label: Option<String>,
    pub free_bytes: u64,
    pub total_bytes: u64,
    /// The server keeps its data or worktrees on this volume.
    pub is_t3_storage: bool,
    pub is_wsl_drive: bool,
}

/// Whether work on the machine stalls, as the server tells it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Level {
    #[default]
    None,
    Elevated,
    Severe,
}

/// A word of a later server reads as `none`: it must not take the other levels with it.
impl<'de> Deserialize<'de> for Level {
    fn deserialize<D: serde::Deserializer<'de>>(from: D) -> Result<Self, D::Error> {
        Ok(match String::deserialize(from)?.as_str() {
            "elevated" => Self::Elevated,
            "severe" => Self::Severe,
            _ => Self::None,
        })
    }
}

#[derive(Clone, Debug, Default, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", default)]
pub struct Pressure {
    pub memory: Level,
    pub cpu: Level,
    pub io: Level,
    pub disk: Level,
    /// Free bytes on the fullest volume the server writes to.
    pub disk_free_bytes: Option<u64>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Usage {
    pub free: u64,
    pub used: u64,
    pub total: u64,
    pub percent: u64,
}

impl Usage {
    fn of(free: u64, total: u64) -> Self {
        let free = free.min(total);
        let used = total - free;
        Self {
            free,
            used,
            total,
            percent: share(used, total),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Mounted {
    pub name: String,
    pub mount: String,
    pub usage: Usage,
    pub server: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Storage {
    /// The volume of the server's data, else the disks together.
    pub primary: Usage,
    /// `primary` is the server's volume, and not made of the disks.
    pub of_server: bool,
    pub disks: Vec<Mounted>,
    /// All of them together; none where a Windows drive may hold the others (WSL).
    pub combined: Option<Usage>,
}

/// `percentOf`: a fraction as a whole percent, held within 0 and 100.
#[must_use]
pub fn percent(fraction: f64) -> u64 {
    // The value is within 0..=100.
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    let whole = (fraction.clamp(0.0, 1.0) * 100.0).round() as u64;
    whole
}

/// [`percent`] of a part of a whole; 0 of nothing.
#[must_use]
pub fn share(part: u64, whole: u64) -> u64 {
    if whole == 0 {
        0
    } else {
        #[allow(clippy::cast_precision_loss)]
        percent(part as f64 / whole as f64)
    }
}

fn disk_name(disk: &Disk) -> String {
    let mut letters = disk.mount.chars();
    let drive = match (
        letters.next(),
        letters.next(),
        letters.next(),
        letters.next(),
    ) {
        (Some(letter), Some(':'), None | Some('\\'), None) if letter.is_ascii_alphabetic() => {
            Some(format!("{}:", letter.to_ascii_uppercase()))
        }
        _ => None,
    };
    match (drive, disk.label.as_deref()) {
        (Some(drive), Some(label)) if !label.is_empty() => format!("{label} ({drive})"),
        (Some(drive), _) => drive,
        (None, label) => label.unwrap_or(&disk.mount).to_owned(),
    }
}

/// `summarizeHostStorage`.
#[must_use]
pub fn storage(of: &Resources) -> Option<Storage> {
    let disks: Vec<Mounted> = { of.disks.iter() }
        .filter(|disk| disk.total_bytes > 0)
        .map(|disk| Mounted {
            name: disk_name(disk),
            mount: disk.mount.clone(),
            usage: Usage::of(disk.free_bytes, disk.total_bytes),
            server: disk.is_t3_storage,
        })
        .collect();
    let wsl = { of.disks.iter() }
        .filter(|disk| disk.total_bytes > 0 && disk.is_wsl_drive)
        .count();
    let total = disks.iter().map(|disk| disk.usage.total).sum::<u64>();
    let free = disks.iter().map(|disk| disk.usage.free).sum::<u64>();
    let mixed = wsl > 0 && wsl < disks.len();
    let combined = (!mixed).then(|| Usage::of(free, total));
    if let (Some(free), Some(total)) = (of.disk_free_bytes, of.disk_total_bytes)
        && total > 0
    {
        return Some(Storage {
            primary: Usage::of(free, total),
            of_server: true,
            disks,
            combined,
        });
    }
    if total == 0 {
        return None;
    }
    Some(Storage {
        primary: combined.or_else(|| disks.first().map(|disk| disk.usage))?,
        of_server: false,
        disks,
        combined,
    })
}

/// `Number(value.toFixed(digits))`: a tie goes up, where `{:.*}` would send it to the even side.
/// A size over a power of 1024 times a power of ten is exact, so a tie is seen as one.
fn rounded(value: f64, digits: i32) -> f64 {
    let by = 10f64.powi(digits);
    (value * by).round() / by
}

/// Three digits of it: two decimals under 10, one under 100, none above.
fn scaled(value: f64) -> (f64, i32) {
    let two = rounded(value, 2);
    if two < 10.0 {
        return (two, 2);
    }
    let one = rounded(value, 1);
    if one < 100.0 {
        (one, 1)
    } else {
        (rounded(value, 0), 0)
    }
}

/// `formatBytes`: `512 B`, `1.50 KB`, `62.8 GB`.
#[must_use]
pub fn bytes(value: u64) -> String {
    if value < 1024 {
        return format!("{value} B");
    }
    #[allow(clippy::cast_precision_loss)]
    let mut next = value as f64 / 1024.0;
    let units = ["KB", "MB", "GB", "TB"];
    let mut unit = 0;
    let (mut number, mut digits) = scaled(next);
    // The unit is picked after rounding, so 1023.6 KB reads "1.00 MB", not "1024 KB".
    while number >= 1024.0 && unit < units.len() - 1 {
        next /= 1024.0;
        unit += 1;
        (number, digits) = scaled(next);
    }
    let digits = usize::try_from(digits).unwrap_or_default();
    format!("{number:.digits$} {}", units[unit])
}

/// One gauge of the card's "Machine load" (`ThreadDetailsMachineLoad.tsx`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Gauge {
    pub name: &'static str,
    pub value: String,
    /// The value in full, where `value` is the shorter form.
    pub said: String,
    /// How full, in percent; none has no bar.
    pub fill: Option<u64>,
    /// Whether work stalls on it.
    pub level: Level,
    /// What stands beside it under the pointer, a line each.
    pub told: String,
}

/// The gauges: CPU, memory, the disk where the server says one, and disk I/O only while work
/// waits for it.
#[must_use]
pub fn gauges(of: &Resources, pressure: &Pressure) -> Vec<Gauge> {
    let gauge = |name, value: String, fill, level, told: String| Gauge {
        name,
        said: value.clone(),
        value,
        fill,
        level,
        told,
    };
    let cpu = of.cpu_utilization.map(percent);
    let cpu_told = if pressure.cpu == Level::None {
        let plural = if of.cpu_count == 1 { "" } else { "s" };
        format!("{} CPU{plural}", of.cpu_count)
    } else {
        "Some tasks are waiting for a free CPU.".to_owned()
    };
    let used = of
        .total_memory_bytes
        .saturating_sub(of.available_memory_bytes);
    let memory_told = if pressure.memory == Level::None {
        format!("{} available", bytes(of.available_memory_bytes))
    } else {
        "Agents keep waiting while the system frees up memory.".to_owned()
    };
    let (short, full) = memory(used, of.total_memory_bytes);
    let mut drawn = vec![
        gauge(
            "CPU",
            cpu.map_or_else(|| "Unavailable".to_owned(), |cpu| format!("{cpu}%")),
            cpu,
            pressure.cpu,
            cpu_told,
        ),
        Gauge {
            value: short,
            ..gauge(
                "Memory",
                full,
                (of.total_memory_bytes > 0).then(|| share(used, of.total_memory_bytes)),
                pressure.memory,
                memory_told,
            )
        },
    ];
    if let Some(storage) = storage(of) {
        let now = storage.primary;
        drawn.push(Gauge {
            said: format!(
                "{} of {} used, {} free",
                bytes(now.used),
                bytes(now.total),
                bytes(now.free)
            ),
            ..gauge(
                "Disk",
                format!("{} free", bytes(now.free)),
                Some(now.percent),
                pressure.disk,
                disk_told(&storage, pressure),
            )
        });
    }
    if pressure.io != Level::None {
        let value = if pressure.io == Level::Severe {
            "High wait time"
        } else {
            "Elevated wait time"
        };
        drawn.push(gauge(
            "Disk I/O",
            value.to_owned(),
            None,
            pressure.io,
            "Some tasks are waiting for disk reads or writes.".to_owned(),
        ));
    }
    drawn
}

/// "16.8 / 62.8 GB" where both have one unit, and "16.8 GB / 62.8 GB", the whole of it.
fn memory(used: u64, total: u64) -> (String, String) {
    let used = bytes(used);
    let total = bytes(total);
    let full = format!("{used} / {total}");
    let short = { used.split_once(' ') }
        .filter(|(_, unit)| total.ends_with(&format!(" {unit}")))
        .map(|(number, _)| format!("{number} / {total}"));
    (short.unwrap_or_else(|| full.clone()), full)
}

fn disk_told(storage: &Storage, pressure: &Pressure) -> String {
    let now = storage.primary;
    let mut lines = Vec::new();
    // The server warns of the fullest volume it writes to, which need not be the one shown.
    let warned = if storage.of_server {
        Some(
            pressure
                .disk_free_bytes
                .map_or(now.free, |free| free.min(now.free)),
        )
    } else {
        pressure.disk_free_bytes
    };
    let free = warned.map(|free| format!(" · {} free", bytes(free)));
    let free = free.unwrap_or_default();
    match pressure.disk {
        Level::Severe => {
            lines.push(format!("Almost out of disk space{free}"));
            let why = "Agents fail once the disk is full. Free space or remove unused worktrees.";
            lines.push(why.to_owned());
        }
        Level::Elevated => lines.push(format!("Running low on disk space{free}")),
        Level::None => {}
    }
    let count = storage.disks.len();
    // The one disk says nothing that the gauge does not.
    let one = match storage.disks.as_slice() {
        [disk] => {
            !storage.of_server || (disk.usage.total, disk.usage.free) == (now.total, now.free)
        }
        _ => false,
    };
    match storage.combined {
        Some(all) if count > 1 => {
            lines.push(format!("{} free across {count} disks", bytes(all.free)));
            lines.push(format!(
                "{} / {} used ({}%)",
                bytes(all.used),
                bytes(all.total),
                all.percent
            ));
        }
        _ => {
            lines.push(format!("{} free of {}", bytes(now.free), bytes(now.total)));
            lines.push(match storage.disks.as_slice() {
                [disk] if one => format!("{}% used · 1 disk · {}", now.percent, disk.name),
                _ => format!("{}% used", now.percent),
            });
        }
    }
    if count > 1 || (count == 1 && !one) {
        for disk in &storage.disks {
            let server = if disk.server { " (server data)" } else { "" };
            lines.push(format!(
                "{}{server}: {} / {}, {}%",
                disk.name,
                bytes(disk.usage.used),
                bytes(disk.usage.total),
                disk.usage.percent
            ));
        }
    }
    lines.join("\n")
}

#[cfg(test)]
mod tests {
    use serde_json::Value;

    use super::*;

    fn usage(value: &Value) -> Usage {
        let of = |key: &str| value[key].as_u64().expect(key);
        Usage {
            free: of("freeBytes"),
            used: of("usedBytes"),
            total: of("totalBytes"),
            percent: of("usedPercent"),
        }
    }

    #[test]
    fn a_level_of_a_later_server_costs_only_its_own_line() {
        let said = serde_json::json!({"memory": "critical", "cpu": "severe", "io": "elevated"});
        let read: Pressure = serde_json::from_value(said).expect("still a pressure");
        let levels = (read.memory, read.cpu, read.io);
        assert_eq!(levels, (Level::None, Level::Severe, Level::Elevated));
    }

    #[test]
    fn storage_and_sizes_are_said_as_upstream_says_them() {
        let expected: Value =
            serde_json::from_str(include_str!("../../tests/upstream/expected/load.json"))
                .expect("json");
        for case in expected["bytes"].as_array().expect("sizes") {
            let value = case[0].as_u64().expect("a size");
            assert_eq!(bytes(value), case[1].as_str().expect("words"), "{value}");
        }
        let cases = expected["storage"].as_array().expect("cases");
        assert!(cases.len() > 6);
        for case in cases {
            let resources: Resources =
                serde_json::from_value(case["snapshot"].clone()).expect("a snapshot");
            let made = storage(&resources);
            let wanted = &case["summary"];
            let name = &case["name"];
            let Some(made) = made else {
                assert!(wanted.is_null(), "{name}");
                continue;
            };
            assert_eq!(made.primary, usage(&wanted["primary"]), "{name}");
            assert_eq!(made.of_server, wanted["primarySource"] == "t3", "{name}");
            let combined = (!wanted["combined"].is_null()).then(|| usage(&wanted["combined"]));
            assert_eq!(made.combined, combined, "{name}");
            let disks: Vec<Mounted> = { wanted["disks"].as_array().expect("disks").iter() }
                .map(|disk| Mounted {
                    name: disk["displayName"].as_str().expect("a name").to_owned(),
                    mount: disk["mount"].as_str().expect("a mount").to_owned(),
                    usage: usage(disk),
                    server: disk["isT3Storage"] == true,
                })
                .collect();
            assert_eq!(made.disks, disks, "{name}");
        }
    }

    fn resources() -> Resources {
        Resources {
            cpu_utilization: Some(0.421),
            cpu_count: 8,
            available_memory_bytes: 46 << 30,
            total_memory_bytes: 64 << 30,
            disk_free_bytes: Some(100 << 30),
            disk_total_bytes: Some(400 << 30),
            disks: vec![Disk {
                mount: "/".to_owned(),
                free_bytes: 100 << 30,
                total_bytes: 400 << 30,
                is_t3_storage: true,
                ..Disk::default()
            }],
        }
    }

    #[test]
    fn the_gauges_say_the_load_and_warn_of_what_stalls_work() {
        let calm = gauges(&resources(), &Pressure::default());
        let said: Vec<_> = { calm.iter() }
            .map(|one| (one.name, one.value.as_str(), one.fill, one.told.as_str()))
            .collect();
        assert_eq!(
            said,
            [
                ("CPU", "42%", Some(42), "8 CPUs"),
                ("Memory", "18.0 / 64.0 GB", Some(28), "46.0 GB available"),
                (
                    "Disk",
                    "100 GB free",
                    Some(75),
                    "100 GB free of 400 GB\n75% used · 1 disk · /"
                ),
            ]
        );
        assert_eq!(calm[1].said, "18.0 GB / 64.0 GB");

        let stalled = Pressure {
            memory: Level::Elevated,
            cpu: Level::Severe,
            io: Level::Severe,
            disk: Level::Severe,
            disk_free_bytes: Some(2 << 30),
        };
        let mut two = resources();
        two.cpu_utilization = None;
        two.disks.push(Disk {
            mount: "/data".to_owned(),
            label: Some("Data".to_owned()),
            free_bytes: 300 << 30,
            total_bytes: 400 << 30,
            ..Disk::default()
        });
        let drawn = gauges(&two, &stalled);
        assert_eq!(
            (drawn[0].value.as_str(), drawn[0].fill),
            ("Unavailable", None)
        );
        assert_eq!(drawn[0].told, "Some tasks are waiting for a free CPU.");
        assert_eq!(
            drawn[2].told,
            "Almost out of disk space · 2.00 GB free\n\
             Agents fail once the disk is full. Free space or remove unused worktrees.\n\
             400 GB free across 2 disks\n400 GB / 800 GB used (50%)\n\
             / (server data): 300 GB / 400 GB, 75%\nData: 100 GB / 400 GB, 25%"
        );
        assert_eq!(
            (drawn[3].name, drawn[3].value.as_str()),
            ("Disk I/O", "High wait time")
        );
        assert_eq!(drawn[3].fill, None);
    }
}
