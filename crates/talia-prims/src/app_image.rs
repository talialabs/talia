//! A server that runs from an AppImage must not hand the AppImage's own
//! libraries and search paths to what it starts (`stripAppImageRuntimeEnv`,
//! `packages/shared/src/appImageRuntimeEnv.ts`).

use std::collections::BTreeMap;
use std::ffi::{OsStr, OsString};

const OWN: [&str; 4] = ["APPIMAGE", "APPDIR", "ARGV0", "OWD"];
const PATH_LIKE: [&str; 4] = [
    "PATH",
    "LD_LIBRARY_PATH",
    "XDG_DATA_DIRS",
    "GSETTINGS_SCHEMA_DIR",
];

fn parts(path: &str) -> Vec<&str> {
    path.split('/')
        .filter(|part| !part.is_empty() && *part != ".")
        .collect()
}

pub fn strip(env: &mut BTreeMap<OsString, OsString>) {
    let text = |env: &BTreeMap<OsString, OsString>, name: &str| {
        env.get(OsStr::new(name))
            .and_then(|value| value.to_str())
            .map(str::to_owned)
    };
    let app_dir = text(env, "APPDIR");
    if app_dir.is_none() && !env.contains_key(OsStr::new("APPIMAGE")) {
        return;
    }
    for name in OWN {
        env.remove(OsStr::new(name));
    }
    let Some(app_dir) = app_dir else { return };
    let app_parts = parts(&app_dir);
    if app_parts.is_empty() {
        return;
    }
    // Where `..` lands depends on links, so such an entry may point outside.
    let inside = |entry: &str| {
        let entry_parts = parts(entry);
        entry.starts_with('/') == app_dir.starts_with('/')
            && !entry_parts.contains(&"..")
            && entry_parts.starts_with(&app_parts)
    };
    for name in PATH_LIKE {
        let Some(value) = text(env, name) else {
            continue;
        };
        // `ld.so` also splits on semicolons.
        let separators: &[char] = if name == "LD_LIBRARY_PATH" {
            &[':', ';']
        } else {
            &[':']
        };
        let all: Vec<&str> = value.split(separators).collect();
        let kept: Vec<&str> = all.iter().copied().filter(|entry| !inside(entry)).collect();
        match kept.as_slice() {
            kept if kept.len() == all.len() => {}
            [] => {
                env.remove(OsStr::new(name));
            }
            // An empty entry means the current directory; a lone one must stay
            // `:`, since nothing means none.
            [""] => {
                env.insert(name.into(), ":".into());
            }
            kept => {
                env.insert(name.into(), kept.join(":").into());
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_points_into_the_app_image_goes() {
        let mut env: BTreeMap<OsString, OsString> = [
            ("APPIMAGE", "/x/app.AppImage"),
            ("APPDIR", "/tmp/.mount_a/"),
            ("ARGV0", "app"),
            ("PATH", "/tmp/.mount_a/usr/bin:/usr/bin:/tmp/.mount_a/../b"),
            ("LD_LIBRARY_PATH", "/tmp/.mount_a/usr/lib;/tmp/.mount_a"),
            ("XDG_DATA_DIRS", ":/tmp/.mount_a/share"),
            ("GSETTINGS_SCHEMA_DIR", "/tmp/.mount_ab"),
            ("HOME", "/home/t"),
        ]
        .into_iter()
        .map(|(name, value)| (name.into(), value.into()))
        .collect();
        strip(&mut env);
        let left: Vec<(&str, &str)> = env
            .iter()
            .filter_map(|(name, value)| Some((name.to_str()?, value.to_str()?)))
            .collect();
        assert_eq!(
            left,
            [
                ("GSETTINGS_SCHEMA_DIR", "/tmp/.mount_ab"),
                ("HOME", "/home/t"),
                ("PATH", "/usr/bin:/tmp/.mount_a/../b"),
                ("XDG_DATA_DIRS", ":"),
            ]
        );
    }
}
