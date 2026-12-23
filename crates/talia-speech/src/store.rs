//! SECURITY: the model files on this machine (`SpeechModelStore.ts`), under
//! `<state>/speech/models`. A file is used only once its SHA-256 matched. A
//! linked model is a link to a file elsewhere, which is never written to or
//! removed: removing takes this server's link away.

use std::collections::HashMap;
use std::io;
use std::os::unix::fs::MetadataExt as _;
use std::path::{Component, Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::UNIX_EPOCH;

use talia_prims::UuidSource;

use crate::fetch::{self, Digest, FetchError, Fetcher, Progress, Remote};

/// How far below the path given a link looks, and how much it looks at.
const LINK_DEPTH: u8 = 5;
const LINK_ENTRIES: usize = 5_000;

/// A file the store may hold.
#[derive(Clone, Debug)]
pub(crate) struct ModelFile {
    /// The repository on Hugging Face.
    pub id: String,
    /// The path in the repository.
    pub filename: String,
    pub revision: String,
    pub size: u64,
    pub sha256: String,
    /// Where it comes from, when not from the repository.
    pub url: Option<String>,
    /// Files an earlier catalog installed under this name, by size and digest;
    /// they stay usable.
    pub superseded: Vec<(u64, String)>,
}

impl ModelFile {
    /// The digest of the version that has `size` bytes, if there is one.
    fn version(&self, size: u64) -> Option<&str> {
        let current = (size == self.size).then_some(self.sha256.as_str());
        current.or_else(|| {
            let old = self.superseded.iter().find(|(old, _)| *old == size);
            old.map(|(_, sha256)| sha256.as_str())
        })
    }

    fn name(&self) -> &std::ffi::OsStr {
        Path::new(&self.filename).file_name().unwrap_or_default()
    }

    fn remote(&self) -> Remote {
        let url = self.url.clone().unwrap_or_else(|| {
            format!(
                "https://huggingface.co/{}/resolve/{}/{}",
                self.id, self.revision, self.filename
            )
        });
        Remote {
            url,
            size: self.size,
            digest: Digest::Sha256(self.sha256.clone()),
        }
    }
}

/// Files whose digest failed, by what they were then, so that they are not
/// called ready again.
pub(crate) type Corrupt = Arc<Mutex<HashMap<PathBuf, String>>>;

#[derive(Clone)]
pub(crate) struct Store {
    directory: PathBuf,
    /// Where other programs keep these same files.
    home: PathBuf,
    corrupt: Corrupt,
    ids: Arc<dyn UuidSource>,
}

fn beside(path: &Path, suffix: &str) -> PathBuf {
    let mut path = path.as_os_str().to_owned();
    path.push(suffix);
    PathBuf::from(path)
}

/// Removes a file or a link, not what a link points at.
fn remove_file(path: &Path) -> io::Result<()> {
    match std::fs::remove_file(path) {
        Err(error) if error.kind() != io::ErrorKind::NotFound => Err(error),
        _ => Ok(()),
    }
}

fn write_private(path: &Path, text: &[u8]) -> io::Result<()> {
    use std::io::Write as _;
    use std::os::unix::fs::OpenOptionsExt as _;
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create(true).truncate(true).mode(0o600);
    options.open(path)?.write_all(text)
}

/// `path.resolve` on `~` and relative paths: absolute, with `.` and `..` taken
/// out as text.
fn resolve(input: &str, home: &Path) -> Option<PathBuf> {
    let expanded = match input.strip_prefix("~/") {
        Some(rest) => home.join(rest),
        None if input == "~" => home.to_owned(),
        None => PathBuf::from(input),
    };
    let absolute = std::path::absolute(expanded).ok()?;
    let mut resolved = PathBuf::new();
    for component in absolute.components() {
        match component {
            Component::ParentDir => {
                resolved.pop();
            }
            Component::CurDir => {}
            other => resolved.push(other),
        }
    }
    Some(resolved)
}

/// Every file at or below `source`, with its size.
fn files_under(source: PathBuf) -> Vec<(PathBuf, u64)> {
    let mut files = Vec::new();
    let mut pending = vec![(source, LINK_DEPTH)];
    let mut visited = 0;
    while let Some((entry, depth)) = pending.pop() {
        visited += 1;
        if visited > LINK_ENTRIES {
            break;
        }
        let Ok(info) = std::fs::metadata(&entry) else {
            continue;
        };
        if info.is_file() {
            files.push((entry, info.len()));
        } else if info.is_dir()
            && depth > 0
            && let Ok(names) = std::fs::read_dir(&entry)
        {
            pending.extend(names.flatten().map(|name| (name.path(), depth - 1)));
        }
    }
    files
}

impl Store {
    /// Opens the store and drops what a link that did not finish left.
    pub(crate) fn new(
        state_dir: &Path,
        home: PathBuf,
        corrupt: Corrupt,
        ids: Arc<dyn UuidSource>,
    ) -> Self {
        Self {
            directory: state_dir.join("speech").join("models"),
            home,
            corrupt,
            ids,
        }
    }

    /// Removes the staged links a server that ended left behind.
    pub(crate) fn clean_up(&self) {
        let Ok(entries) = std::fs::read_dir(&self.directory) else {
            return;
        };
        for entry in entries.flatten() {
            if entry.file_name().to_str().is_some_and(staged) {
                let _ = std::fs::remove_file(entry.path());
            }
        }
    }

    pub(crate) fn path(&self, model: &ModelFile) -> PathBuf {
        self.directory.join(model.name())
    }

    /// The file at `path`, when it has the size of a version of `model`.
    fn expected(model: &ModelFile, path: &Path) -> Option<std::fs::Metadata> {
        std::fs::metadata(path)
            .ok()
            .filter(|info| info.is_file() && model.version(info.len()).is_some())
    }

    /// What says that a file is still the one that was checked.
    fn identity(model: &ModelFile, info: &std::fs::Metadata) -> String {
        let modified = info.modified().ok();
        let modified = modified.and_then(|time| time.duration_since(UNIX_EPOCH).ok());
        // The time of the last change too, which cannot be set back.
        format!(
            "{}:{}:{}:{}:{}:{}.{}",
            model.version(info.len()).unwrap_or_default(),
            info.len(),
            modified.map_or(0, |time| time.as_millis()),
            info.dev(),
            info.ino(),
            info.ctime(),
            info.ctime_nsec()
        )
    }

    fn corrupt(&self) -> std::sync::MutexGuard<'_, HashMap<PathBuf, String>> {
        self.corrupt.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// A file of the right size is there. Its digest is not checked.
    pub(crate) fn is_ready(&self, model: &ModelFile) -> bool {
        let path = self.path(model);
        Self::expected(model, &path)
            .is_some_and(|info| self.corrupt().get(&path) != Some(&Self::identity(model, &info)))
    }

    /// The installed file, once its digest is checked; `checking` is called
    /// before a check that takes a while. It blocks.
    fn verified(&self, model: &ModelFile, path: &Path, checking: &dyn Fn()) -> Option<PathBuf> {
        let info = Self::expected(model, path)?;
        let marker = Self::identity(model, &info);
        if self.corrupt().get(path) == Some(&marker) {
            return None;
        }
        let record = beside(path, ".verified");
        if std::fs::read_to_string(&record).is_ok_and(|recorded| recorded == marker) {
            return Some(path.to_owned());
        }
        checking();
        let sha256 = model.version(info.len())?.to_owned();
        let valid = fetch::hashes_to(path, &Digest::Sha256(sha256));
        if !valid {
            self.corrupt().insert(path.to_owned(), marker.clone());
        }
        let current = Self::expected(model, path)?;
        if !valid || Self::identity(model, &current) != marker {
            return None;
        }
        let _ = write_private(&record, marker.as_bytes());
        Some(path.to_owned())
    }

    /// The installed file of `model`, once its digest matched.
    pub(crate) async fn installed_path(&self, model: &ModelFile) -> Option<PathBuf> {
        let (store, model) = (self.clone(), model.clone());
        let found = tokio::task::spawn_blocking(move || {
            let path = store.path(&model);
            store.verified(&model, &path, &|| {})
        });
        found.await.ok().flatten()
    }

    /// Installs the files of `models` found at or below `source` as links, and
    /// says which, by their place in `models`. With `held` it also names those
    /// found there that are installed already. It blocks.
    fn link_now(&self, models: &[ModelFile], source: &str, held: bool) -> io::Result<Vec<usize>> {
        let Some(mut root) = resolve(source, &self.home) else {
            return Ok(Vec::new());
        };
        // A pasted path often has stray space at its ends; a name that does
        // have it wins.
        let trimmed = talia_prims::js::trim(source);
        if std::fs::metadata(&root).is_err()
            && trimmed != source
            && let Some(other) = resolve(trimmed, &self.home)
        {
            root = other;
        }
        std::fs::create_dir_all(&self.directory)?;
        let mut linked = Vec::new();
        for (file, size) in files_under(root) {
            for (index, model) in models.iter().enumerate() {
                if model.size != size || linked.contains(&index) {
                    continue;
                }
                let path = self.path(model);
                // Pointing at this server's own folder must not put a link to
                // itself where the file is.
                let real = |path: &Path| std::fs::canonicalize(path).ok();
                let same = real(&path).is_some_and(|there| real(&file) == Some(there));
                if self.verified(model, &path, &|| {}).is_some() {
                    let digest = || Digest::Sha256(model.sha256.clone());
                    if held && (same || fetch::hashes_to(&file, &digest())) {
                        linked.push(index);
                    }
                    continue;
                }
                if same {
                    continue;
                }
                let Some(info) = Self::expected(model, &file) else {
                    continue;
                };
                if !fetch::hashes_to(&file, &Digest::Sha256(model.sha256.clone())) {
                    continue;
                }
                if self.place(model, &file, &path, &Self::identity(model, &info))? {
                    linked.push(index);
                }
            }
        }
        Ok(linked)
    }

    /// Puts a link to `file` at `path`, if `file` is still what was checked.
    /// Staged and then renamed, so that a failure leaves what was there.
    fn place(&self, model: &ModelFile, file: &Path, path: &Path, marker: &str) -> io::Result<bool> {
        let staged = beside(path, &format!(".{}.part", self.ids.v4()));
        std::os::unix::fs::symlink(file, &staged)?;
        let current = Self::expected(model, &staged);
        if current.is_none_or(|current| Self::identity(model, &current) != marker) {
            remove_file(&staged)?;
            return Ok(false);
        }
        std::fs::rename(&staged, path)?;
        let _ = remove_file(&beside(path, ".source"));
        let _ = write_private(&beside(path, ".verified"), marker.as_bytes());
        Ok(true)
    }

    pub(crate) async fn link(
        &self,
        models: Vec<ModelFile>,
        source: String,
        held: bool,
    ) -> io::Result<Vec<usize>> {
        let store = self.clone();
        let linked = tokio::task::spawn_blocking(move || store.link_now(&models, &source, held));
        linked.await.map_err(io::Error::other)?
    }

    /// Where the Hugging Face cache and Handy keep this same file.
    fn known_copies(&self, model: &ModelFile) -> Vec<PathBuf> {
        let repository = format!("models--{}", model.id.replacen('/', "--", 1));
        let cache = self.home.join(".cache/huggingface/hub").join(repository);
        let mut copies = vec![
            cache
                .join("snapshots")
                .join(&model.revision)
                .join(&model.filename),
        ];
        let data: &[&str] = if cfg!(target_os = "macos") {
            &["Library/Application Support"]
        } else {
            &[".local/share", ".config"]
        };
        copies.extend(data.iter().map(|data| {
            let models = self.home.join(data).join("com.pais.handy/models");
            models.join(model.name())
        }));
        copies
    }

    /// Installs `model`: from a copy this machine already has, or else
    /// downloaded.
    pub(crate) async fn download(
        &self,
        model: &ModelFile,
        fetcher: &Fetcher,
        progress: &Arc<Progress>,
    ) -> Result<PathBuf, FetchError> {
        let (store, owned, checking) = (self.clone(), model.clone(), Arc::clone(progress));
        let found = tokio::task::spawn_blocking(move || {
            std::fs::create_dir_all(&store.directory)?;
            let path = store.path(&owned);
            let checking = || {
                checking
                    .verifying
                    .store(true, std::sync::atomic::Ordering::Relaxed);
            };
            if let Some(path) = store.verified(&owned, &path, &checking) {
                return Ok(Some(path));
            }
            for copy in store.known_copies(&owned) {
                let Some(copy) = copy.to_str() else { continue };
                let linked = store.link_now(std::slice::from_ref(&owned), copy, false);
                if linked.is_ok_and(|linked| !linked.is_empty()) {
                    return Ok(Some(path));
                }
            }
            Ok::<_, io::Error>(None)
        });
        if let Some(path) = found.await.map_err(io::Error::other)?? {
            return Ok(path);
        }
        let path = self.path(model);
        fetcher.download(&model.remote(), &path, progress).await?;
        let _ = remove_file(&beside(&path, ".source"));
        // The rename changed the file's metadata, so record what it is now.
        if let Some(info) = Self::expected(model, &path) {
            let marker = Self::identity(model, &info);
            let _ = write_private(&beside(&path, ".verified"), marker.as_bytes());
        }
        Ok(path)
    }

    /// Where an installed model comes from, when it is a file elsewhere.
    pub(crate) fn linked_from(&self, model: &ModelFile) -> Option<String> {
        let path = self.path(model);
        if let Ok(target) = std::fs::read_link(&path) {
            return Some(target.to_string_lossy().into_owned());
        }
        std::fs::read_to_string(beside(&path, ".source")).ok()
    }

    /// Removes this server's file or link, and what was kept beside it.
    pub(crate) fn remove(&self, model: &ModelFile) -> io::Result<()> {
        let path = self.path(model);
        for path in [
            path.clone(),
            beside(&path, ".verified"),
            beside(&path, ".source"),
            fetch::partial_of(&path),
        ] {
            remove_file(&path)?;
        }
        Ok(())
    }
}

/// A staged link: `<name>.{gguf,tar.gz,zip}.<uuid>.part`.
fn staged(name: &str) -> bool {
    let Some(rest) = name.strip_suffix(".part") else {
        return false;
    };
    let Some((rest, id)) = rest.rsplit_once('.') else {
        return false;
    };
    let kind = [".gguf", ".tar.gz", ".zip"];
    let shape = id.len() == 36
        && id.char_indices().all(|(at, c)| match at {
            8 | 13 | 18 | 23 => c == '-',
            14 => c == '4',
            _ => c.is_ascii_hexdigit(),
        });
    shape && kind.iter().any(|kind| rest.ends_with(kind))
}
