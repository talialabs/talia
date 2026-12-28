//! Made-up browsers in a home that is thrown away. No browser, Keychain or keyring of this computer is
//! asked for anything.

use std::path::Path;
use std::sync::Mutex;

use serde_json::{Value, json};
use talia_prims::ManualClock;

use super::*;

const UPSTREAM: &str = include_str!("../../tests/upstream/expected/browser_import.json");

/// Gives out what a case says, and remembers what it was asked for.
#[derive(Default)]
struct MadeUp {
    secret: Value,
    asked: Mutex<Vec<String>>,
}

impl MadeUp {
    fn asked_for(&self, what: String) -> Result<Secret, Reason> {
        self.asked.lock().unwrap().push(what);
        match (&self.secret, self.secret.as_i64()) {
            (_, Some(3)) => Err(Reason::NeedsKeychainApproval),
            (_, Some(4)) => Err(Reason::KeychainUnavailable),
            (Value::String(word), _) if word == "refused" => Err(Reason::NeedsKeychainApproval),
            (Value::String(word), _) => {
                Secret::new(word.clone()).ok_or(Reason::KeychainItemMissing)
            }
            _ => Err(Reason::KeychainItemMissing),
        }
    }
}

impl Secrets for MadeUp {
    fn keychain(&self, service: &str, account: &str) -> Result<Secret, Reason> {
        self.asked_for(format!("{service}/{account}"))
    }

    fn keyring(&self, application: &str) -> Result<Secret, Reason> {
        self.asked_for(application.to_owned())
    }
}

fn computer(folder: &Path, platform: Platform, secrets: Arc<MadeUp>) -> Computer {
    let home = folder.join("home");
    Computer {
        platform,
        config_home: home.join(".config"),
        chrome_config_home: home.join(".config"),
        home,
        host_name: "made-up-host".to_owned(),
        addresses: Arc::new(|| vec![[127, 0, 0, 1].into(), [127, 0, 1, 1].into()]),
        secrets,
        asks_access: Arc::new(|| false),
        policy: Places {
            file: folder.join("policy.json"),
            profile: None,
        },
        clock: Arc::new(ManualClock::default()),
    }
}

/// The files of a case, made as the script that recorded upstream makes them.
fn make(root: &Path, files: &Value, outside: &str) {
    for (name, file) in files.as_object().unwrap() {
        let path = root.join(name);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        if let Some(target) = file["link"].as_str() {
            std::os::unix::fs::symlink(target, path).unwrap();
        } else if let Some(hex) = file["hex"].as_str() {
            let byte = |at| u8::from_str_radix(&hex[at..at + 2], 16).unwrap();
            let bytes: Vec<u8> = (0..hex.len()).step_by(2).map(byte).collect();
            std::fs::write(path, bytes).unwrap();
        } else if let Some(text) = file["text"].as_str() {
            std::fs::write(path, text.replace("OUTSIDE", outside)).unwrap();
        } else {
            let database = rusqlite::Connection::open(path).unwrap();
            for statement in file["sql"].as_array().unwrap() {
                database.execute_batch(statement.as_str().unwrap()).unwrap();
            }
        }
    }
}

/// `BrowserImportUnavailableReason` and the like.
fn token(reason: Reason) -> String {
    let name = format!("{reason:?}");
    name[..1].to_ascii_lowercase() + &name[1..]
}

/// What upstream hands to Electron for a cookie.
fn electrons(cookie: &Cookie) -> Value {
    let scheme = if cookie.secure { "https" } else { "http" };
    let host = if cookie.host.contains(':') && !cookie.host.starts_with('[') {
        format!("[{}]", cookie.host)
    } else {
        cookie.host.clone()
    };
    let mut made = json!({
        "url": format!("{scheme}://{host}{}", cookie.path),
        "name": cookie.name,
        "value": cookie.value,
        "path": cookie.path,
        "secure": cookie.secure,
        "httpOnly": cookie.http_only,
        "sameSite": match cookie.same_site {
            SameSite::Unspecified => "unspecified",
            SameSite::None => "no_restriction",
            SameSite::Lax => "lax",
            SameSite::Strict => "strict",
        },
    });
    if cookie.is_for_domain {
        made["domain"] = format!(".{}", cookie.host).into();
    }
    if let Some(expires) = cookie.expires {
        #[expect(clippy::cast_possible_truncation, reason = "a date")]
        let whole = expires as i64;
        assert!((whole as f64 - expires).abs() < f64::EPSILON);
        made["expirationDate"] = whole.into();
    }
    made
}

#[test]
fn made_up_browsers_are_listed_and_read_as_upstream_does() {
    let upstream: Value = serde_json::from_str(UPSTREAM).unwrap();
    let homes = upstream["homes"].as_array().unwrap();
    assert!(homes.len() > 40);
    for case in homes {
        let about = format!("{} ({})", case["name"], case["platform"]);
        let folder = tempfile::tempdir().unwrap();
        let root = folder.path().canonicalize().unwrap();
        let [home, outside] = ["home", "outside"].map(|name| root.join(name));
        std::fs::create_dir(&home).unwrap();
        let outside_text = outside.to_str().unwrap();
        make(&home, &case["files"], outside_text);
        make(&outside, &case["outside"], outside_text);
        let secrets = Arc::new(MadeUp {
            secret: case["secret"].clone(),
            ..MadeUp::default()
        });
        let platform = match case["platform"].as_str() {
            Some("darwin") => Platform::Mac,
            _ => Platform::Linux,
        };
        let mut computer = computer(&root, platform, Arc::clone(&secrets));
        if let Some(config) = case["config"].as_str() {
            computer.config_home = home.join(config);
        }
        if let Some(chrome) = case["chrome"].as_str() {
            computer.chrome_config_home = home.join(chrome);
        }
        let short = |path: &str| {
            path.replace(home.to_str().unwrap(), "HOME")
                .replace(outside_text, "OUTSIDE")
        };

        let sources = sources::list(&computer);
        let listed: Vec<Value> = { sources.iter() }
            .map(|source| {
                let profile = |profile: &SourceProfile| {
                    let mut listed = json!({
                        "directory": short(&profile.directory),
                        "name": short(&profile.name),
                    });
                    if let Some(count) = profile.cookies {
                        listed["cookieCount"] = count.into();
                    }
                    listed
                };
                let mut listed =
                    json!({"id": source.id.id(), "name": source.id.name(), "profiles": []});
                match &source.profiles {
                    Ok(profiles) => listed["profiles"] = profiles.iter().map(profile).collect(),
                    Err(reason) => listed["unavailable"] = token(*reason).into(),
                }
                listed
            })
            .collect();
        assert_eq!(Value::from(listed), case["answer"]["sources"], "{about}");
        assert!(
            secrets.asked.lock().unwrap().is_empty(),
            "{about}: a listing asks for no key"
        );

        let mut imports = Vec::new();
        for source in &sources {
            for profile in source.profiles.iter().flatten() {
                let mut done =
                    json!({"source": source.id.id(), "directory": short(&profile.directory)});
                match sources::read(&computer, source.id, &profile.directory) {
                    Ok(jar) => {
                        done["imported"] = jar.cookies.len().into();
                        done["skipped"] = jar.unreadable.into();
                        done["skippedDomains"] = jar.unreadable_hosts.into();
                        done["cookies"] = jar.cookies.iter().map(electrons).collect();
                    }
                    Err(reason) => {
                        done["reason"] = token(reason).into();
                        done["cookies"] = json!([]);
                    }
                }
                imports.push(done);
            }
        }
        assert_eq!(Value::from(imports), case["answer"]["imports"], "{about}");
        let asked = Value::from(secrets.asked.lock().unwrap().clone());
        assert_eq!(asked, case["answer"]["keys"], "{about}");
    }
}

/// A Helium with one profile and one cookie in plain text.
fn helium(folder: &Path) -> Computer {
    let files = json!({
        "Library/Application Support/net.imput.helium/Default/Cookies": {"sql": [
            "create table meta (key text primary key, value)",
            "insert into meta values ('version', 23)",
            "create table cookies (host_key text, name text, value text, encrypted_value blob, \
             path text, expires_utc integer, is_secure integer, is_httponly integer, \
             samesite integer, top_frame_site_key text)",
            "insert into cookies values \
             ('app.example', 'made-up name', 'made-up value', x'', '/', 0, 1, 0, 1, '')",
        ]},
    });
    make(&folder.join("home"), &files, "");
    let secret = json!("made-up password");
    let secrets = MadeUp {
        secret,
        ..MadeUp::default()
    };
    computer(folder, Platform::Mac, Arc::new(secrets))
}

#[tokio::test]
async fn a_policy_that_forbids_or_cannot_be_used_ends_it_before_anything_is_looked_at() {
    let upstream: Value = serde_json::from_str(UPSTREAM).unwrap();
    let folder = tempfile::tempdir().unwrap();
    let mut computer = helium(folder.path());
    let file = folder.path().join("policy.json");
    for case in upstream["policies"].as_array().unwrap() {
        std::fs::write(&file, case["policy"].as_str().unwrap()).unwrap();
        let secrets = Arc::new(MadeUp {
            secret: json!("made-up password"),
            ..MadeUp::default()
        });
        computer.secrets = Arc::clone(&secrets) as Arc<dyn Secrets>;
        let expected = case["forbidden"].as_str();
        let expected = expected.map(|words| words.replace("FILE", file.to_str().unwrap()));
        assert_eq!(forbidden(&computer).await, expected, "{case}");
        let read = read(computer.clone(), SourceId::Helium, "Default".to_owned()).await;
        let asked = secrets.asked.lock().unwrap().len();
        match expected {
            Some(words) => {
                assert_eq!(read, Err(Refused::Policy(words)), "{case}");
                assert_eq!(asked, 0, "{case}");
            }
            None => {
                assert_eq!(read.unwrap().cookies.len(), 1, "{case}");
                assert_eq!(asked, 1, "{case}");
            }
        }
    }
    // A folder in its place cannot be read.
    std::fs::remove_file(&file).unwrap();
    std::fs::create_dir(&file).unwrap();
    assert!(forbidden(&computer).await.is_some());
}

#[test]
fn only_a_folder_that_a_new_listing_has_is_read() {
    let folder = tempfile::tempdir().unwrap();
    let computer = helium(folder.path());
    let root = computer
        .home
        .join("Library/Application Support/net.imput.helium");
    // There, and a good database, but not in the browser's own list.
    let hidden = folder.path().join("home/elsewhere");
    std::fs::create_dir(&hidden).unwrap();
    std::fs::copy(root.join("Default/Cookies"), hidden.join("Cookies")).unwrap();
    for directory in [
        hidden.to_str().unwrap(),
        "../../../elsewhere",
        "Default/",
        "./Default",
        "",
        ".",
    ] {
        let read = sources::read(&computer, SourceId::Helium, directory);
        assert_eq!(read, Err(Reason::UnknownSourceProfile), "{directory}");
    }
    assert!(sources::read(&computer, SourceId::Helium, "Default").is_ok());
    // One that was listed before and is gone.
    std::fs::rename(root.join("Default"), root.join("Profile 1")).unwrap();
    let read = sources::read(&computer, SourceId::Helium, "Default");
    assert_eq!(read, Err(Reason::UnknownSourceProfile));
}

#[test]
fn nothing_is_written_beside_the_source() {
    let folder = tempfile::tempdir().unwrap();
    let computer = helium(folder.path());
    let root = computer
        .home
        .join("Library/Application Support/net.imput.helium/Default");
    let before = std::fs::read(root.join("Cookies")).unwrap();
    sources::list(&computer);
    sources::read(&computer, SourceId::Helium, "Default").unwrap();
    assert_eq!(std::fs::read(root.join("Cookies")).unwrap(), before);
    let names = std::fs::read_dir(&root).unwrap().flatten();
    let names: Vec<_> = names.map(|one| one.file_name()).collect();
    assert_eq!(names, ["Cookies"]);
}

#[test]
fn what_a_cookie_and_a_password_hold_is_not_shown() {
    let folder = tempfile::tempdir().unwrap();
    let jar = sources::read(&helium(folder.path()), SourceId::Helium, "Default").unwrap();
    assert_eq!(jar.cookies[0].value, "made-up value");
    let secret = Secret::new("made-up password".to_owned()).unwrap();
    let shown = format!(
        "{jar:?} {:#?} {secret:?} {:?}",
        jar.cookies,
        keys::Keys::of_mac(&secret)
    );
    assert!(
        !shown.contains("made-up") && !shown.contains("app.example"),
        "{shown}"
    );
    assert_eq!(shown.matches("Key(..)").count(), 1, "{shown}");
}

/// Run again by the test below, in a process of its own: a lock does not hold off the process that
/// has it.
const HOLDS: &str = "TALIA_TEST_HOLDS_LOCK";

#[test]
fn a_firefox_that_holds_its_lock_runs() {
    use std::io::{BufRead as _, BufReader, Read as _, Write as _};

    if let Some(file) = std::env::var_os(HOLDS) {
        let file = std::fs::File::options().write(true).open(file).unwrap();
        rustix::fs::fcntl_lock(&file, rustix::fs::FlockOperation::NonBlockingLockExclusive)
            .unwrap();
        println!("\nheld");
        std::io::stdout().flush().unwrap();
        // Until the other one lets go.
        drop(std::io::stdin().read(&mut [0]));
        return;
    }
    let folder = tempfile::tempdir().unwrap();
    let computer = computer(folder.path(), Platform::Linux, Arc::default());
    let lock = folder.path().join(".parentlock");
    assert!(!running::firefox(folder.path(), &computer));
    std::fs::write(&lock, "").unwrap();
    assert!(!running::firefox(folder.path(), &computer));
    let mut holder = std::process::Command::new(std::env::current_exe().unwrap())
        .args(["--exact", "--nocapture"])
        .arg("browser_import::tests::a_firefox_that_holds_its_lock_runs")
        .env(HOLDS, &lock)
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    let said = BufReader::new(holder.stdout.take().unwrap());
    let is_held = said
        .lines()
        .map_while(Result::ok)
        .any(|line| line == "held");
    let runs = running::firefox(folder.path(), &computer);
    drop(holder.stdin.take());
    holder.wait().unwrap();
    assert!(is_held && runs);
    assert!(!running::firefox(folder.path(), &computer));
}

#[cfg(all(unix, not(target_os = "macos")))]
mod keyring;
