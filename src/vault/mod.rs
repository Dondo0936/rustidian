pub mod drive;
pub mod drive_oauth;
pub mod drive_sync;
pub mod parser;
pub mod search;

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::mpsc;
use std::time::{Duration, SystemTime};

use anyhow::{Context, Result, bail};
use chrono::{DateTime, Local};
use notify::{Event, RecommendedWatcher, RecursiveMode, Watcher};
use walkdir::WalkDir;

use self::parser::parse_markdown;

const MAX_READ_BYTES: u64 = 1_024 * 512; // 512 KiB preview / link scan cap

const IGNORED_DIRS: &[&str] = &[
    ".git",
    ".obsidian",
    ".trash",
    "node_modules",
    "target",
    "dist",
    "build",
    ".next",
    ".venv",
    "__pycache__",
];

#[derive(Clone, Debug)]
pub struct ResolvedLink {
    pub target: String,
    pub alias: Option<String>,
    pub is_embed: bool,
    /// `Some(file_id)` when resolved to a real file on disk; `None` when unresolved (ghost).
    pub target_file: Option<usize>,
    /// Canonical lowercase key when unresolved.
    pub unresolved_key: Option<String>,
}

#[derive(Clone, Debug)]
pub struct UnresolvedLink {
    pub key: String,
    pub display: String,
    pub referenced_by: Vec<usize>,
}

#[derive(Clone, Debug)]
pub struct FolderEntry {
    pub rel_path: String,
    pub name: String,
    pub parent: String,
    pub depth: usize,
    pub direct_file_count: usize,
    pub total_file_count: usize,
    pub broken_link_count: usize,
}

#[derive(Clone, Debug)]
pub struct FileEntry {
    pub id: usize,
    pub rel_path: String,
    pub abs_path: PathBuf,
    pub name: String,
    pub stem: String,
    /// Relative folder path using forward slashes (`""` for vault root).
    pub folder: String,
    pub ext: String,
    pub is_markdown: bool,
    pub is_binary: bool,
    pub size_bytes: u64,
    pub modified: Option<SystemTime>,
    pub title: String,
    pub excerpt: String,
    pub word_count: usize,
    pub headings: Vec<(u8, String)>,
    pub tags: Vec<String>,
    pub outgoing_links: Vec<ResolvedLink>,
    pub backlinks: Vec<usize>,
    pub preview_lines: Vec<String>,
}

impl FileEntry {
    pub fn broken_link_count(&self) -> usize {
        self.outgoing_links
            .iter()
            .filter(|l| l.target_file.is_none())
            .count()
    }

    pub fn resolved_link_count(&self) -> usize {
        self.outgoing_links
            .iter()
            .filter(|l| l.target_file.is_some())
            .count()
    }

    /// Unified orphan predicate shared across Vault counts, Sidebar, Table, and Graph:
    /// a file with no resolved outgoing wikilinks and no incoming backlinks.
    pub fn is_orphan(&self) -> bool {
        self.resolved_link_count() == 0 && self.backlinks.is_empty()
    }

    pub fn formatted_size(&self) -> String {
        format_bytes(self.size_bytes)
    }

    pub fn formatted_modified(&self) -> String {
        match self.modified {
            Some(ts) => {
                let dt: DateTime<Local> = ts.into();
                dt.format("%Y-%m-%d %H:%M").to_string()
            }
            None => "—".to_string(),
        }
    }
}

#[derive(Clone, Debug)]
pub struct VaultIndex {
    pub root: PathBuf,
    pub name: String,
    pub files: Vec<FileEntry>,
    pub folders: Vec<FolderEntry>,
    pub tags: BTreeMap<String, Vec<usize>>,
    pub unresolved: Vec<UnresolvedLink>,
    pub total_bytes: u64,
}

impl VaultIndex {
    /// Recursively scans a directory on disk and indexes folders, files, `[[wikilinks]]`,
    /// backlinks, `#tags`, and unresolved ghost targets.
    pub fn scan(root: impl AsRef<Path>) -> Result<Self> {
        let root = fs::canonicalize(root.as_ref())
            .unwrap_or_else(|_| root.as_ref().to_path_buf());
        if !root.is_dir() {
            bail!("Vault path is not a directory: {}", root.display());
        }

        let name = root
            .file_name()
            .map(|s| s.to_string_lossy().into_owned())
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| root.display().to_string());

        let mut folder_set: BTreeSet<String> = BTreeSet::new();
        let mut raw_files: Vec<(FileEntry, Vec<parser::RawWikiLink>)> = Vec::new();
        let mut total_bytes = 0u64;

        let walker = WalkDir::new(&root).follow_links(false).into_iter();
        for entry in walker.filter_entry(|e| !should_ignore(e, &root)) {
            let Ok(entry) = entry else {
                continue;
            };
            let abs_path = entry.path().to_path_buf();
            if abs_path == root {
                continue;
            }
            let Ok(rel) = abs_path.strip_prefix(&root) else {
                continue;
            };
            let rel_path = normalize_rel_path(rel);
            if rel_path.is_empty() {
                continue;
            }

            if entry.file_type().is_dir() {
                folder_set.insert(rel_path);
                continue;
            }

            if !entry.file_type().is_file() {
                continue;
            }

            let meta = entry.metadata().ok();
            let size_bytes = meta.as_ref().map(|m| m.len()).unwrap_or(0);
            let modified = meta.as_ref().and_then(|m| m.modified().ok());
            total_bytes = total_bytes.saturating_add(size_bytes);

            let file_name = abs_path
                .file_name()
                .map(|s| s.to_string_lossy().into_owned())
                .unwrap_or_else(|| rel_path.clone());
            let stem = abs_path
                .file_stem()
                .map(|s| s.to_string_lossy().into_owned())
                .unwrap_or_else(|| file_name.clone());
            let ext = abs_path
                .extension()
                .map(|s| s.to_string_lossy().to_ascii_lowercase())
                .unwrap_or_default();
            let folder = parent_rel(&rel_path);
            if !folder.is_empty() {
                // Ensure all ancestor folders exist in folder_set
                let mut cur = folder.as_str();
                while !cur.is_empty() {
                    folder_set.insert(cur.to_string());
                    cur = match cur.rfind('/') {
                        Some(idx) => &cur[..idx],
                        None => "",
                    };
                }
            }

            let is_markdown = matches!(ext.as_str(), "md" | "markdown" | "mdx");
            let is_workspace_stub = drive::is_google_workspace_ext(&ext);
            let is_text_ext = !is_workspace_stub
                && (is_markdown
                    || matches!(
                        ext.as_str(),
                        "txt"
                            | "rs"
                            | "toml"
                            | "json"
                            | "yaml"
                            | "yml"
                            | "css"
                            | "html"
                            | "ts"
                            | "tsx"
                            | "js"
                            | "py"
                            | "sh"
                            | "csv"
                            | "xml"
                            | "svg"
                            | "ini"
                            | "cfg"
                    ));

            let mut is_binary = !is_text_ext;
            let mut title = stem.clone();
            let mut excerpt = String::new();
            let mut word_count = 0usize;
            let mut headings = Vec::new();
            let mut tags = Vec::new();
            let mut raw_links = Vec::new();
            let mut preview_lines = Vec::new();

            if is_text_ext {
                if let Ok(mut fh) = fs::File::open(&abs_path) {
                    let mut bytes = Vec::with_capacity(size_bytes.min(MAX_READ_BYTES) as usize);
                    if fh.by_ref().take(MAX_READ_BYTES).read_to_end(&mut bytes).is_ok() {
                        let truncated = size_bytes > MAX_READ_BYTES;
                        let decoded = match String::from_utf8(bytes) {
                            Ok(s) => Some(s),
                            Err(err) if truncated && err.utf8_error().error_len().is_none() => {
                                let valid_len = err.utf8_error().valid_up_to();
                                let mut raw = err.into_bytes();
                                raw.truncate(valid_len);
                                String::from_utf8(raw).ok()
                            }
                            Err(_) => None,
                        };
                        if let Some(text) = decoded {
                            if is_markdown {
                                let parsed = parse_markdown(&text);
                                if let Some(ft) = parsed.frontmatter_title {
                                    title = ft;
                                } else if let Some((_, h1)) =
                                    parsed.headings.iter().find(|(lvl, _)| *lvl == 1)
                                {
                                    title = h1.clone();
                                }
                                excerpt = parsed.excerpt;
                                word_count = parsed.word_count;
                                headings = parsed.headings;
                                tags = parsed.tags;
                                raw_links = parsed.links;
                                preview_lines = parsed.preview_lines;
                            } else {
                                word_count = text.split_whitespace().count();
                                preview_lines =
                                    text.lines().take(120).map(|l| l.to_string()).collect();
                                excerpt = preview_lines
                                    .iter()
                                    .find(|l| !l.trim().is_empty())
                                    .cloned()
                                    .unwrap_or_default();
                                if excerpt.chars().count() > 140 {
                                    excerpt = format!(
                                        "{}...",
                                        excerpt.chars().take(137).collect::<String>()
                                    );
                                }
                            }
                        } else {
                            is_binary = true;
                        }
                    }
                }
            }

            let entry = FileEntry {
                id: 0,
                rel_path,
                abs_path,
                name: file_name,
                stem,
                folder,
                ext,
                is_markdown,
                is_binary,
                size_bytes,
                modified,
                title,
                excerpt,
                word_count,
                headings,
                tags,
                outgoing_links: Vec::new(),
                backlinks: Vec::new(),
                preview_lines,
            };

            raw_files.push((entry, raw_links));
        }

        // Deterministic sort by relative path (case-insensitive with exact tiebreaker)
        raw_files.sort_by(|(a, _), (b, _)| {
            a.rel_path
                .to_lowercase()
                .cmp(&b.rel_path.to_lowercase())
                .then_with(|| a.rel_path.cmp(&b.rel_path))
        });

        // Assign stable indices and build lookup tables for Obsidian-style link resolution
        let mut by_rel_lower: HashMap<String, usize> = HashMap::new();
        let mut by_rel_no_ext: HashMap<String, usize> = HashMap::new();
        let mut by_name_lower: HashMap<String, Vec<usize>> = HashMap::new();
        let mut by_stem_lower: HashMap<String, Vec<usize>> = HashMap::new();
        let mut rel_no_ext_list: Vec<(String, usize)> = Vec::with_capacity(raw_files.len());
        let mut file_meta: Vec<(String, String)> = Vec::with_capacity(raw_files.len());

        for (id, (file, _)) in raw_files.iter_mut().enumerate() {
            file.id = id;
            let rel_lower = file.rel_path.to_lowercase();
            let folder_lower = file.folder.to_lowercase();
            file_meta.push((folder_lower, rel_lower.clone()));

            by_rel_lower.insert(rel_lower.clone(), id);
            if let Some(stripped) = strip_markdown_ext(&rel_lower) {
                by_rel_no_ext.insert(stripped.to_string(), id);
                rel_no_ext_list.push((stripped.to_string(), id));
            }
            by_name_lower
                .entry(file.name.to_lowercase())
                .or_default()
                .push(id);
            by_stem_lower
                .entry(file.stem.to_lowercase())
                .or_default()
                .push(id);
        }

        let pick_best = |candidates: &[usize], source_id: usize, source_folder: &str| -> Option<usize> {
            candidates.iter().copied().min_by_key(|&cid| {
                let (ref cand_folder, ref cand_rel) = file_meta[cid];
                (
                    cid == source_id,
                    cand_folder.as_str() != source_folder,
                    cand_rel.len(),
                    cand_rel.as_str(),
                )
            })
        };

        let mut files: Vec<FileEntry> = Vec::with_capacity(raw_files.len());
        let mut backlinks_map: Vec<BTreeSet<usize>> = vec![BTreeSet::new(); raw_files.len()];
        let mut unresolved_map: BTreeMap<String, (String, BTreeSet<usize>)> = BTreeMap::new();
        let mut tags_map: BTreeMap<String, Vec<usize>> = BTreeMap::new();

        for (mut file, raw_links) in raw_files {
            let source_id = file.id;
            let source_folder_lower = file.folder.to_lowercase();

            for tag in &file.tags {
                tags_map.entry(tag.clone()).or_default().push(source_id);
            }

            let mut seen_targets = BTreeSet::new();
            for raw in raw_links {
                let normalized = raw.target.replace('\\', "/");
                let trimmed = normalized.trim_matches('/');
                let trimmed_lower = trimmed.to_lowercase();
                let key = strip_markdown_ext(&trimmed_lower)
                    .unwrap_or(trimmed_lower.as_str())
                    .to_string();
                if key.is_empty() {
                    continue;
                }

                let resolved = by_rel_lower
                    .get(&trimmed_lower)
                    .copied()
                    .or_else(|| by_rel_no_ext.get(&key).copied())
                    .or_else(|| {
                        if key.contains('/') {
                            // Path-qualified link: match vault-relative path suffix, never an unrelated folder
                            let suffix = format!("/{key}");
                            let suffix_full = format!("/{trimmed_lower}");
                            let matches: Vec<usize> = rel_no_ext_list
                                .iter()
                                .filter(|(rel, _)| rel.ends_with(&suffix))
                                .map(|(_, id)| *id)
                                .chain(
                                    file_meta
                                        .iter()
                                        .enumerate()
                                        .filter(|(_, (_, rel))| rel.ends_with(&suffix_full))
                                        .map(|(id, _)| id),
                                )
                                .collect();
                            pick_best(&matches, source_id, &source_folder_lower)
                        } else {
                            by_name_lower
                                .get(&trimmed_lower)
                                .and_then(|c| pick_best(c, source_id, &source_folder_lower))
                                .or_else(|| {
                                    by_stem_lower
                                        .get(&key)
                                        .and_then(|c| pick_best(c, source_id, &source_folder_lower))
                                })
                        }
                    });

                // Skip self-links cleanly (e.g. `[[ThisNote#Section]]`) instead of flagging them broken
                if resolved == Some(source_id) {
                    continue;
                }

                let target_file = resolved;

                if !seen_targets.insert((key.clone(), target_file)) {
                    continue;
                }

                if let Some(tid) = target_file {
                    backlinks_map[tid].insert(source_id);
                    file.outgoing_links.push(ResolvedLink {
                        target: raw.target,
                        alias: raw.alias,
                        is_embed: raw.is_embed,
                        target_file: Some(tid),
                        unresolved_key: None,
                    });
                } else {
                    let entry = unresolved_map
                        .entry(key.clone())
                        .or_insert_with(|| (raw.target.clone(), BTreeSet::new()));
                    entry.1.insert(source_id);
                    file.outgoing_links.push(ResolvedLink {
                        target: raw.target,
                        alias: raw.alias,
                        is_embed: raw.is_embed,
                        target_file: None,
                        unresolved_key: Some(key),
                    });
                }
            }

            files.push(file);
        }

        for (id, set) in backlinks_map.into_iter().enumerate() {
            files[id].backlinks = set.into_iter().collect();
        }

        let unresolved: Vec<UnresolvedLink> = unresolved_map
            .into_iter()
            .map(|(key, (display, refs))| UnresolvedLink {
                key,
                display,
                referenced_by: refs.into_iter().collect(),
            })
            .collect();

        // Build folder entries with direct + recursive file & broken link counts
        let folders: Vec<FolderEntry> = folder_set
            .into_iter()
            .map(|rel_path| {
                let name = rel_path
                    .rsplit('/')
                    .next()
                    .unwrap_or(&rel_path)
                    .to_string();
                let parent = parent_rel(&rel_path);
                let depth = rel_path.matches('/').count();
                let prefix = format!("{rel_path}/");

                let mut direct_file_count = 0usize;
                let mut total_file_count = 0usize;
                let mut broken_link_count = 0usize;
                for f in &files {
                    if f.folder == rel_path {
                        direct_file_count += 1;
                        total_file_count += 1;
                        broken_link_count += f.broken_link_count();
                    } else if f.folder.starts_with(&prefix) {
                        total_file_count += 1;
                        broken_link_count += f.broken_link_count();
                    }
                }

                FolderEntry {
                    rel_path,
                    name,
                    parent,
                    depth,
                    direct_file_count,
                    total_file_count,
                    broken_link_count,
                }
            })
            .collect();

        Ok(Self {
            root,
            name,
            files,
            folders,
            tags: tags_map,
            unresolved,
            total_bytes,
        })
    }

    pub fn file_by_rel_path(&self, rel_path: &str) -> Option<&FileEntry> {
        self.files.iter().find(|f| f.rel_path == rel_path)
    }

    pub fn total_wikilinks(&self) -> usize {
        self.files.iter().map(|f| f.resolved_link_count()).sum()
    }

    pub fn total_broken_links(&self) -> usize {
        self.files.iter().map(|f| f.broken_link_count()).sum()
    }

    pub fn orphan_count(&self) -> usize {
        self.files.iter().filter(|f| f.is_orphan()).count()
    }
}

/// Validates user-supplied relative note/folder path segments to prevent path traversal,
/// hidden dotfile creation (which the vault scanner ignores), and illegal filename characters.
fn validate_rel_segments(cleaned: &str, label: &str) -> Result<()> {
    if cleaned.is_empty() {
        bail!("{label} cannot be empty");
    }
    for seg in cleaned.split('/') {
        let seg = seg.trim();
        if seg.is_empty() {
            bail!("Invalid empty path segment in {label}");
        }
        if seg == "." || seg == ".." {
            bail!("Invalid path component '{seg}'");
        }
        if seg.starts_with('.') {
            bail!("{label} cannot start with '.' (hidden entries are excluded from vaults)");
        }
        if seg
            .chars()
            .any(|c| matches!(c, ':' | '*' | '?' | '"' | '<' | '>' | '|' | '\0'))
        {
            bail!("{label} contains invalid filename characters");
        }
    }
    Ok(())
}

/// Creates a real Markdown note on disk inside `root/folder/title.md`.
/// Returns `(path, created_new)` where `created_new` is `false` if the file already existed.
pub fn create_note_file_ex(root: &Path, folder: &str, raw_title: &str) -> Result<(PathBuf, bool)> {
    let cleaned = raw_title
        .trim()
        .replace('\\', "/")
        .trim_matches('/')
        .to_string();
    validate_rel_segments(&cleaned, "Note name")?;
    let clean_folder = folder.trim().replace('\\', "/").trim_matches('/').to_string();
    if !clean_folder.is_empty() {
        validate_rel_segments(&clean_folder, "Target folder")?;
    }

    let rel_with_ext = if cleaned.to_ascii_lowercase().ends_with(".md") {
        cleaned.clone()
    } else {
        format!("{cleaned}.md")
    };

    let target_path = if clean_folder.is_empty() {
        root.join(&rel_with_ext)
    } else {
        root.join(&clean_folder).join(&rel_with_ext)
    };

    if target_path.is_dir() {
        bail!("A folder already exists at {}", rel_with_ext);
    }
    if target_path.exists() {
        return Ok((target_path, false));
    }

    if let Some(parent) = target_path.parent() {
        fs::create_dir_all(parent)
            .with_context(|| format!("Failed to create folder {}", parent.display()))?;
    }

    let heading = target_path
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_else(|| "Untitled".to_string());

    let content = format!("# {heading}\n\n");
    fs::write(&target_path, content)
        .with_context(|| format!("Failed to write {}", target_path.display()))?;

    Ok((target_path, true))
}

/// Creates a real Markdown note on disk inside `root/folder/title.md`.
/// If `title` includes subdirectories (e.g. `Design/Unwritten Spec`), parent folders are created.
pub fn create_note_file(root: &Path, folder: &str, raw_title: &str) -> Result<PathBuf> {
    create_note_file_ex(root, folder, raw_title).map(|(path, _)| path)
}

/// Creates a new subdirectory inside `root/parent/name`.
pub fn create_folder_dir(root: &Path, parent: &str, name: &str) -> Result<PathBuf> {
    let cleaned = name.trim().replace('\\', "/").trim_matches('/').to_string();
    validate_rel_segments(&cleaned, "Folder name")?;
    if !parent.is_empty() {
        validate_rel_segments(&parent.replace('\\', "/"), "Parent folder")?;
    }
    let target = if parent.is_empty() {
        root.join(&cleaned)
    } else {
        root.join(parent).join(&cleaned)
    };
    if target.is_file() {
        bail!("A file already exists at {}", cleaned);
    }
    fs::create_dir_all(&target)
        .with_context(|| format!("Failed to create directory {}", target.display()))?;
    Ok(target)
}

/// Safely moves one or more files into the OS Trash (macOS) or Recycle Bin (Windows).
pub fn trash_paths(paths: &[PathBuf]) -> Result<usize> {
    let mut moved = 0usize;
    for path in paths {
        if path.exists() {
            trash::delete(path)
                .with_context(|| format!("Failed to move {} to Trash", path.display()))?;
            moved += 1;
        }
    }
    Ok(moved)
}

/// Starts a native OS filesystem watcher (`FSEvents` on macOS, `ReadDirectoryChangesW` on Windows).
/// Sends a unit signal over `tx` whenever non-ignored files under `root` change.
pub fn start_vault_watcher(
    root: &Path,
) -> Result<(RecommendedWatcher, mpsc::Receiver<()>)> {
    let canonical_root = fs::canonicalize(root).unwrap_or_else(|_| root.to_path_buf());
    let raw_root = root.to_path_buf();
    let (tx, rx) = mpsc::channel();
    let mut watcher = notify::recommended_watcher(move |res: notify::Result<Event>| {
        if let Ok(event) = res {
            // Ignore pure access/metadata noise
            if event.kind.is_access() {
                return;
            }
            // Ignore events touching only dotfiles (like `.rustidian-colors.json`) or ignored dirs
            let relevant = event.paths.is_empty()
                || event.paths.iter().any(|p| {
                    !should_ignore_watch_path(p, &canonical_root, &raw_root)
                });
            if relevant {
                let _ = tx.send(());
            }
        }
    })?;
    watcher.watch(root, RecursiveMode::Recursive)?;
    Ok((watcher, rx))
}

fn should_ignore_watch_path(path: &Path, canonical_root: &Path, raw_root: &Path) -> bool {
    let rel = path
        .strip_prefix(canonical_root)
        .or_else(|_| path.strip_prefix(raw_root));
    let Ok(rel) = rel else {
        return false;
    };
    for comp in rel.components() {
        if let std::path::Component::Normal(s) = comp {
            let name = s.to_string_lossy();
            if name.starts_with('.')
                || IGNORED_DIRS.contains(&name.as_ref())
                || drive::is_drive_temp_name(&name)
            {
                return true;
            }
        }
    }
    false
}

fn strip_markdown_ext(lower_path: &str) -> Option<&str> {
    lower_path
        .strip_suffix(".md")
        .or_else(|| lower_path.strip_suffix(".markdown"))
        .or_else(|| lower_path.strip_suffix(".mdx"))
}

/// Drains pending watcher notifications with a small check so bursts coalesce into one re-scan.
pub fn drain_watcher_ready(rx: &mpsc::Receiver<()>) -> bool {
    let mut changed = false;
    while rx.try_recv().is_ok() {
        changed = true;
    }
    changed
}

/// Resolves the default startup vault path (CLI arg -> bundled `sample-vault` -> current dir).
pub fn default_vault_path() -> PathBuf {
    if let Some(arg) = std::env::args().nth(1) {
        let p = PathBuf::from(arg);
        if p.is_dir() {
            return p;
        }
    }

    let manifest_sample = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("sample-vault");
    if manifest_sample.is_dir() {
        return manifest_sample;
    }

    if let Ok(cwd) = std::env::current_dir() {
        let local_sample = cwd.join("sample-vault");
        if local_sample.is_dir() {
            return local_sample;
        }
        return cwd;
    }

    PathBuf::from(".")
}

pub fn format_bytes(bytes: u64) -> String {
    const KB: f64 = 1024.0;
    const MB: f64 = KB * 1024.0;
    const GB: f64 = MB * 1024.0;
    let b = bytes as f64;
    if b < KB {
        format!("{bytes} B")
    } else if b < MB {
        format!("{:.1} KB", b / KB)
    } else if b < GB {
        format!("{:.1} MB", b / MB)
    } else {
        format!("{:.2} GB", b / GB)
    }
}

pub fn normalize_rel_path(path: &Path) -> String {
    path.components()
        .filter_map(|c| match c {
            std::path::Component::Normal(s) => Some(s.to_string_lossy().into_owned()),
            _ => None,
        })
        .collect::<Vec<_>>()
        .join("/")
}

fn parent_rel(rel: &str) -> String {
    match rel.rfind('/') {
        Some(idx) => rel[..idx].to_string(),
        None => String::new(),
    }
}

fn should_ignore(entry: &walkdir::DirEntry, root: &Path) -> bool {
    if entry.path() == root {
        return false;
    }
    let name = entry.file_name().to_string_lossy();
    if name.starts_with('.') || drive::is_drive_temp_name(&name) {
        return true;
    }
    if entry.file_type().is_dir() && IGNORED_DIRS.contains(&name.as_ref()) {
        return true;
    }
    false
}

/// Helper kept for debounce clarity when polling watcher on background ticks.
pub const WATCHER_POLL_INTERVAL: Duration = Duration::from_millis(450);

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scans_sample_vault_with_links_tags_and_unresolved() {
        let sample = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("sample-vault");
        let vault = VaultIndex::scan(&sample).expect("sample vault should scan cleanly");

        assert!(vault.files.len() >= 10, "expected >=10 files in sample vault");
        assert!(vault.folders.len() >= 4, "expected >=4 folders in sample vault");
        assert!(vault.total_wikilinks() >= 10, "expected resolved wikilinks");
        assert!(
            !vault.unresolved.is_empty(),
            "expected unresolved ghost links in sample vault"
        );
        assert!(vault.tags.contains_key("ui"));
        assert!(vault.tags.contains_key("rust"));

        let paper_rules = vault
            .file_by_rel_path("Design/Paper Rules.md")
            .expect("Paper Rules.md should exist");
        assert!(
            paper_rules
                .outgoing_links
                .iter()
                .any(|l| l.target == "Unwritten Spec" && l.target_file.is_none()),
            "Paper Rules should have unresolved link to Unwritten Spec"
        );
        assert!(
            !paper_rules.backlinks.is_empty(),
            "Paper Rules should have incoming backlinks"
        );
    }

    #[test]
    fn creates_note_in_temp_directory() {
        let dir = std::env::temp_dir().join(format!(
            "rustidian_test_{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();

        let (created, is_new) = create_note_file_ex(&dir, "Notes", "Quick Idea").unwrap();
        assert!(is_new);
        assert!(created.exists());
        let text = fs::read_to_string(&created).unwrap();
        assert!(text.starts_with("# Quick Idea"));

        // Creating an existing note distinguishes already-existing from newly created
        let (again, is_new_again) = create_note_file_ex(&dir, "Notes", "Quick Idea").unwrap();
        assert_eq!(again, created);
        assert!(!is_new_again);

        // Nested subpath inside an explicit folder stays inside that folder
        let nested = create_note_file(&dir, "Notes", "Sub/Idea").unwrap();
        assert_eq!(nested, dir.join("Notes/Sub/Idea.md"));

        // Rejects hidden dotfiles, traversal, and illegal chars
        assert!(create_note_file(&dir, "", ".hidden").is_err());
        assert!(create_note_file(&dir, "", ".md").is_err());
        assert!(create_note_file(&dir, "", "../escape").is_err());
        assert!(create_folder_dir(&dir, "", ".secret").is_err());
        assert!(create_folder_dir(&dir, "", "a/../b").is_err());
        // Allows double-dots inside normal note titles
        let ellipsis = create_note_file(&dir, "", "Notes...Draft").unwrap();
        assert!(ellipsis.exists());

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn scans_oversized_text_file_with_capped_preview_instead_of_empty() {
        let dir = std::env::temp_dir().join(format!(
            "rustidian_large_test_{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();

        // > 512 KiB markdown file with multibyte UTF-8 characters near the boundary
        let mut big = String::from("# Big Vietnamese Note\n\n");
        while big.len() < (MAX_READ_BYTES as usize) + 4096 {
            big.push_str("Giấy UI giữ góc vuông và nét đứt rõ ràng.\n");
        }
        fs::write(dir.join("Big.md"), &big).unwrap();

        let vault = VaultIndex::scan(&dir).unwrap();
        let entry = vault.file_by_rel_path("Big.md").unwrap();
        assert!(!entry.is_binary, "large UTF-8 file should remain text");
        assert_eq!(entry.title, "Big Vietnamese Note");
        assert!(
            !entry.preview_lines.is_empty(),
            "large text file should populate capped preview lines"
        );

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn resolves_self_links_case_insensitive_md_and_ambiguous_stems() {
        let dir = std::env::temp_dir().join(format!(
            "rustidian_links_test_{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join("A")).unwrap();
        fs::create_dir_all(dir.join("B")).unwrap();

        // Self-link with heading anchor should NOT be flagged as broken; uppercase .MD should resolve;
        // ambiguous `Index` should prefer same folder `A/Index.md` over `B/Index.md`;
        // explicit missing path `Missing/Index` should remain unresolved instead of matching `A/Index.md`.
        fs::write(
            dir.join("A/Start.md"),
            "Self [[Start#Top]], ext [[Target.MD]], local [[Index]], missing [[Missing/Index]].\n",
        )
        .unwrap();
        fs::write(dir.join("A/Index.md"), "# A Index\n").unwrap();
        fs::write(dir.join("B/Index.md"), "# B Index\n").unwrap();
        fs::write(dir.join("Target.md"), "# Target\n").unwrap();

        let vault = VaultIndex::scan(&dir).unwrap();
        let start = vault.file_by_rel_path("A/Start.md").unwrap();
        let a_index = vault.file_by_rel_path("A/Index.md").unwrap().id;
        let target = vault.file_by_rel_path("Target.md").unwrap().id;

        assert_eq!(start.broken_link_count(), 1, "only Missing/Index should be broken");
        assert!(start
            .outgoing_links
            .iter()
            .any(|l| l.target == "Target.MD" && l.target_file == Some(target)));
        assert!(start
            .outgoing_links
            .iter()
            .any(|l| l.target == "Index" && l.target_file == Some(a_index)));
        assert!(start
            .outgoing_links
            .iter()
            .any(|l| l.target == "Missing/Index" && l.target_file.is_none()));
        assert!(
            !vault.unresolved.iter().any(|u| u.key == "start"),
            "self-link must never appear as unresolved"
        );

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn watcher_ignores_dotfiles_and_ignored_dirs_under_vault_only() {
        let root = PathBuf::from("/tmp/.hidden-parent/my-vault");
        assert!(should_ignore_watch_path(
            &root.join(".rustidian-colors.json"),
            &root,
            &root
        ));
        assert!(should_ignore_watch_path(
            &root.join(".rustidian-drive-sync.json"),
            &root,
            &root
        ));
        assert!(should_ignore_watch_path(&root.join("desktop.ini"), &root, &root));
        assert!(should_ignore_watch_path(
            &root.join(".tmp.driveupload/1234"),
            &root,
            &root
        ));
        assert!(should_ignore_watch_path(&root.join(".git/index"), &root, &root));
        assert!(should_ignore_watch_path(&root.join("target/debug/bin"), &root, &root));
        assert!(!should_ignore_watch_path(&root.join("Notes/Idea.md"), &root, &root));
    }

    #[test]
    fn scanner_ignores_drive_temp_files_and_keeps_gdoc_as_non_text_stub() {
        let dir = std::env::temp_dir().join(format!(
            "rustidian_drive_scan_test_{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join(".tmp.driveupload")).unwrap();
        fs::write(dir.join(".tmp.driveupload/temp.bin"), b"tmp").unwrap();
        fs::write(dir.join("desktop.ini"), b"[.ShellClassInfo]\n").unwrap();
        fs::write(
            dir.join("Roadmap.gdoc"),
            r#"{"url":"https://docs.google.com/document/d/abc123/edit"}"#,
        )
        .unwrap();

        let vault = VaultIndex::scan(&dir).unwrap();
        assert_eq!(vault.files.len(), 1);
        let gdoc = vault.file_by_rel_path("Roadmap.gdoc").unwrap();
        assert!(gdoc.is_binary, ".gdoc stub should be scanned as non-text workspace stub");
        assert!(!gdoc.is_markdown);

        let _ = fs::remove_dir_all(&dir);
    }
}
