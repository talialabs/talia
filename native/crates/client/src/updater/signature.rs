//! SECURITY: who signed a version of this app. On a Mac a version is installed, and the one that
//! runs replaced, only when it was signed with the Developer ID of talia's team and notarized by
//! Apple: the same that `.github/workflows/release.yml` asks of a signed app before it is released.
//! The team is built in, as the address of the releases is.
//!
//! The decision is made here on every system; only [`System`] runs the Mac's own programs.

use std::io;
use std::path::Path;
use std::process::{Command, Stdio};

use super::Failure;
use crate::store::{TEAM, requirement};

/// SECURITY: true only in a build made with `TALIA_TRIAL_SIGNATURES=yes` while it was compiled, for a
/// trial of the update on a Mac that has no signature of talia's: it takes any signature that is
/// whole. Nothing that is set, asked or answered later turns it on, and `--check-version`, which
/// `scripts/put-version` asks of a version before a person gets it, says no in such a build. As it is
/// released (without debug assertions) it does not even compile.
pub const TRIAL: bool = match option_env!("TALIA_TRIAL_SIGNATURES") {
    Some(set) => matches!(set.as_bytes(), b"yes"),
    None => false,
};
const _: () = assert!(!TRIAL || cfg!(debug_assertions));

const CODESIGN: &str = "/usr/bin/codesign";
const SPCTL: &str = "/usr/sbin/spctl";
const PLUTIL: &str = "/usr/bin/plutil";
/// What Gatekeeper says of an app that Apple has notarized. Any other source is refused, also when
/// Gatekeeper itself was turned off and accepts everything.
const NOTARIZED: &str = "source=Notarized Developer ID";

/// Runs a program of the system. Answers whether it succeeded and all it printed.
trait Tools {
    fn run(&self, program: &str, given: &[&str], app: &Path) -> io::Result<(bool, String)>;
}

struct System;

impl Tools for System {
    fn run(&self, program: &str, given: &[&str], app: &Path) -> io::Result<(bool, String)> {
        let done = Command::new(program)
            .args(given)
            .arg(app)
            // Nothing that was set for the app changes what they do.
            .env_clear()
            .env("PATH", "/usr/bin:/bin:/usr/sbin:/sbin")
            .stdin(Stdio::null())
            .output()?;
        let said = [done.stdout, done.stderr].concat();
        let said = String::from_utf8_lossy(&said).into_owned();
        Ok((done.status.success(), said))
    }
}

/// Whether `app` is talia of this version, signed by who signs talia. Linux has no such signature;
/// what stands in for it there, and what does not, is said in [`super::fetch`].
///
/// # Errors
/// When it is not, or when that cannot be found out.
pub fn verify(app: &Path, version: &str) -> Result<(), Failure> {
    if cfg!(target_os = "macos") {
        return if TRIAL {
            whole(app, version, &System)
        } else {
            signed(app, version, TEAM, &System)
        };
    }
    Ok(())
}

fn signed(app: &Path, version: &str, team: &str, tools: &dyn Tools) -> Result<(), Failure> {
    let no = |why: &str| Err(Failure::Signature(why.to_owned()));
    let Some(requirement) = requirement(team) else {
        return no("this version of the app knows no signature yet");
    };
    // Every file of the bundle and the server in it are as they were signed.
    let requirement = format!("-R={requirement}");
    let whole = ["--verify", "--deep", "--strict", &requirement];
    if !run(tools, CODESIGN, &whole, app)?.0 {
        return no("it is not signed by talia's developer, or was changed since");
    }
    let (accepted, said) = run(tools, SPCTL, &["-a", "-vv", "-t", "exec"], app)?;
    if !accepted || !said.lines().any(|line| line == NOTARIZED) {
        return no("Apple has not notarized it");
    }
    is_version(app, version, tools)
}

fn run(
    tools: &dyn Tools,
    program: &str,
    given: &[&str],
    app: &Path,
) -> Result<(bool, String), Failure> {
    let ran = tools.run(program, given, app);
    ran.map_err(|error| Failure::Signature(format!("{program} cannot be asked: {error}")))
}

/// [`signed`] in a [`TRIAL`] build: nothing was changed since it was signed, by whomever.
fn whole(app: &Path, version: &str, tools: &dyn Tools) -> Result<(), Failure> {
    if !run(tools, CODESIGN, &["--verify", "--deep", "--strict"], app)?.0 {
        let why = "it is not signed, or was changed since".to_owned();
        return Err(Failure::Signature(why));
    }
    is_version(app, version, tools)
}

/// Under the signature, unlike the VERSION file beside the app.
fn is_version(app: &Path, version: &str, tools: &dyn Tools) -> Result<(), Failure> {
    let named = ["-extract", "CFBundleShortVersionString", "raw", "-o", "-"];
    let (read, said) = run(tools, PLUTIL, &named, &app.join("Contents/Info.plist"))?;
    if !read || said.trim_end() != version {
        return Err(Failure::Version(version.to_owned()));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;

    use super::*;

    const GOOD: &str = "ABCDE12345";

    /// Answers as the Mac's programs do, but for one of them.
    struct Mac {
        codesign: (bool, &'static str),
        spctl: (bool, &'static str),
        plutil: (bool, &'static str),
        asked: RefCell<Vec<String>>,
    }

    fn mac() -> Mac {
        Mac {
            codesign: (true, ""),
            spctl: (
                true,
                "/x/talia.app: accepted\nsource=Notarized Developer ID\norigin=Developer ID\n",
            ),
            plutil: (true, "0.2.0\n"),
            asked: RefCell::default(),
        }
    }

    impl Tools for Mac {
        fn run(&self, program: &str, given: &[&str], app: &Path) -> io::Result<(bool, String)> {
            let said = format!("{program} {} {}", given.join(" "), app.display());
            self.asked.borrow_mut().push(said);
            let (succeeds, said) = match program {
                CODESIGN => self.codesign,
                SPCTL => self.spctl,
                PLUTIL => self.plutil,
                _ => return Err(io::ErrorKind::NotFound.into()),
            };
            Ok((succeeds, said.to_owned()))
        }
    }

    fn tried(mac: &Mac, team: &str) -> Result<(), Failure> {
        signed(Path::new("/x/talia.app"), "0.2.0", team, mac)
    }

    #[test]
    fn a_mac_app_needs_talias_signature_and_apples_word_and_its_own_version() {
        let good = mac();
        assert_eq!(tried(&good, GOOD), Ok(()));
        let asked = good.asked.take();
        assert_eq!(asked.len(), 3);
        for part in [
            "/usr/bin/codesign --verify --deep --strict -R=anchor apple generic",
            "identifier \"dev.talialabs.talia.native\"",
            "certificate leaf[subject.OU] = \"ABCDE12345\"",
        ] {
            assert!(asked[0].contains(part), "{}", asked[0]);
        }
        assert!(asked[2].ends_with("/x/talia.app/Contents/Info.plist"));

        let refused = |mac: Mac| tried(&mac, GOOD).is_err();
        assert!(refused(Mac {
            codesign: (false, "test-requirement: code failed"),
            ..mac()
        }));
        for spctl in [
            (false, "rejected\nsource=Notarized Developer ID"),
            (true, "accepted\nsource=Developer ID"),
            (true, "accepted\nsource=Unnotarized Developer ID"),
            (true, "accepted\noverride=security disabled"),
            (true, "x source=Notarized Developer ID"),
        ] {
            assert!(refused(Mac { spctl, ..mac() }), "{spctl:?}");
        }
        for plutil in [(true, "0.1.0\n"), (true, ""), (false, "0.2.0")] {
            assert!(refused(Mac { plutil, ..mac() }), "{plutil:?}");
        }
    }

    #[test]
    fn only_a_build_for_a_trial_takes_any_signature_and_that_is_no_usual_one() {
        assert!(!std::hint::black_box(TRIAL));
        let stranger = Mac {
            codesign: (true, ""),
            spctl: (false, "rejected"),
            ..mac()
        };
        let app = Path::new("/x/talia.app");
        assert_eq!(whole(app, "0.2.0", &stranger), Ok(()));
        assert!(signed(app, "0.2.0", GOOD, &stranger).is_err());
        let broken = Mac {
            codesign: (false, "a sealed resource is missing or invalid"),
            ..mac()
        };
        assert!(whole(app, "0.2.0", &broken).is_err());
        assert!(whole(app, "0.3.0", &stranger).is_err());
    }

    #[test]
    fn without_a_team_nothing_is_even_asked() {
        for team in ["", "ABC", "abcde12345", "ABCDE1234\""] {
            let mac = mac();
            assert!(tried(&mac, team).is_err());
            assert!(mac.asked.take().is_empty());
        }
    }

    /// On GitHub's Mac: a real app that is signed for one computer only, and one that is changed.
    #[cfg(target_os = "macos")]
    #[test]
    fn a_macs_own_programs_refuse_what_is_not_talias() {
        let home = tempfile::tempdir().unwrap();
        let app = home.path().join("talia.app");
        std::fs::create_dir_all(app.join("Contents/MacOS")).unwrap();
        std::fs::copy("/usr/bin/true", app.join("Contents/MacOS/talia-native")).unwrap();
        let plist = "<?xml version=\"1.0\" encoding=\"UTF-8\"?><plist version=\"1.0\"><dict>\
                     <key>CFBundleIdentifier</key><string>dev.talialabs.talia.native</string>\
                     <key>CFBundleExecutable</key><string>talia-native</string>\
                     <key>CFBundlePackageType</key><string>APPL</string>\
                     <key>CFBundleShortVersionString</key><string>0.2.0</string></dict></plist>";
        std::fs::write(app.join("Contents/Info.plist"), plist).unwrap();
        let (signed_here, said) = System
            .run(CODESIGN, &["--force", "--sign", "-"], &app)
            .unwrap();
        assert!(signed_here, "{said}");
        let whole = ["--verify", "--deep", "--strict"];
        assert!(System.run(CODESIGN, &whole, &app).unwrap().0);
        assert!(matches!(
            signed(&app, "0.2.0", GOOD, &System),
            Err(Failure::Signature(_))
        ));
        assert!(verify(&app, "0.2.0").is_err());
        // So this copy is never updated either, signed for one computer or not at all.
        let may = || super::super::may_update(&app, "0.2.0");
        assert!(matches!(may(), Err(Failure::Place(_))));
        assert!(
            System
                .run(CODESIGN, &["--remove-signature"], &app)
                .unwrap()
                .0
        );
        assert!(matches!(may(), Err(Failure::Place(_))));
        // Its version is read as the check reads it.
        let named = ["-extract", "CFBundleShortVersionString", "raw", "-o", "-"];
        let read = System.run(PLUTIL, &named, &app.join("Contents/Info.plist"));
        assert_eq!(read.unwrap(), (true, "0.2.0\n".to_owned()));
        // Apple's own app is signed, and not by talia.
        let theirs = Path::new("/System/Applications/Calculator.app");
        assert!(signed(theirs, "0.2.0", GOOD, &System).is_err());
    }
}
