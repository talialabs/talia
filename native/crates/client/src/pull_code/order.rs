//! The order the files of a change are reviewed in (`diffFileOrder.ts`): what is imported before
//! what imports it, tests after their source, generated files last, each folder in one piece.

use std::cmp::{Ordering, Reverse};
use std::collections::{BinaryHeap, HashMap, HashSet};

use icu_normalizer::DecomposingNormalizerBorrowed;
use regress::Regex;

/// One side of a file's patch: its lines, and where each hunk begins among them.
#[derive(Clone, Debug, Default)]
pub struct Side<'a> {
    pub lines: Vec<&'a str>,
    pub hunks: Vec<usize>,
}

#[derive(Clone, Debug, Default)]
pub struct File<'a> {
    pub path: &'a str,
    pub added: Side<'a>,
    pub removed: Side<'a>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Tier {
    Source,
    Test,
    Generated,
}

const GENERATED_NAMES: [&str; 26] = [
    "pnpm-lock.yaml",
    "yarn.lock",
    "package-lock.json",
    "npm-shrinkwrap.json",
    "bun.lock",
    "bun.lockb",
    "deno.lock",
    "Cargo.lock",
    "go.sum",
    "go.work.sum",
    "gradle.lockfile",
    "composer.lock",
    "Gemfile.lock",
    "packages.lock.json",
    "Pipfile.lock",
    "poetry.lock",
    "pdm.lock",
    "uv.lock",
    "pixi.lock",
    "flake.lock",
    "Podfile.lock",
    "MODULE.bazel.lock",
    "Package.resolved",
    "pubspec.lock",
    "mix.lock",
    ".terraform.lock.hcl",
];
const GENERATED_FOLDERS: [&str; 5] = ["__snapshots__", "__generated__", "dist", "build", "vendor"];
const TEST_FOLDERS: [&str; 3] = ["__tests__", "tests", "test"];
/// Longer ones first: `.mts` also ends in `.ts`.
const MODULE_EXTENSIONS: [&str; 8] = [".mts", ".cts", ".mjs", ".cjs", ".tsx", ".jsx", ".ts", ".js"];

struct Patterns {
    affixed: Regex,
    specifier: Regex,
    comment: Regex,
    quoted: Regex,
    dangling: Regex,
    declaration: Regex,
    covering: Regex,
}

fn patterns() -> Option<&'static Patterns> {
    static PATTERNS: std::sync::OnceLock<Option<Patterns>> = std::sync::OnceLock::new();
    let build = || {
        let gap = r"\s*(?:\/\*(?:[^*]|\*(?!\/)){0,256}\*\/\s*){0,3}";
        let specifier = format!(
            r#"(?:\bfrom|\bimport|\brequire\s*\(){gap}(?:\({gap})?(?:"([^"]+)"|'([^']+)')"#
        );
        let comment =
            format!(r#"^\s*(?:\/\/|\/\*(?!.*\*\/)|\*\s+(?:import|export)\b{gap}[{{*"'\w])"#);
        Some(Patterns {
            affixed: Regex::new(r"_test\.(?:go|py|dart|exs)$|_spec\.rb$|^test_(.+)\.py$").ok()?,
            specifier: Regex::new(&specifier).ok()?,
            comment: Regex::new(&comment).ok()?,
            quoted: Regex::new(r#"^\s*["']"#).ok()?,
            dangling: Regex::new(r"^\s*(?:import|(?:import|export)\b[^;]*\bfrom|\}\s*from)\s*$")
                .ok()?,
            declaration: Regex::new(r"^(.+)\.d\.[cm]?ts$").ok()?,
            covering: Regex::new(r"\.(?:test|spec)\..*$").ok()?,
        })
    };
    PATTERNS.get_or_init(build).as_ref()
}

/// Punctuation as a language collates it, which is not as the characters are numbered.
const PUNCTUATION: &str = "\t\n\r _-,;:!?.'\"()[]{}@*/\\&#%`^+<=>|~$";

pub(crate) fn primary(c: char) -> (u8, u32) {
    if let Some(at) = PUNCTUATION.find(c) {
        (0, at as u32)
    } else if c.is_ascii_digit() {
        (1, c as u32)
    } else {
        (2, c.to_lowercase().next().unwrap_or(c) as u32)
    }
}

/// `String.prototype.localeCompare` of a path: letters and signs first, then accents, then case,
/// small letters before capitals. Exact for ASCII.
#[must_use]
pub fn collate(a: &str, b: &str) -> Ordering {
    let accent = |c: &char| ('\u{300}'..='\u{36f}').contains(c);
    let normalizer = DecomposingNormalizerBorrowed::new_nfd();
    let (a_nfd, b_nfd) = (normalizer.normalize(a), normalizer.normalize(b));
    let base = |s: &str| {
        { s.chars().filter(|c| !accent(c)) }
            .map(primary)
            .collect::<Vec<_>>()
    };
    let accents = |s: &str| s.chars().filter(accent).collect::<String>();
    let case = |s: &str| s.chars().map(char::is_uppercase).collect::<Vec<_>>();
    base(&a_nfd)
        .cmp(&base(&b_nfd))
        .then_with(|| accents(&a_nfd).cmp(&accents(&b_nfd)))
        .then_with(|| case(&a_nfd).cmp(&case(&b_nfd)))
        .then_with(|| a.cmp(b))
}

fn name_of(path: &str) -> &str {
    path.rsplit('/').next().unwrap_or(path)
}

fn folders_of(path: &str) -> impl Iterator<Item = &str> {
    let mut parts: Vec<&str> = path.split('/').collect();
    parts.pop();
    parts.into_iter()
}

fn tier(path: &str, patterns: &Patterns) -> Tier {
    let name = name_of(path);
    if GENERATED_NAMES.contains(&name)
        || name.ends_with(".snap")
        || name.ends_with(".min.js")
        || name.ends_with(".min.css")
        || name.contains(".generated.")
        || folders_of(path).any(|one| GENERATED_FOLDERS.contains(&one))
    {
        Tier::Generated
    } else if name.contains(".test.")
        || name.contains(".spec.")
        || patterns.affixed.find(name).is_some()
        || folders_of(path).any(|one| TEST_FOLDERS.contains(&one))
    {
        Tier::Test
    } else {
        Tier::Source
    }
}

fn strip_extension(path: &str) -> &str {
    let slash = path.rfind('/').map_or(0, |at| at + 1);
    match path.rfind('.') {
        Some(dot) if dot >= slash => &path[..dot],
        _ => path,
    }
}

fn strip_module(path: &str) -> &str {
    { MODULE_EXTENSIONS.iter() }
        .find_map(|extension| path.strip_suffix(extension))
        .unwrap_or(path)
}

fn module_name(path: &str) -> &str {
    strip_module(name_of(path))
}

fn resolve(from: &str, specifier: &str) -> Option<String> {
    let mut parts: Vec<&str> = folders_of(from).collect();
    for part in specifier.split('/') {
        match part {
            "." | "" => {}
            ".." => {
                parts.pop()?;
            }
            _ => parts.push(part),
        }
    }
    Some(parts.join("/"))
}

struct Modules<'a> {
    exact: HashSet<&'a str>,
    by_path: HashMap<String, &'a str>,
    by_name: HashMap<String, &'a str>,
}

fn scan<'a>(
    line: &str,
    path: &str,
    modules: &Modules<'a>,
    patterns: &Patterns,
    imported: &mut HashSet<&'a str>,
) {
    if !line.contains(['"', '\''])
        || !["from", "import", "require"]
            .iter()
            .any(|word| line.contains(word))
        || patterns.comment.find(line).is_some()
    {
        return;
    }
    for found in patterns.specifier.find_iter(line) {
        let group = found.group(1).or_else(|| found.group(2));
        let request = group.map_or("", |range| &line[range]);
        // Bundler queries such as `?worker` name the same file.
        let request = request.split('?').next().unwrap_or_default();
        let relative = request.starts_with('.');
        // CommonJS keeps `#` as part of the name.
        let specifier = if relative && !line[found.range()].starts_with("require") {
            request.split('#').next().unwrap_or_default()
        } else {
            request
        };
        if specifier.is_empty() {
            continue;
        }
        let Some(resolved_path) = (if relative {
            resolve(path, specifier)
        } else {
            Some(specifier.to_owned())
        }) else {
            continue;
        };
        let resolved = strip_module(&resolved_path);
        let target = if resolved_path.is_empty() {
            modules.by_path.get("index")
        } else {
            { modules.exact.get(resolved_path.as_str()) }
                .or_else(|| modules.by_path.get(resolved))
                .or_else(|| modules.by_path.get(&format!("{resolved}/index")))
                .or_else(|| {
                    (!relative)
                        .then(|| modules.by_name.get(module_name(resolved)))
                        .flatten()
                })
        };
        if let Some(&target) = target.filter(|target| **target != path) {
            imported.insert(target);
        }
    }
}

fn imports_of<'a>(
    path: &str,
    files: &[&File<'_>],
    modules: &Modules<'a>,
    patterns: &Patterns,
) -> HashSet<&'a str> {
    let mut imported = HashSet::new();
    for file in files {
        for side in [&file.added, &file.removed] {
            for (index, line) in side.lines.iter().enumerate() {
                // A path on the line after `import` or `from` belongs to it, unless a new hunk
                // begins there.
                let continues = index > 0
                    && patterns.quoted.find(line).is_some()
                    && patterns.dangling.find(side.lines[index - 1]).is_some()
                    && !side.hunks.contains(&index);
                if continues {
                    let line = format!("import {}", line.trim_start());
                    scan(&line, path, modules, patterns, &mut imported);
                } else {
                    scan(line, path, modules, patterns, &mut imported);
                }
            }
        }
    }
    imported
}

fn by_imports<'a>(paths: &[&'a str], imports: &HashMap<&'a str, HashSet<&'a str>>) -> Vec<&'a str> {
    let mut sorted = paths.to_vec();
    sorted.sort_by(|a, b| collate(a, b));
    let index: HashMap<&str, usize> = { sorted.iter().enumerate() }
        .map(|(at, path)| (*path, at))
        .collect();
    let mut waits = vec![0usize; sorted.len()];
    let mut dependents = vec![Vec::new(); sorted.len()];
    for (at, path) in sorted.iter().enumerate() {
        for dependency in imports.get(path).into_iter().flatten() {
            if let Some(&of) = index.get(dependency) {
                waits[at] += 1;
                dependents[of].push(at);
            }
        }
    }
    let mut ready: BinaryHeap<Reverse<usize>> = { 0..sorted.len() }
        .filter(|&at| waits[at] == 0)
        .map(Reverse)
        .collect();
    let mut emitted = vec![false; sorted.len()];
    let mut ordered = Vec::with_capacity(sorted.len());
    let mut remaining = 0;
    for _ in 0..sorted.len() {
        let next = match ready.pop() {
            Some(Reverse(next)) => next,
            // A circle: the first of those left.
            None => {
                while emitted[remaining] {
                    remaining += 1;
                }
                remaining
            }
        };
        emitted[next] = true;
        ordered.push(sorted[next]);
        for &dependent in &dependents[next] {
            if !emitted[dependent] {
                waits[dependent] -= 1;
                if waits[dependent] == 0 {
                    ready.push(Reverse(dependent));
                }
            }
        }
    }
    ordered
}

fn longest_prefix(mut prefix: &str, at: impl Fn(&str) -> Option<usize>) -> Option<usize> {
    loop {
        if let Some(found) = at(prefix) {
            return Some(found);
        }
        prefix = &prefix[..prefix.rfind('.').filter(|&dot| dot > 0)?];
    }
}

/// The places of the files in `files`, in the order they are reviewed in.
#[must_use]
pub fn review_order(files: &[File<'_>]) -> Vec<usize> {
    let Some(patterns) = patterns() else {
        return (0..files.len()).collect();
    };
    // A type change is a delete and an add under one path: both stay.
    let mut paths: Vec<&str> = Vec::new();
    let mut by_path: HashMap<&str, Vec<usize>> = HashMap::new();
    for (at, file) in files.iter().enumerate() {
        let entry = by_path.entry(file.path).or_default();
        if entry.is_empty() {
            paths.push(file.path);
        }
        entry.push(at);
    }
    let tiers: HashMap<&str, Tier> = { paths.iter() }
        .map(|path| (*path, tier(path, patterns)))
        .collect();
    let of = |wanted: Tier| {
        { paths.iter().copied() }
            .filter(|path| tiers[path] == wanted)
            .collect::<Vec<_>>()
    };
    let sources = of(Tier::Source);
    let mut modules = Modules {
        exact: sources.iter().copied().collect(),
        by_path: HashMap::new(),
        by_name: HashMap::new(),
    };
    let mut ambiguous = HashSet::new();
    for &path in &sources {
        modules.by_path.insert(strip_module(path).to_owned(), path);
        let name = module_name(path);
        if modules.by_name.insert(name.to_owned(), path).is_some() {
            ambiguous.insert(name);
        }
    }
    for name in &ambiguous {
        modules.by_name.remove(*name);
    }
    // `./z` also names `z.d.ts` when the diff holds no real `z`.
    let mut declarations: HashMap<String, Option<&str>> = HashMap::new();
    for &path in &sources {
        let typed = { patterns.declaration.find(path) }.and_then(|found| found.group(1));
        let Some(typed) = typed.map(|range| &path[range]) else {
            continue;
        };
        modules.by_path.entry(typed.to_owned()).or_insert(path);
        let name = module_name(typed);
        if modules.by_name.contains_key(name) || ambiguous.contains(name) {
            continue;
        }
        declarations
            .entry(name.to_owned())
            .and_modify(|one| *one = None)
            .or_insert(Some(path));
    }
    for (name, path) in declarations {
        if let Some(path) = path {
            modules.by_name.insert(name, path);
        }
    }

    let imports: HashMap<&str, HashSet<&str>> = { sources.iter() }
        .map(|&path| {
            let own: Vec<&File<'_>> = by_path[path].iter().map(|&at| &files[at]).collect();
            (path, imports_of(path, &own, &modules, patterns))
        })
        .collect();
    let mut ordered = by_imports(&sources, &imports);

    let mut source_at: HashMap<&str, usize> = HashMap::new();
    let mut path_at: HashMap<&str, usize> = HashMap::new();
    for (at, path) in ordered.iter().enumerate() {
        source_at
            .entry(strip_extension(name_of(path)))
            .or_insert(at);
        path_at.insert(strip_extension(path), at);
    }
    let tested = |path: &str| {
        let folder = &path[..path.rfind('/').map_or(0, |at| at + 1)];
        let mut name = name_of(path).to_owned();
        if let Some(found) = patterns.covering.find(&name) {
            name.truncate(found.start());
        }
        if let Some(found) = patterns.affixed.find(&name) {
            let kept = found.group(1).map_or("", |range| &name[range]).to_owned();
            name.replace_range(found.range(), &kept);
        }
        longest_prefix(&name, |prefix| {
            path_at.get(format!("{folder}{prefix}").as_str()).copied()
        })
        .or_else(|| longest_prefix(&name, |prefix| source_at.get(prefix).copied()))
        .unwrap_or(usize::MAX)
    };
    let mut tests: Vec<(usize, &str)> = { of(Tier::Test).into_iter() }
        .map(|path| (tested(path), path))
        .collect();
    tests.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| collate(a.1, b.1)));
    let mut generated = of(Tier::Generated);
    generated.sort_by(|a, b| collate(a, b));
    ordered.extend(tests.into_iter().map(|(_, path)| path));
    ordered.extend(generated);

    like_tree(
        ordered
            .iter()
            .flat_map(|path| by_path[path].clone())
            .collect(),
        files,
    )
}

/// Each folder in one piece, where its first file is.
fn like_tree(order: Vec<usize>, files: &[File<'_>]) -> Vec<usize> {
    let mut first: HashMap<&str, usize> = HashMap::new();
    for (at, &file) in order.iter().enumerate() {
        let path = files[file].path;
        first.insert(path, at);
        for (slash, _) in path.match_indices('/') {
            first.entry(&path[..=slash]).or_insert(at);
        }
    }
    let key = |file: usize| {
        let path = files[file].path;
        { path.match_indices('/') }
            .map(|(slash, _)| first[&path[..=slash]])
            .chain([first[path]])
            .collect::<Vec<_>>()
    };
    let mut keyed: Vec<(Vec<usize>, usize)> = order.iter().map(|&file| (key(file), file)).collect();
    keyed.sort_by(|a, b| a.0.cmp(&b.0));
    keyed.into_iter().map(|(_, file)| file).collect()
}
