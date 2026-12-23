//! The process one document is read in (`__document-text`), as upstream reads
//! in a child of its own: what a hostile file does to it ends it and not the
//! server. It takes the document on standard input and writes the text, or why
//! there is none, on standard output.

use std::ffi::OsString;
use std::io::{self, Read, Write};
use std::os::fd::RawFd;
use std::process::ExitCode;

use rustix::process::{Resource, Rlimit, getrlimit, setrlimit};

use crate::{Cancel, Format, MAX_INPUT, extract};

/// The first argument with which the program reads one document; the second
/// is the file's extension.
pub const COMMAND: &str = "__document-text";

/// The exit status of a document that is not read again, upstream's too.
pub(crate) const REFUSED: u8 = 2;
/// The exit status of a failure that says nothing about the document.
const FAILED: u8 = 1;
/// What the child may map beyond what it has mapped when it starts, which
/// differs from build to build. The most a made-up large document took was
/// 302 MiB, a workbook of 60,000 cells and 90,000 strings, and a Word document
/// at the node and attribute limits 241 MiB: this is two and a half times
/// that, and what two hostile files can take of the machine at once stays
/// under 2 GiB.
#[cfg(target_os = "linux")]
const MEMORY: u64 = 768 * 1024 * 1024;
/// Processor time in seconds, for a child whose server is gone.
const PROCESSOR_SECONDS: u64 = 30;

/// Reads the document on standard input. What `talia` runs for [`COMMAND`].
#[must_use]
pub fn run(mut args: impl Iterator<Item = OsString>) -> ExitCode {
    let extension = args.next().and_then(|word| word.into_string().ok());
    let extension = extension.unwrap_or_default();
    ExitCode::from(read(
        &extension,
        io::stdin().lock(),
        io::stdout().lock(),
        None,
    ))
}

/// What [`run`] does, on other streams: `keep` is the descriptor of `output`
/// if it is not one of the usual three. It closes every other descriptor and
/// limits the whole process for good, so only a process of its own may call it.
pub fn read(extension: &str, input: impl Read, output: impl Write, keep: Option<RawFd>) -> u8 {
    close_others(keep);
    // Nothing of the file is read without the limits.
    if confine().is_err() {
        return FAILED;
    }
    serve(extension, input, output)
}

fn serve(extension: &str, input: impl Read, mut output: impl Write) -> u8 {
    let mut data = Vec::new();
    // The size may have changed since the server looked at it.
    if input.take(MAX_INPUT + 1).read_to_end(&mut data).is_err() {
        return FAILED;
    }
    let text = match Format::of(extension) {
        Some(format) => extract(&data, format, &Cancel::default()).map_err(|why| why.to_string()),
        None => Err("Unsupported document".to_owned()),
    };
    let (status, said) = match text {
        Ok(text) => (0, text),
        Err(reason) => (REFUSED, reason),
    };
    match output
        .write_all(said.as_bytes())
        .and_then(|()| output.flush())
    {
        Ok(()) => status,
        Err(_) => FAILED,
    }
}

/// Closes what the server, or whoever started it, left open. Its own are all
/// closed by the system when a program is started.
fn close_others(keep: Option<RawFd>) {
    let Ok(listed) = std::fs::read_dir("/dev/fd") else {
        return;
    };
    // Read to its end first: the listing is a descriptor itself.
    let open: Vec<RawFd> = listed
        .filter_map(|entry| entry.ok()?.file_name().to_str()?.parse().ok())
        .collect();
    for descriptor in open {
        if descriptor > 2 && Some(descriptor) != keep {
            let _ = nix::unistd::close(descriptor);
        }
    }
}

/// Limits this process: what it may allocate, its processor time, and no core
/// dump, which would hold the document.
///
/// # Errors
///
/// The system did not take a limit.
pub fn confine() -> io::Result<()> {
    lower(Resource::Core, 0)?;
    lower(Resource::Cpu, PROCESSOR_SECONDS)?;
    // macOS takes a limit on the address space and does not hold to it, so
    // there only the time and the parsers' own limits bound a document.
    #[cfg(target_os = "linux")]
    {
        lower(Resource::As, mapped()?.saturating_add(MEMORY))?;
        // A core handler behind a pipe does not ask for the limit.
        rustix::process::set_dumpable_behavior(rustix::process::DumpableBehavior::NotDumpable)?;
    }
    Ok(())
}

/// Sets a limit to `most`, or leaves it lower, so that it cannot be raised.
fn lower(resource: Resource, most: u64) -> io::Result<()> {
    let before = getrlimit(resource);
    let most = [before.current, before.maximum]
        .into_iter()
        .flatten()
        .fold(most, u64::min);
    let limit = Rlimit {
        current: Some(most),
        maximum: Some(most),
    };
    Ok(setrlimit(resource, limit)?)
}

/// The address space of this process, in bytes.
#[cfg(target_os = "linux")]
fn mapped() -> io::Result<u64> {
    let status = std::fs::read_to_string("/proc/self/status")?;
    status
        .lines()
        .find_map(|line| line.strip_prefix("VmSize:"))
        .and_then(|rest| rest.trim().strip_suffix("kB"))
        .and_then(|kilobytes| kilobytes.trim().parse::<u64>().ok())
        .map(|kilobytes| kilobytes.saturating_mul(1024))
        .ok_or_else(|| io::Error::other("the size of this process is not known"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn said(extension: &str, data: &[u8]) -> (u8, String) {
        let mut output = Vec::new();
        let status = serve(extension, data, &mut output);
        (status, String::from_utf8_lossy(&output).into_owned())
    }

    #[test]
    fn the_answer_is_the_text_or_the_reason_there_is_none() {
        assert_eq!(said("rtf", b"{\\rtf1 Hello}"), (0, "Hello".to_owned()));
        assert_eq!(
            said("rtf", b"{\\rtf1 }"),
            (REFUSED, "No text extracted".to_owned())
        );
        assert_eq!(said("docx", b"not an archive").0, REFUSED);
        assert_eq!(
            said("exe", b"MZ"),
            (REFUSED, "Unsupported document".to_owned())
        );
    }
}
