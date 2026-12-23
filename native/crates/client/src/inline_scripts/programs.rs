//! The programs that are handed scripts, and which of their arguments are one (`INTERPRETERS`,
//! `interpreterArgs` and `programIndex` of `embeddedScripts.ts`).

use super::words::Word;

/// How a flag names a script.
#[derive(Clone, Copy)]
enum Inline {
    /// One of these words.
    Flags(&'static str),
    /// A shell's `-c`, alone or among other letters.
    Shell,
    /// PowerShell's `-Command`, in any spelling.
    PowerShell,
}

/// The short options that may stand before one that takes a value, as in `python -uc`.
#[derive(Clone, Copy)]
enum Bundle {
    Not,
    Of(&'static str),
    Ruby,
    Perl,
}

#[derive(Clone, Copy, PartialEq)]
enum Stdin {
    Always,
    WithoutScriptFile,
    Never,
}

#[derive(Clone, Copy)]
pub(super) struct Interpreter {
    pub language: &'static str,
    inline: Inline,
    /// Flags whose script may be left out.
    optional: &'static str,
    bundle: Bundle,
    /// Options that take the next word.
    values: &'static str,
    /// Options after which the script is in a file.
    files: &'static str,
    /// A script file named `-` is the input.
    stdin_file: bool,
    stdin: Stdin,
    /// The position of the first argument that is a script.
    positional: Option<usize>,
    repeatable: bool,
    subcommand: Option<&'static str>,
}

const PLAIN: Interpreter = Interpreter {
    language: "",
    inline: Inline::Flags(""),
    optional: "",
    bundle: Bundle::Not,
    values: "",
    files: "",
    stdin_file: false,
    stdin: Stdin::WithoutScriptFile,
    positional: None,
    repeatable: false,
    subcommand: None,
};

const SQL: Interpreter = Interpreter {
    language: "sql",
    values: "-d -h -u -U --dbname --host --user --username -separator -newline -nullvalue -init",
    stdin: Stdin::Always,
    repeatable: true,
    ..PLAIN
};

const POWERSHELL: Interpreter = Interpreter {
    language: "powershell",
    inline: Inline::PowerShell,
    stdin: Stdin::Never,
    ..PLAIN
};

/// The program named `name`, if it reads scripts.
fn interpreter(name: &str) -> Option<Interpreter> {
    let python = name.strip_prefix("python").is_some_and(|version| {
        let digits = |part: &str| !part.is_empty() && part.bytes().all(|b| b.is_ascii_digit());
        version.is_empty()
            || match version.split_once('.') {
                Some((major, minor)) => digits(major) && digits(minor),
                None => digits(version),
            }
    });
    if python || matches!(name, "pypy" | "pypy3" | "py") {
        // `-W` and `-X` take a value, so a `c` after them is that value.
        return Some(Interpreter {
            language: "python",
            inline: Inline::Flags("-c"),
            bundle: Bundle::Of("bBdEiIOPqRsStuvx"),
            values: "-W -X --check-hash-based-pycs",
            files: "-m",
            ..PLAIN
        });
    }
    Some(match name {
        "sh" | "bash" | "zsh" | "dash" | "ash" | "ksh" => Interpreter {
            language: "shellscript",
            inline: Inline::Shell,
            values: "-o -O --rcfile --init-file",
            ..PLAIN
        },
        "fish" => Interpreter {
            language: "fish",
            inline: Inline::Flags("-c --command"),
            bundle: Bundle::Of("hilnNPv"),
            values: "-C --init-command -d --debug -D --debug-stack-frames -o --debug-output -p \
                     --profile --profile-startup -f --features",
            ..PLAIN
        },
        "node" => Interpreter {
            language: "javascript",
            inline: Inline::Flags("-e --eval -pe"),
            optional: "-p --print",
            values: "-r --require --import --loader -C --conditions --input-type --env-file \
                     --env-file-if-exists --experimental-loader --title --inspect-port \
                     --dns-result-order --heapsnapshot-signal --icu-data-dir --test-name-pattern \
                     --test-reporter --trace-event-file-pattern --v8-pool-size --disable-warning \
                     --unhandled-rejections --redirect-warnings",
            ..PLAIN
        },
        "bun" => Interpreter {
            language: "typescript",
            inline: Inline::Flags("-e --eval -p --print"),
            values: "-r --preload --require --import -c --config --cwd --env-file --conditions \
                     --port --install --shell --title --fetch-preconnect --max-http-header-size \
                     --dns-result-order --unhandled-rejections --console-depth --user-agent \
                     --elide-lines --cpu-prof-name --cpu-prof-dir --cpu-prof-interval \
                     --heap-prof-name --heap-prof-dir --cron-title --cron-period -d --define -l \
                     --loader --tsconfig-override --main-fields --extension-order --drop \
                     --feature --jsx-factory --jsx-fragment --jsx-import-source --jsx-runtime",
            stdin: Stdin::Never,
            ..PLAIN
        },
        "deno" => Interpreter {
            language: "typescript",
            values: "-c --config --import-map --ext",
            stdin: Stdin::Never,
            subcommand: Some("eval"),
            ..PLAIN
        },
        // `-r`, `-I`, `-C` and `-E` take a value, so an `e` after them is that value.
        "ruby" => Interpreter {
            language: "ruby",
            inline: Inline::Flags("-e"),
            bundle: Bundle::Ruby,
            values: "-r -I -C -E --encoding --external-encoding --internal-encoding --enable \
                     --disable",
            repeatable: true,
            ..PLAIN
        },
        "perl" => Interpreter {
            language: "perl",
            inline: Inline::Flags("-e -E"),
            bundle: Bundle::Perl,
            values: "-I",
            repeatable: true,
            ..PLAIN
        },
        "osascript" => Interpreter {
            language: "applescript",
            inline: Inline::Flags("-e"),
            values: "-l -s",
            repeatable: true,
            ..PLAIN
        },
        "pwsh" | "powershell" => POWERSHELL,
        "psql" => Interpreter {
            inline: Inline::Flags("-c --command"),
            bundle: Bundle::Of("aAbeEHlnqsStwWxXz01"),
            files: "-f --file",
            stdin_file: true,
            ..SQL
        },
        "mysql" | "mariadb" => Interpreter {
            inline: Inline::Flags("-e --execute"),
            bundle: Bundle::Of("AbBcCEfGHinNoqrstUvVwWX"),
            ..SQL
        },
        "sqlite3" => Interpreter {
            inline: Inline::Flags("-cmd"),
            positional: Some(1),
            ..SQL
        },
        "duckdb" => Interpreter {
            inline: Inline::Flags("-c -cmd -s"),
            files: "-f",
            positional: Some(1),
            ..SQL
        },
        _ => return None,
    })
}

/// The program a command runs, as `interpreter` knows it, and the words after it.
pub(super) fn called<'a>(source: &str, words: &'a [Word]) -> Option<(String, &'a [Word])> {
    let mut at = 0;
    // What the shell reads itself.
    while words.get(at).is_some_and(|word| {
        let reserved = [
            "then", "do", "else", "elif", "if", "while", "until", "!", "{", "time",
        ];
        assigns(word.value()) || reserved.contains(&word.value())
    }) {
        at += 1;
    }
    loop {
        let name = program(source, words.get(at)?);
        let Some(takes) = wrapper(&name) else {
            return Some((name, &words[at + 1..]));
        };
        let timeout = name == "timeout" || name == "gtimeout";
        at += 1;
        let mut ended = false;
        while let Some(word) = words.get(at) {
            let value = word.value();
            let option = !ended && value.starts_with('-');
            ended |= option && value == "--";
            if !option && !assigns(value) {
                break;
            }
            // `-vk 5`, `-iu NAME`, `-nu someone`.
            let last = |before: &str, ends: &str| {
                value.strip_prefix('-').is_some_and(|letters| {
                    let mut letters = letters.chars();
                    letters.next_back().is_some_and(|c| ends.contains(c))
                        && letters.all(|c| before.contains(c))
                })
            };
            let next = option
                && (has(takes, value)
                    || timeout && last("fpv", "ks")
                    || name == "env" && !value[1..].starts_with(['a', 'u', 'C']) && {
                        last("i0v", "auC")
                    }
                    || name == "sudo" && value.len() > 2 && {
                        last("ABEHKNPSVbiklnsv", "ugCDprtTR")
                    });
            at += if next { 2 } else { 1 };
        }
        if timeout {
            // How long.
            at += 1;
        }
    }
}

fn has(list: &str, word: &str) -> bool {
    list.split_whitespace().any(|one| one == word)
}

fn program(source: &str, word: &Word) -> String {
    // Bash reads an unquoted `C:\Python312\python.exe` as escapes; Windows meant a path.
    let written = &source[word.written.clone()];
    let path = if written.contains('\\') {
        let start = written.strip_prefix(['"', '\'']).unwrap_or(written);
        start.strip_suffix(['"', '\'']).unwrap_or(start)
    } else {
        word.value()
    };
    let name = path.rsplit(['/', '\\']).next().unwrap_or_default();
    let name = name.to_ascii_lowercase();
    name.strip_suffix(".exe").unwrap_or(&name).to_owned()
}

/// The options of a program that runs another, which take the next word.
fn wrapper(name: &str) -> Option<&'static str> {
    Some(match name {
        "env" => "-a --argv0 -u --unset -C --chdir",
        "sudo" => {
            "-u --user -g --group -C --close-from -D --chdir -p --prompt -h --host -r --role \
             -t --type -T --command-timeout -R --chroot"
        }
        "nice" => "-n --adjustment",
        "nohup" | "command" | "builtin" => "",
        "exec" => "-a",
        "timeout" | "gtimeout" => "-k --kill-after -s --signal",
        "arch" => "-arch -d -e",
        _ => return None,
    })
}

fn assigns(word: &str) -> bool {
    word.split_once('=').is_some_and(|(name, _)| {
        !name.is_empty()
            && !name.starts_with(|c: char| c.is_ascii_digit())
            && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
    })
}

/// The program named `name` as these arguments use it.
pub(super) fn for_arguments(name: &str, args: &[Word]) -> Option<Interpreter> {
    let found = interpreter(name)?;
    Some(if name == "osascript" && javascript(args) {
        Interpreter {
            language: "javascript",
            ..found
        }
    } else {
        found
    })
}

/// `osascript -l JavaScript`; the last `-l` wins, and the name is case-sensitive.
fn javascript(args: &[Word]) -> bool {
    let mut language = "AppleScript";
    let mut at = 0;
    while let Some(word) = args.get(at) {
        at += 1;
        let value = word.value();
        if value == "-l" {
            language = args.get(at).map_or(language, Word::value);
            at += 1;
        } else if let Some(attached) = value.strip_prefix("-l") {
            language = attached;
        } else if value == "-e" || value == "-s" {
            at += 1;
        } else if !value.starts_with('-') || value == "-" || value == "--" {
            break;
        }
    }
    language == "JavaScript"
}

/// The script arguments: the word, and the byte of its value where the script begins.
#[derive(Default)]
struct Scan<'a> {
    scripts: Vec<(&'a Word, usize)>,
    from_file: bool,
    stdin: bool,
}

/// The script arguments of a program, and whether it reads a script from its input.
pub(super) fn arguments<'a>(
    interpreter: &Interpreter,
    program: &str,
    args: &'a [Word],
) -> (Vec<(&'a Word, usize)>, bool) {
    let found = scan(interpreter, program, args);
    let input = interpreter.stdin != Stdin::Never
        && (found.stdin || found.scripts.is_empty() && !found.from_file);
    (found.scripts, input)
}

fn scan<'a>(interpreter: &Interpreter, program: &str, args: &'a [Word]) -> Scan<'a> {
    let shell = matches!(interpreter.inline, Inline::Shell);
    let mut found = Scan::default();
    let mut positionals: Vec<&Word> = Vec::new();
    let mut ended = false;
    let mut inline = false;
    let mut at = 0;
    while let Some(arg) = args.get(at) {
        at += 1;
        let flag = match interpreter.inline {
            // PowerShell matches parameters whatever their case.
            Inline::PowerShell => arg.value().to_ascii_lowercase(),
            _ => arg.value().to_owned(),
        };
        let flag = flag.as_str();
        if !ended && (flag == "--" || inline && flag == "-") {
            ended = true;
            continue;
        }
        if !ended && (flag.starts_with('-') || shell && flag.starts_with('+')) && flag != "-" {
            if shell {
                // bash, dash and sh accept `--long` options only before `-c` or `-s`.
                if (inline || found.stdin)
                    && flag.starts_with("--")
                    && matches!(program, "bash" | "dash" | "sh")
                {
                    found.from_file = true;
                    return found;
                }
                // zsh and ksh attach `-o` names (`-oshwordsplit`).
                let options = match flag.split_once('o') {
                    Some((before, _)) if matches!(program, "zsh" | "ksh") => before,
                    _ => flag,
                };
                inline |= bundle(options, program == "zsh", 'c');
                // `-s` reads the script from the input even with operands.
                if bundle(options, true, 's') {
                    found.stdin = options.starts_with('-');
                }
                at += shell_values(interpreter, program, flag);
                // zsh's `-b` ends option processing after this bundle.
                ended |= program == "zsh" && bundle(options, true, 'b');
                continue;
            }
            let (name, value) = parted(interpreter.bundle, flag);
            let name = name.as_str();
            let file = match interpreter.inline {
                Inline::PowerShell => {
                    matches!(parameter(name), Some("file" | "encodedcommand"))
                }
                _ => has(interpreter.files, name),
            };
            if file {
                if !interpreter.repeatable {
                    found.from_file = true;
                    return found;
                }
                let path = match value {
                    Some(start) => Some(&arg.value()[start..]),
                    None => args.get(at).map(Word::value),
                };
                let Some(path) = path else {
                    found.from_file = true;
                    return found;
                };
                found.stdin |= interpreter.stdin_file && path == "-";
                // SQL shells run `-f` files and `-c` statements alike, in order.
                found.from_file = true;
                at += usize::from(value.is_none());
                continue;
            }
            let optional = has(interpreter.optional, name);
            let script = match interpreter.inline {
                Inline::Flags(flags) => has(flags, name),
                Inline::PowerShell => parameter(name) == Some("command"),
                Inline::Shell => false,
            };
            if optional || script {
                let next = args.get(at);
                if optional
                    && value.is_none()
                    && next.is_none_or(|next| next.value().starts_with('-'))
                {
                    continue;
                }
                if let Some(start) = value {
                    found.scripts.push((arg, start));
                } else if let Some(next) = next {
                    found.scripts.push((next, 0));
                } else {
                    found.from_file = true;
                    return found;
                }
                if !interpreter.repeatable {
                    return found;
                }
                at += usize::from(value.is_none());
                continue;
            }
            let takes = match interpreter.inline {
                Inline::PowerShell => parameter(name).is_some_and(|name| has(TAKES, name)),
                _ => has(interpreter.values, name),
            };
            at += usize::from(value.is_none() && takes);
            continue;
        }
        if inline {
            return Scan {
                scripts: vec![(arg, 0)],
                ..Scan::default()
            };
        }
        positionals.push(arg);
        if interpreter.stdin != Stdin::Always && interpreter.subcommand.is_none() {
            break;
        }
    }
    if inline {
        found.from_file = true;
        return found;
    }
    if let Some(subcommand) = interpreter.subcommand {
        if positionals.first().map(|word| word.value()) != Some(subcommand) {
            found.from_file = true;
            return found;
        }
        return Scan {
            scripts: positionals
                .get(1)
                .map(|word| (*word, 0))
                .into_iter()
                .collect(),
            ..Scan::default()
        };
    }
    if let Some(first) = interpreter.positional {
        (found.scripts).extend(positionals.iter().skip(first).map(|word| (*word, 0)));
    }
    // SQL shells take databases as arguments, not script files.
    if interpreter.stdin != Stdin::Always && !found.stdin {
        found.from_file = positionals.first().is_some_and(|word| word.value() != "-");
    }
    found
}

/// A flag's name, and where in the flag a value that stands against it begins.
fn parted(bundled: Bundle, flag: &str) -> (String, Option<usize>) {
    if flag.starts_with("--") {
        return match flag.split_once('=') {
            Some((name, _)) => (name.to_owned(), Some(name.len() + 1)),
            None => (flag.to_owned(), None),
        };
    }
    let letters = &flag.as_bytes()[1..];
    let digits = |from: usize| {
        (letters.get(from..).unwrap_or_default().iter().take(3))
            .take_while(|byte| (b'0'..=b'7').contains(byte))
            .count()
    };
    let mut at = 0;
    while let Some(&letter) = letters.get(at) {
        let next = letters.get(at + 1);
        at += match (bundled, letter) {
            (Bundle::Of(of), _) if of.as_bytes().contains(&letter) => 1,
            (Bundle::Ruby, b'0') | (Bundle::Perl, b'0') => 1 + digits(at + 1),
            (Bundle::Ruby, b'W') => {
                1 + usize::from(next.is_some_and(|b| (b'0'..=b'7').contains(b)))
            }
            (Bundle::Ruby, b'K') => {
                1 + usize::from(next.is_some_and(|b| (b' '..=b'~').contains(b)))
            }
            (Bundle::Perl, b'l') => {
                let zero = usize::from(next == Some(&b'0'));
                1 + zero + digits(at + 1 + zero)
            }
            (Bundle::Ruby, _) if b"acdlnpsSUvwy".contains(&letter) => 1,
            (Bundle::Perl, _) if b"acdfgnpsStTuUwWX".contains(&letter) => 1,
            _ => break,
        };
    }
    let at = 1 + at;
    match flag[at..].chars().next() {
        Some(letter) if !matches!(bundled, Bundle::Not) => {
            let after = at + letter.len_utf8();
            (format!("-{letter}"), (after < flag.len()).then_some(after))
        }
        _ => (flag.to_owned(), None),
    }
}

/// Whether `flag` is a bundle of short options with `letter` in it.
fn bundle(flag: &str, plus: bool, letter: char) -> bool {
    let letters = flag
        .strip_prefix('-')
        .or_else(|| flag.strip_prefix('+').filter(|_| plus));
    letters.is_some_and(|letters| {
        letters.contains(letter) && letters.chars().all(|c| c.is_ascii_alphabetic())
    })
}

/// How many following words a shell option takes as values.
fn shell_values(shell: &Interpreter, program: &str, flag: &str) -> usize {
    if flag.starts_with("--") {
        // zsh reads the emulation mode from the word after `--emulate`.
        return usize::from(match program {
            "zsh" => flag == "--emulate",
            "bash" | "sh" => has(shell.values, flag),
            _ => false,
        });
    }
    let letters = &flag[1..];
    if !letters.chars().all(|c| c.is_ascii_alphabetic()) {
        0
    } else if matches!(program, "zsh" | "ksh") {
        usize::from(letters.find('o').is_some_and(|at| at + 1 == letters.len()))
    } else {
        letters.matches(['o', 'O']).count()
    }
}

/// The PowerShell parameters that take a value.
const TAKES: &str = "configurationfile configurationname custompipename executionpolicy \
                     inputformat outputformat settingsfile version windowstyle workingdirectory";

/// The full name of a PowerShell parameter, as `commandLabel.ts` has them: any beginning at least
/// as long as the shortest that is not another's, and a few other names.
fn parameter(token: &str) -> Option<&'static str> {
    let key = token.strip_prefix('-')?.to_ascii_lowercase();
    [
        "command c",
        "configurationname config",
        "configurationfile configurationfile",
        "custompipename custompipename",
        "encodedcommand e ec",
        "executionpolicy ex ep",
        "file f",
        "inputformat inp if",
        "mta mta",
        "nologo nol",
        "noninteractive noni",
        "noprofile nop",
        "outputformat o of",
        "settingsfile settingsfile settings",
        "sta sta",
        "version v",
        "windowstyle w",
        "workingdirectory wo wd",
    ]
    .into_iter()
    .find_map(|line| {
        let mut words = line.split(' ');
        let name = words.next()?;
        let shortest = words.next()?;
        let other = key == shortest || words.any(|alias| alias == key);
        (other || key.len() >= shortest.len() && name.starts_with(&key)).then_some(name)
    })
}
