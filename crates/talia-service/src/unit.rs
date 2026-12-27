//! The unit file: what is written, and what one that is there says.

use std::path::{Path, PathBuf};

use crate::{Install, Refused};

/// talia's own name. T3 Code's is `t3code.service`.
pub const UNIT: &str = "talia.service";

/// The same for launchd.
pub const LABEL: &str = "dev.talialabs.talia.service";

/// The unit that installs an update somebody has pressed for, outside the
/// service. It is in no file of systemd's, and gone when it is done.
pub const UPDATER: &str = "talia-update.service";

/// The same for launchd.
pub const UPDATER_LABEL: &str = "dev.talialabs.talia.update";

/// Where launchd puts what the server prints, which is little: the rest goes
/// to its log.
pub fn output_file(base_dir: &Path) -> PathBuf {
    base_dir.join("userdata/logs/service.log")
}

/// How the server ends when another one has the data folder. Trying again
/// would not help, and could take the folder in the moment the other restarts.
const FOLDER_IN_USE: u8 = 78;

/// Where `--lan` listens.
pub(crate) const EVERYWHERE: &str = "0.0.0.0";

/// Variables for the server and its agents, below the data folder. Optional;
/// a service sees nothing that a terminal's shell exported.
pub const ENVIRONMENT_FILE: &str = "service.env";

/// systemd puts something in the place of `%…` everywhere, and of `$…` in the
/// arguments of a command.
fn quoted(value: &str) -> String {
    let mut text = String::from("\"");
    for character in value.chars() {
        match character {
            '%' => text.push_str("%%"),
            '$' => text.push_str("$$"),
            '"' | '\\' => {
                text.push('\\');
                text.push(character);
            }
            _ => text.push(character),
        }
    }
    text.push('"');
    text
}

fn text_of(path: &Path) -> Result<&str, Refused> {
    let text = path
        .to_str()
        .filter(|text| !text.contains(char::is_control));
    text.ok_or_else(|| {
        Refused(format!(
            "{} cannot stand in the file of a service: it has a control character, or is not UTF-8.",
            path.display()
        ))
    })
}

/// The arguments the service starts the server with.
fn arguments(options: &Install) -> Result<Vec<String>, Refused> {
    let mut arguments = vec![
        "serve".to_owned(),
        "--service".to_owned(),
        "--base-dir".to_owned(),
        text_of(&options.base_dir)?.to_owned(),
        "--port".to_owned(),
        options.port.to_string(),
    ];
    if options.lan {
        arguments.push("--lan=true".to_owned());
    } else {
        let host = text_of(Path::new(&options.host))?;
        arguments.extend(["--host".to_owned(), host.to_owned()]);
    }
    if let Some(port) = options.tailscale_serve {
        arguments.push("--tailscale-serve=true".to_owned());
        arguments.extend(["--tailscale-serve-port".to_owned(), port.to_string()]);
    }
    if let Some(folder) = &options.static_dir {
        arguments.extend(["--static-dir".to_owned(), text_of(folder)?.to_owned()]);
    }
    if let Some(level) = &options.log_level {
        arguments.extend([
            "--log-level".to_owned(),
            text_of(Path::new(level))?.to_owned(),
        ]);
    }
    Ok(arguments)
}

/// The unit that runs `program` with `options`.
pub fn render(program: &Path, options: &Install) -> Result<String, Refused> {
    let program = text_of(program)?;
    // systemd takes no quote and no backslash in the program's own path.
    if program.contains(['"', '\'', '\\']) {
        return Err(Refused(format!(
            "systemd cannot run {program}: the path has a quote or a backslash."
        )));
    }
    let arguments: Vec<String> = arguments(options)?
        .iter()
        .map(|text| quoted(text))
        .collect();
    let environment = options.base_dir.join(ENVIRONMENT_FILE);
    Ok(format!(
        "\
# Written by `talia service install`, which writes all of it anew: put lines of
# your own into `systemctl --user edit {UNIT}`.
# `talia service uninstall` removes it.
[Unit]
Description=talia
# After five ends in a quarter of an hour it stays down.
StartLimitIntervalSec=900
StartLimitBurst=5

[Service]
Type=simple
WorkingDirectory=%h
EnvironmentFile=-{environment}
ExecStart=\"{program}\" {arguments}
Restart=always
RestartSec=5
# Another talia has the data folder.
RestartPreventExitStatus={FOLDER_IN_USE}
# The server is asked to stop and ends its agents itself; what is left when it
# has ended is killed.
KillMode=mixed
TimeoutStopSec=90
# An agent that the kernel kills for its memory does not end the server.
OOMPolicy=continue
# The share of the processor when it is short, as other apps have it. Agents in
# groups of their own have a tenth of this. Where the server makes none, they
# are in here, and get no more than one other app.
CPUWeight=100

[Install]
WantedBy=default.target
",
        environment = text_of(&environment)?.replace('%', "%%"),
        program = program.replace('%', "%%"),
        arguments = arguments.join(" "),
    ))
}

fn escaped(value: &str) -> String {
    let value = value.replace('&', "&amp;");
    value.replace('<', "&lt;").replace('>', "&gt;")
}

/// The same for launchd, with what upstream gives it (`cloud/bootService.ts`).
/// The variables of [`ENVIRONMENT_FILE`] and the `PATH` the server reads itself.
pub fn render_plist(program: &Path, options: &Install, home: &Path) -> Result<String, Refused> {
    let mut words = vec![text_of(program)?.to_owned()];
    words.extend(arguments(options)?);
    let words: String = words
        .iter()
        .map(|word| format!("    <string>{}</string>\n", escaped(word)))
        .collect();
    let output = output_file(&options.base_dir);
    let output = escaped(text_of(&output)?);
    let home = escaped(text_of(home)?);
    Ok(format!(
        "\
<?xml version=\"1.0\" encoding=\"UTF-8\"?>
<!DOCTYPE plist PUBLIC \"-//Apple//DTD PLIST 1.0//EN\" \"http://www.apple.com/DTDs/PropertyList-1.0.dtd\">
<!-- Written by `talia service install`, which writes all of it anew.
     `talia service uninstall` removes it. -->
<plist version=\"1.0\">
<dict>
  <key>Label</key> <string>{LABEL}</string>
  <key>ProgramArguments</key>
  <array>
{words}  </array>
  <key>WorkingDirectory</key> <string>{home}</string>
  <key>RunAtLoad</key> <true/>
  <key>KeepAlive</key> <true/>
  <key>ThrottleInterval</key> <integer>5</integer>
  <key>ExitTimeOut</key> <integer>90</integer>
  <key>ProcessType</key> <string>Interactive</string>
  <key>StandardOutPath</key> <string>{output}</string>
  <key>StandardErrorPath</key> <string>{output}</string>
</dict>
</plist>
"
    ))
}

/// The job of [`UPDATER_LABEL`]: once, and again when it was killed.
pub fn render_updater(
    program: &str,
    words: &[&str],
    path: &str,
    output: &Path,
    home: &Path,
) -> Result<String, Refused> {
    let words: String = std::iter::once(&program)
        .chain(words)
        .map(|word| format!("    <string>{}</string>\n", escaped(word)))
        .collect();
    let output = escaped(text_of(output)?);
    let home = escaped(text_of(home)?);
    let path = escaped(text_of(Path::new(path))?);
    Ok(format!(
        "\
<?xml version=\"1.0\" encoding=\"UTF-8\"?>
<!DOCTYPE plist PUBLIC \"-//Apple//DTD PLIST 1.0//EN\" \"http://www.apple.com/DTDs/PropertyList-1.0.dtd\">
<!-- Written by talia for one update of itself. It does nothing afterwards. -->
<plist version=\"1.0\">
<dict>
  <key>Label</key> <string>{UPDATER_LABEL}</string>
  <key>ProgramArguments</key>
  <array>
{words}  </array>
  <key>EnvironmentVariables</key>
  <dict>
    <key>PATH</key> <string>{path}</string>
  </dict>
  <key>WorkingDirectory</key> <string>{home}</string>
  <key>RunAtLoad</key> <true/>
  <key>KeepAlive</key>
  <dict>
    <key>SuccessfulExit</key> <false/>
  </dict>
  <key>ProcessType</key> <string>Interactive</string>
  <key>StandardOutPath</key> <string>{output}</string>
  <key>StandardErrorPath</key> <string>{output}</string>
</dict>
</plist>
"
    ))
}

/// The arguments in a file that [`render_plist`] wrote.
fn words_of_plist(plist: &str) -> Option<Vec<String>> {
    let (_, rest) = plist.split_once("<key>ProgramArguments</key>")?;
    let (list, _) = rest.split_once("</array>")?;
    let words = list.split("<string>").skip(1).map(|word| {
        let (word, _) = word.split_once("</string>")?;
        let word = word.replace("&lt;", "<").replace("&gt;", ">");
        Some(word.replace("&amp;", "&"))
    });
    words.collect()
}

/// The words of a command line that [`quoted`] wrote.
fn words(line: &str) -> Option<Vec<String>> {
    let mut words = Vec::new();
    let mut rest = line.trim();
    while !rest.is_empty() {
        let mut word = String::new();
        let mut characters = rest.strip_prefix('"')?.char_indices();
        let end = loop {
            match characters.next()? {
                (at, '"') => break at,
                (_, '\\') => word.push(characters.next()?.1),
                (_, sign @ ('%' | '$')) => {
                    characters.next().filter(|(_, twice)| *twice == sign)?;
                    word.push(sign);
                }
                (_, character) => word.push(character),
            }
        };
        words.push(word);
        // Past both quotes: `end` counts from behind the first.
        rest = rest.get(end + 2..)?.trim_start();
    }
    Some(words)
}

fn command_of(unit: &str) -> Option<Vec<String>> {
    if unit.starts_with("<?xml") {
        return words_of_plist(unit);
    }
    let line = unit
        .lines()
        .find_map(|line| line.strip_prefix("ExecStart="))?;
    words(line)
}

/// The program that a unit starts.
pub fn program(unit: &str) -> Option<PathBuf> {
    command_of(unit)?.into_iter().next().map(PathBuf::from)
}

/// What a file that [`render`] or [`render_plist`] wrote runs. None for any
/// other.
pub fn read(unit: &str) -> Option<Install> {
    let words = command_of(unit)?;
    let (["serve", "--service"], options) = ({
        let start: Vec<&str> = words.get(1..3)?.iter().map(String::as_str).collect();
        ([*start.first()?, *start.get(1)?], words.get(3..)?)
    }) else {
        return None;
    };
    let (mut base_dir, mut host, mut port) = (None, None, None);
    let (mut static_dir, mut log_level) = (None, None);
    let mut lan = false;
    let (mut serves, mut serve_port) = (false, None);
    let mut options = options.iter();
    while let Some(name) = options.next() {
        if name == "--lan=true" {
            (lan, host) = (true, Some(EVERYWHERE.to_owned()));
            continue;
        }
        if name == "--tailscale-serve=true" {
            serves = true;
            continue;
        }
        let value = options.next()?;
        match name.as_str() {
            "--base-dir" => base_dir = Some(PathBuf::from(value)),
            "--host" => host = Some(value.clone()),
            "--port" => port = value.parse().ok(),
            "--tailscale-serve-port" => serve_port = Some(value.parse().ok()?),
            "--static-dir" => static_dir = Some(PathBuf::from(value)),
            "--log-level" => log_level = Some(value.clone()),
            _ => return None,
        }
    }
    Some(Install {
        base_dir: base_dir?,
        host: host?,
        lan,
        port: port?,
        tailscale_serve: match serves {
            true => Some(serve_port?),
            false => None,
        },
        static_dir,
        log_level,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn options() -> Install {
        Install {
            base_dir: "/home/a/.talia".into(),
            host: "127.0.0.1".to_owned(),
            lan: false,
            port: 4773,
            tailscale_serve: None,
            static_dir: None,
            log_level: None,
        }
    }

    #[test]
    fn a_unit_says_again_what_it_was_written_for() {
        let program = Path::new("/home/a b/50%/talia");
        for options in [
            options(),
            Install {
                host: EVERYWHERE.to_owned(),
                lan: true,
                ..options()
            },
            Install {
                base_dir: "/data/100% \"mine\" $HOME \\ é <&amp;>".into(),
                host: "::1".to_owned(),
                tailscale_serve: Some(8443),
                static_dir: Some("/home/a b/web-redesign".into()),
                log_level: Some("debug".to_owned()),
                ..options()
            },
        ] {
            let unit = render(program, &options).unwrap();
            assert_eq!(read(&unit).as_ref(), Some(&options), "{unit}");
            assert!(unit.contains("ExecStart=\"/home/a b/50%%/talia\" \"serve\""));
            let plist = render_plist(program, &options, Path::new("/home/a")).unwrap();
            assert_eq!(read(&plist).as_ref(), Some(&options), "{plist}");
        }
    }

    #[test]
    fn nothing_adds_a_line_to_the_unit() {
        let mut options = options();
        options.static_dir = Some("/x\nExecStartPre=/bin/evil".into());
        assert!(render(Path::new("/t/talia"), &options).is_err());
        assert!(render(Path::new("/it's/talia"), &self::options()).is_err());
    }

    #[test]
    fn a_unit_of_somebody_else_is_not_read() {
        for line in [
            "",
            "ExecStart=/usr/bin/talia serve",
            "ExecStart=\"/t/talia\" \"serve\" \"--port\" \"1\"",
            "ExecStart=\"/t/talia\" \"serve\" \"--service\" \"--port\"",
        ] {
            assert_eq!(read(line), None, "{line}");
        }
    }

    #[test]
    fn it_has_a_name_of_its_own() {
        let unit = render(Path::new("/t/talia"), &options()).unwrap();
        assert!(!unit.to_lowercase().contains("t3") && !UNIT.contains("t3"));
    }
}
