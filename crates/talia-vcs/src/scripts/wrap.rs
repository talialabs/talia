//! What is typed into a shell to run a project's script and to learn how it
//! ended (`wrapCommandForCompletion` in `ProjectSetupScriptRunner.ts`).

/// How a shell reads a command.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Dialect {
    Posix,
    Fish,
    Nushell,
    PowerShell,
}

impl Dialect {
    /// `None` for `cmd.exe`, which cannot tell how a script ended.
    pub fn of(shell: &str) -> Option<Self> {
        let name = shell.rsplit(['/', '\\']).next().unwrap_or(shell);
        let name = name.to_lowercase();
        match name.strip_suffix(".exe").unwrap_or(&name) {
            "cmd" => None,
            "fish" => Some(Self::Fish),
            "nu" => Some(Self::Nushell),
            "pwsh" | "pwsh-preview" | "powershell" => Some(Self::PowerShell),
            _ => Some(Self::Posix),
        }
    }
}

/// A terminal that no line editor reads yet cuts longer lines on Linux.
const MAX_LINE_BYTES: usize = 1_023;
const APPEND: &str = r#"__t3_command="$__t3_command""#;

fn encode_posix(c: char, out: &mut String) {
    match c {
        '\'' => out.push_str(r"'\''"),
        '\\' | '\0'..='\x1f' | '\x7f' => {
            out.push_str(&format!("\\0{:03o}", u32::from(c)));
        }
        c => out.push(c),
    }
}

/// Line editors run each line they get by itself, so every line is a whole
/// command.
fn posix(command: &str, sentinel: &str) -> String {
    let normalized = command.replace("\r\n", "\n");
    // The `_` keeps newlines at the end; the subshell contains exits and syntax
    // errors.
    let evaluate = |payload: &str| {
        format!(
            r#"( __t3_command=$(printf '%b_' {payload}); eval "${{__t3_command%_}}" ); printf '\n{sentinel}%s\n' "$?""#
        )
    };
    let mut encoded = String::new();
    normalized
        .chars()
        .for_each(|c| encode_posix(c, &mut encoded));
    let inline = evaluate(&format!("'{encoded}'"));
    // A space before it and the Enter after it.
    if inline.len() + 2 <= MAX_LINE_BYTES {
        return inline;
    }
    let max_chunk = MAX_LINE_BYTES - (APPEND.len() + "''".len() + 2);
    let mut lines = Vec::new();
    let mut prefix = "__t3_command=";
    let mut chunk = String::new();
    for c in normalized.chars() {
        let mut encoded = String::new();
        encode_posix(c, &mut encoded);
        if chunk.len() + encoded.len() > max_chunk {
            lines.push(format!("{prefix}'{chunk}'"));
            prefix = APPEND;
            chunk.clear();
        }
        chunk.push_str(&encoded);
    }
    lines.push(format!("{prefix}'{chunk}'"));
    lines.push(format!(
        "{}; unset __t3_command",
        evaluate(r#""$__t3_command""#)
    ));
    // The space keeps each line out of the shell's history.
    lines.join("\r ")
}

fn powershell(body: &str, sentinel: &str) -> String {
    // PowerShell also takes typographic apostrophes for single quotes.
    let mut script = String::new();
    for c in format!("\r{body}\r").chars() {
        script.push(c);
        if matches!(c, '\'' | '\u{2018}'..='\u{201b}') {
            script.push(c);
        }
    }
    [
        &format!("$global:LASTEXITCODE = $null; $global:__t3ok = $null; $__t3s = '{script}'"),
        // Parsed when it runs: a syntax error would otherwise lose the sentinel.
        "try { $__t3a = [scriptblock]::Create($__t3s).Ast; $__t3e = @($__t3a.EndBlock, $__t3a.ProcessBlock, $__t3a.BeginBlock) | Where-Object { $_ } | Select-Object -First 1; if ($__t3e) { $__t3s = $__t3s.Insert($__t3e.Extent.EndOffset - [int](-not $__t3e.Unnamed), [char]13 + '$global:__t3ok = $?' + [char]13) }; & ([scriptblock]::Create($__t3s)); $__t3c = if ($LASTEXITCODE) { $LASTEXITCODE } elseif ($false -eq $__t3ok) { 1 } else { 0 } } catch { $_ | Out-Host; $__t3c = 1 }",
        &format!("Write-Host \"{sentinel}$__t3c\""),
    ]
    .join("; ")
}

fn nushell(command: &str, sentinel: &str) -> String {
    let mut escaped = String::new();
    for c in command.chars() {
        match c {
            '"' | '\\' => escaped.extend(['\\', c]),
            '\0'..='\x1f' => escaped.push_str(&format!("\\u{{{:x}}}", u32::from(c))),
            c => escaped.push(c),
        }
    }
    [
        "$env.LAST_EXIT_CODE = 0",
        "let __t3f = try { mktemp --tmpdir-path $env.T3CODE_WORKTREE_PATH --suffix .nu .t3-setup-XXXXXXXX } catch {|e| print -e $e.msg; null }",
        &format!(
            r#"if $__t3f == null {{ $env.LAST_EXIT_CODE = 1 }} else {{ try {{ [$"rm --permanent ($__t3f | to nuon)" "{escaped}"] | str join (char newline) | save --force --raw $__t3f; ^$nu.current-exe --login --commands $"cd $env.T3CODE_WORKTREE_PATH; source ($__t3f | to nuon)" }} catch {{|e| if $e != null and $e.exit_code? == null {{ print -e $e.msg }}; if $env.LAST_EXIT_CODE == 0 {{ $env.LAST_EXIT_CODE = 1 }} }} }}"#
        ),
        "let __t3c = $env.LAST_EXIT_CODE",
        "try { if $__t3f != null and ($__t3f | path exists) { rm --permanent $__t3f } } catch {|e| print -e $e.msg }",
        &format!(r#"print $"\n{sentinel}($__t3c)""#),
    ]
    .join("; ")
}

/// Newlines as Enter sends them.
fn as_typed(command: &str) -> String {
    command.replace("\r\n", "\r").replace('\n', "\r")
}

/// The script, and after it a line of `sentinel` and the exit code.
pub(super) fn wrapped(command: &str, dialect: Dialect, sentinel: &str) -> String {
    match dialect {
        Dialect::Posix => posix(command, sentinel),
        Dialect::Fish => format!(
            r"begin{enter}{body}{enter}end; printf '\n{sentinel}%s\n' $status",
            enter = '\r',
            body = as_typed(command),
        ),
        Dialect::Nushell => nushell(command, sentinel),
        Dialect::PowerShell => powershell(&as_typed(command), sentinel),
    }
}

/// `projectScriptTerminalInput`. The space keeps it out of most histories.
pub(super) fn typed(command: &str) -> String {
    format!(" {}\r", as_typed(command))
}

/// The same as one paste for a line editor that is reading, so that its plugins
/// do not change what is typed.
pub(super) fn pasted(command: &str) -> String {
    format!("\x1b[200~ {}\x1b[201~\r", command.replace('\r', "\n"))
}
