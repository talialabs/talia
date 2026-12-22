//! Node's file system errors, which reach the client as the `cause` of an
//! upstream error, and `realpath` as upstream calls it.

use std::io;
use std::path::Path;

use rustix::io::Errno;
use serde_json::{Map, Value};

use crate::node_path;

/// `Schema.Defect` of an `Error`.
pub(crate) fn defect(name: &str, message: &str, cause: Option<Value>) -> Value {
    let mut fields = Map::new();
    fields.insert("name".to_owned(), name.into());
    fields.insert("message".to_owned(), message.into());
    if let Some(cause) = cause {
        fields.insert("cause".to_owned(), cause);
    }
    Value::Object(fields)
}

/// libuv's name and text for an error number.
fn describe(error: &io::Error) -> (&'static str, &'static str) {
    let Some(errno) = Errno::from_io_error(error) else {
        return ("UNKNOWN", "unknown error");
    };
    match errno {
        Errno::NOENT => ("ENOENT", "no such file or directory"),
        Errno::NOTDIR => ("ENOTDIR", "not a directory"),
        Errno::LOOP => ("ELOOP", "too many symbolic links encountered"),
        Errno::ACCESS => ("EACCES", "permission denied"),
        Errno::PERM => ("EPERM", "operation not permitted"),
        Errno::NAMETOOLONG => ("ENAMETOOLONG", "name too long"),
        Errno::ISDIR => ("EISDIR", "illegal operation on a directory"),
        Errno::EXIST => ("EEXIST", "file already exists"),
        Errno::NOSPC => ("ENOSPC", "no space left on device"),
        Errno::ROFS => ("EROFS", "read-only file system"),
        Errno::NXIO => ("ENXIO", "no such device or address"),
        Errno::NODEV => ("ENODEV", "no such device"),
        Errno::BUSY => ("EBUSY", "resource busy or locked"),
        Errno::IO => ("EIO", "i/o error"),
        Errno::MFILE => ("EMFILE", "too many open files"),
        Errno::NFILE => ("ENFILE", "file table overflow"),
        Errno::INVAL => ("EINVAL", "invalid argument"),
        Errno::TXTBSY => ("ETXTBSY", "text file is busy"),
        Errno::NOMEM => ("ENOMEM", "not enough memory"),
        _ => ("UNKNOWN", "unknown error"),
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct NodeError {
    pub code: &'static str,
    description: &'static str,
    syscall: &'static str,
    path: String,
}

impl NodeError {
    pub(crate) fn new(error: &io::Error, syscall: &'static str, path: &str) -> Self {
        let (code, description) = describe(error);
        Self {
            code,
            description,
            syscall,
            path: path.to_owned(),
        }
    }

    pub(crate) fn is_missing(&self) -> bool {
        self.code == "ENOENT"
    }

    pub(crate) fn message(&self) -> String {
        format!(
            "{}: {}, {} '{}'",
            self.code, self.description, self.syscall, self.path
        )
    }

    pub(crate) fn defect(&self) -> Value {
        defect("Error", &self.message(), None)
    }

    /// The category Effect's `PlatformError` gives the code.
    pub(crate) fn platform_reason(&self) -> &'static str {
        match self.code {
            "ENOENT" => "NotFound",
            "EACCES" | "EPERM" => "PermissionDenied",
            "EEXIST" => "AlreadyExists",
            "EISDIR" | "ENOTDIR" | "ELOOP" => "BadResource",
            "EBUSY" => "Busy",
            _ => "Unknown",
        }
    }
}

pub(crate) fn lossy(path: &Path) -> String {
    path.to_string_lossy().into_owned()
}

/// Node's native `fs.promises.realpath` of an absolute path.
pub(crate) fn native_realpath(path: &str) -> Result<String, NodeError> {
    std::fs::canonicalize(path)
        .map(|real| lossy(&real))
        .map_err(|error| NodeError::new(&error, "realpath", path))
}

/// `realpathWithFallback`: the native one, and Node's own walk when the
/// failure is something other than a missing entry.
pub(crate) fn realpath(path: &str) -> Result<String, NodeError> {
    match native_realpath(path) {
        Err(error) if !matches!(error.code, "ENOENT" | "ENOTDIR") => walk_realpath(path),
        other => other,
    }
}

/// `fs.realpath` as Node writes it in JavaScript: a walk from the root, whose
/// errors name the call that failed.
pub(crate) fn walk_realpath(path: &str) -> Result<String, NodeError> {
    let mut rest = node_path::resolve("/", path);
    // `stat` of a link fails on a loop, so the walk ends; the bound only holds
    // a folder that is being changed under it.
    for _ in 0..64 {
        let mut at = String::from("/");
        let parts: Vec<&str> = rest.split('/').filter(|part| !part.is_empty()).collect();
        let mut followed = None;
        for (index, part) in parts.iter().enumerate() {
            let previous = at.clone();
            at = node_path::join(&previous, part);
            let found = std::fs::symlink_metadata(&at)
                .map_err(|error| NodeError::new(&error, "lstat", &at))?;
            if !found.is_symlink() {
                continue;
            }
            std::fs::metadata(&at).map_err(|error| NodeError::new(&error, "stat", &at))?;
            let target =
                std::fs::read_link(&at).map_err(|error| NodeError::new(&error, "readlink", &at))?;
            let target = node_path::resolve(&previous, &lossy(&target));
            followed = Some(node_path::resolve(&target, &parts[index + 1..].join("/")));
            break;
        }
        match followed {
            Some(next) => rest = next,
            None => return Ok(at),
        }
    }
    Err(NodeError::new(
        &io::Error::from_raw_os_error(Errno::LOOP.raw_os_error()),
        "stat",
        path,
    ))
}
