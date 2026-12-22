//! Where the programs that this server installed for agents are
//! (`acpRegistryManagedBinaryDirectories`), for the `PATH` of terminals.

use std::cmp::Ordering;
use std::path::{Path, PathBuf};

use talia_prims::collate::locale_compare_numeric;

use crate::binaries::command_path;
use crate::index;
use crate::packages::{Receipt, version_folder};

/// The folders below the data directory `base` that hold an installed agent's
/// program, a newer version before an older one. It reads files.
#[must_use]
pub fn directories(base: &Path) -> Vec<PathBuf> {
    let tools = base.join("tools");
    let caches = base.join("caches").join("acp-registry");
    let mut found = packages(&tools, &caches.join("package-installs"));
    if let Some(platform) = index::platform() {
        found.extend(binaries(&tools, &caches.join("registry.json"), &platform));
    }
    let mut seen = std::collections::HashSet::new();
    found.retain(|directory| seen.insert(directory.clone()));
    found
}

/// The names in `folder`, sorted.
fn names(folder: &Path) -> Vec<String> {
    let entries = std::fs::read_dir(folder).into_iter().flatten().flatten();
    let mut names: Vec<String> = entries
        .filter_map(|entry| entry.file_name().into_string().ok())
        .collect();
    names.sort();
    names
}

/// From the receipts of npm and uv installs.
fn packages(tools: &Path, receipts: &Path) -> Vec<PathBuf> {
    let holds = |name: String| {
        let text = std::fs::read(receipts.join(name)).ok()?;
        let receipt: Receipt = serde_json::from_slice(&text).ok()?;
        let manager = match receipt.distribution.as_str() {
            "npx" => "npm",
            _ => "python",
        };
        let version = version_folder(&receipt.agent_version);
        let bin = tools.join(&receipt.agent_id).join(version).join(manager);
        let bin = bin.join("bin");
        let executable = Path::new(&receipt.executable_path);
        let holds = Path::new(&receipt.bin_directory) == bin
            && executable.parent() == Some(&bin)
            && executable.exists();
        holds.then_some(bin)
    };
    names(receipts).into_iter().filter_map(holds).collect()
}

/// From the downloaded programs, whose place in the archive the kept index
/// says.
fn binaries(tools: &Path, registry: &Path, platform: &str) -> Vec<PathBuf> {
    let index = std::fs::read_to_string(registry).ok();
    let index = index.and_then(|text| index::decode(&text).ok());
    let agents = index.map(|index| index.agents).unwrap_or_default();
    let mut found = Vec::new();
    for agent in names(tools) {
        let mut versions = names(&tools.join(&agent));
        versions.sort_by(|left, right| match locale_compare_numeric(right, left) {
            Ordering::Equal => right.cmp(left),
            order => order,
        });
        for version in versions {
            let root = tools.join(&agent).join(&version).join(platform);
            if !root.exists() {
                continue;
            }
            let known = agents
                .iter()
                .find(|it| it.id == agent && version_folder(&it.version) == version);
            let command = known
                .and_then(|it| it.binary.get(platform))
                .and_then(|binary| command_path(&binary.command));
            let directory = match command.as_deref().and_then(<[String]>::split_last) {
                Some((_, folders)) => folders.iter().fold(root.clone(), |at, name| at.join(name)),
                None => root.clone(),
            };
            if directory == root || directory.exists() {
                found.push(directory);
            }
        }
    }
    found
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_what_the_receipts_and_the_kept_index_name() {
        let base = tempfile::tempdir().unwrap();
        let base = base.path();
        let write = |path: &str, text: &str| {
            let path = base.join(path);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, text).unwrap();
        };
        let platform = index::platform().unwrap();
        let program = format!("tools/goose/1.10.0/{platform}/dist/goose");
        write(&program, "");
        write(&format!("tools/goose/1.9.0/{platform}/goose"), "");
        write("tools/other/1.0.0/some-other-platform/other", "");
        let binary = serde_json::json!({ "archive": "https://a/b.tar.gz", "cmd": "./dist/goose" });
        let registry = serde_json::json!({ "version": "1.0.0", "agents": [{
            "id": "goose", "name": "Goose", "version": "1.10.0", "description": "d",
            "authors": [], "distribution": { "binary": { platform.as_str(): binary } },
        }] });
        write("caches/acp-registry/registry.json", &registry.to_string());
        let bin = base.join("tools/pkg/2.0.0%2B1/npm/bin");
        let executable = bin.join("pkg");
        write("tools/pkg/2.0.0%2B1/npm/bin/pkg", "");
        let receipt = serde_json::json!({
            "agentId": "pkg", "agentVersion": "2.0.0+1", "distribution": "npx",
            "packageSpec": "pkg@2.0.0", "managerPath": "/usr/bin/npm",
            "binDirectory": bin, "executablePath": executable,
        });
        write(
            "caches/acp-registry/package-installs/a.json",
            &receipt.to_string(),
        );

        let goose = base.join("tools/goose");
        assert_eq!(
            directories(base),
            [
                bin,
                goose.join("1.10.0").join(&platform).join("dist"),
                goose.join("1.9.0").join(&platform),
            ]
        );
    }
}
