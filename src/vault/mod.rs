pub mod parser;
pub mod search;

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fs;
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
            let is_text_ext = is_markdown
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
                );

            let mut is_binary = !is_text_ext;
            let mut title = stem.clone();
            let mut excerpt = String::new();
            let mut word_count = 0usize;
            let mut headings = Vec::new();
            let mut tags = Vec::new();
            let mut raw_links = Vec::new();
            let mut preview_lines = Vec::new();

            if is_text_ext && size_bytes <= MAX_READ_BYTES {
                if let Ok(bytes) = fs::read(&abs_path) {
                    if let Ok(text) = String::from_utf8(bytes) {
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
                            preview_lines = text.lines().take(120).map(|l| l.to_string()).collect();
                            excerpt = preview_lines
                                .iter()
                                .find(|l| !l.trim().is_empty())
                                .cloned()
                                .unwrap_or_default();
                            if excerpt.chars().count() > 140 {
                                excerpt = format!("{}...", excerpt.chars().take(137).collect::<String>());
                            }
                        }
                    } else {
                        is_binary = true;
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

        // Deterministic sort by relative path
        raw_files.sort_by(|(a, _), (b, _)| a.rel_path.to_lowercase().cmp(&b.rel_path.to_lowercase()));

        // Assign stable indices and build lookup tables for Obsidian-style link resolution
        let mut by_rel_lower: HashMap<String, usize> = HashMap::new();
        let mut by_rel_no_ext: HashMap<String, usize> = HashMap::new();
        let mut by_stem_lower: HashMap<String, Vec<usize>> = HashMap::new();

        for (id, (file, _)) in raw_files.iter_mut().enumerate() {
            file.id = id;
            let rel_lower = file.rel_path.to_lowercase();
            by_rel_lower.insert(rel_lower.clone(), id);
            if let Some(stripped) = rel_lower.strip_suffix(".md") {
                by_rel_no_ext.insert(stripped.to_string(), id);
            }
            by_stem_lower
                .entry(file.stem.to_lowercase())
                .or_default()
                .push(id);
        }

        let mut files: Vec<FileEntry> = Vec::with_capacity(raw_files.len());
        let mut backlinks_map: Vec<BTreeSet<usize>> = vec![BTreeSet::new(); raw_files.len()];
        let mut unresolved_map: BTreeMap<String, (String, BTreeSet<usize>)> = BTreeMap::new();
        let mut tags_map: BTreeMap<String, Vec<usize>> = BTreeMap::new();

        for (mut file, raw_links) in raw_files {
            let source_id = file.id;

            for tag in &file.tags {
                tags_map.entry(tag.clone()).or_default().push(source_id);
            }

            let mut seen_targets = BTreeSet::new();
            for raw in raw_links {
                let normalized = raw.target.replace('\\', "/");
                let key = normalized
                    .trim_matches('/')
                    .strip_suffix(".md")
                    .unwrap_or(normalized.trim_matches('/'))
                    .to_lowercase();

                let resolved = by_rel_lower
                    .get(&normalized.to_lowercase())
                    .copied()
                    .or_else(|| by_rel_no_ext.get(&key).copied())
                    .or_else(|| {
                        let stem_key = key.rsplit('/').next().unwrap_or(&key);
                        by_stem_lower.get(stem_key).and_then(|candidates| {
                            // Prefer file in same folder if ambiguous, else shortest rel_path
                            candidates.iter().copied().min_by_key(|&cid| {
                                (cid == source_id, key.len())
                            })
                        })
                    });

                // Avoid self-loop clutter
                let target_file = resolved.filter(|&cid| cid != source_id);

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
        self.files
            .iter()
            .filter(|f| f.resolved_link_count() == 0 && f.backlinks.is_empty())
            .count()
    }
}

/// Creates a real Markdown note on disk inside `root/folder/title.md`.
/// If `title` includes subdirectories (e.g. `Design/Unwritten Spec`), parent folders are created.
pub fn create_note_file(root: &Path, folder: &str, raw_title: &str) -> Result<PathBuf> {
    let cleaned = raw_title
        .trim()
        .replace('\\', "/")
        .trim_matches('/')
        .to_string();
    if cleaned.is_empty() {
        bail!("Note name cannot be empty");
    }
    if cleaned.contains("..") {
        bail!("Invalid path component '..'");
    }

    let rel_with_ext = if cleaned.to_ascii_lowercase().ends_with(".md") {
        cleaned.clone()
    } else {
        format!("{cleaned}.md")
    };

    let target_path = if folder.is_empty() || cleaned.contains('/') {
        root.join(&rel_with_ext)
    } else {
        root.join(folder).join(&rel_with_ext)
    };

    if target_path.exists() {
        return Ok(target_path);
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

    Ok(target_path)
}

/// Creates a new subdirectory inside `root/parent/name`.
pub fn create_folder_dir(root: &Path, parent: &str, name: &str) -> Result<PathBuf> {
    let cleaned = name.trim().replace('\\', "/").trim_matches('/').to_string();
    if cleaned.is_empty() || cleaned.contains("..") {
        bail!("Invalid folder name");
    }
    let target = if parent.is_empty() {
        root.join(&cleaned)
    } else {
        root.join(parent).join(&cleaned)
    };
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
/// Sends a unit signal over `tx` whenever files under `root` change.
pub fn start_vault_watcher(
    root: &Path,
) -> Result<(RecommendedWatcher, mpsc::Receiver<()>)> {
    let (tx, rx) = mpsc::channel();
    let mut watcher = notify::recommended_watcher(move |res: notify::Result<Event>| {
        if let Ok(event) = res {
            // Ignore pure access/metadata noise
            if !event.kind.is_access() {
                let _ = tx.send(());
            }
        }
    })?;
    watcher.watch(root, RecursiveMode::Recursive)?;
    Ok((watcher, rx))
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
    if name.starts_with('.') {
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

        let created = create_note_file(&dir, "Notes", "Quick Idea").unwrap();
        assert!(created.exists());
        let text = fs::read_to_string(&created).unwrap();
        assert!(text.starts_with("# Quick Idea"));

        let _ = fs::remove_dir_all(&dir);
    }
}
