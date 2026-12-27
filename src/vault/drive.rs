use std::collections::HashSet;
use std::fmt;
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, anyhow};
use serde::{Deserialize, Serialize};

/// Official Google Drive for Desktop installer URL for zero-OAuth local mount setup.
pub const GOOGLE_DRIVE_DOWNLOAD_URL: &str = "https://www.google.com/drive/download/";

/// Maximum immediate subfolders surfaced per detected cloud drive for 1-click connection.
pub const MAX_DRIVE_SUBFOLDERS: usize = 12;

/// Maximum unique recent vault/drive locations persisted in `locations.json`.
pub const MAX_RECENT_LOCATIONS: usize = 8;

/// Safety cap for reading tiny `.gdoc`/`.gsheet`/`.gslides` JSON stub files.
const MAX_WORKSPACE_STUB_BYTES: u64 = 16 * 1024;

/// Safety bound when scanning immediate children of a cloud drive root.
const MAX_ROOT_SCAN_ENTRIES: usize = 4096;

/// Supported zero-friction desktop cloud storage providers.
/// Variant order defines display priority (`GoogleDrive` always sorts first).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub enum CloudProvider {
    GoogleDrive,
    ICloudDrive,
    OneDrive,
    Dropbox,
}

impl CloudProvider {
    pub const fn label(self) -> &'static str {
        match self {
            CloudProvider::GoogleDrive => "Google Drive",
            CloudProvider::ICloudDrive => "iCloud Drive",
            CloudProvider::OneDrive => "OneDrive",
            CloudProvider::Dropbox => "Dropbox",
        }
    }

    pub const fn short_label(self) -> &'static str {
        match self {
            CloudProvider::GoogleDrive => "Google Drive",
            CloudProvider::ICloudDrive => "iCloud",
            CloudProvider::OneDrive => "OneDrive",
            CloudProvider::Dropbox => "Dropbox",
        }
    }

    /// Semantic categorical accent color matching Rustidian's Material 3 / Perplexity palette.
    pub const fn accent_hex(self) -> u32 {
        match self {
            CloudProvider::GoogleDrive => 0x1a73e8,
            CloudProvider::ICloudDrive => 0x0f766e,
            CloudProvider::OneDrive => 0x3f51b5,
            CloudProvider::Dropbox => 0x7627bb,
        }
    }
}

impl fmt::Display for CloudProvider {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.label())
    }
}

/// An immediate non-hidden child directory inside a detected cloud drive root.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DriveSubfolder {
    pub name: String,
    pub path: PathBuf,
}

/// A locally mounted cloud storage drive discovered without OAuth or API keys.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DetectedDrive {
    pub provider: CloudProvider,
    pub account: String,
    pub label: String,
    pub root_path: PathBuf,
    pub subfolders: Vec<DriveSubfolder>,
}

/// A recently opened vault or cloud drive location persisted across launches.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SavedLocation {
    pub name: String,
    pub path: PathBuf,
    #[serde(default)]
    pub provider: Option<CloudProvider>,
}

/// Persisted list of up to [`MAX_RECENT_LOCATIONS`] (8) unique vault/drive paths.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct RecentLocations {
    #[serde(default)]
    pub locations: Vec<SavedLocation>,
}

impl RecentLocations {
    /// Loads recent locations from the platform config path, returning an empty list on error.
    pub fn load() -> Self {
        locations_file_path()
            .map(|p| Self::load_from(&p))
            .unwrap_or_default()
    }

    /// Loads recent locations from an explicit JSON file path.
    pub fn load_from(file_path: &Path) -> Self {
        let Ok(raw) = fs::read_to_string(file_path) else {
            return Self::default();
        };
        let mut parsed: Self = serde_json::from_str(&raw).unwrap_or_default();
        parsed.dedup_and_truncate();
        parsed
    }

    pub fn locations(&self) -> &[SavedLocation] {
        &self.locations
    }

    pub fn is_empty(&self) -> bool {
        self.locations.is_empty()
    }

    pub fn len(&self) -> usize {
        self.locations.len()
    }

    /// Records a vault or drive location at the front of the list, deduplicating by path
    /// and keeping at most [`MAX_RECENT_LOCATIONS`] (8) entries.
    pub fn record(
        &mut self,
        path: impl Into<PathBuf>,
        name: impl Into<String>,
        provider: Option<CloudProvider>,
    ) {
        let raw_path = path.into();
        let normalized_path = canonicalize_or_keep(raw_path);
        let raw_name = name.into();
        let trimmed_name = raw_name.trim();
        let display_name = if trimmed_name.is_empty() {
            normalized_path
                .file_name()
                .map(|s| s.to_string_lossy().into_owned())
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| normalized_path.display().to_string())
        } else {
            trimmed_name.to_string()
        };

        let resolved_provider = provider.or_else(|| infer_cloud_provider(&normalized_path));
        self.locations
            .retain(|existing| !paths_match(&existing.path, &normalized_path));
        self.locations.insert(
            0,
            SavedLocation {
                name: display_name,
                path: normalized_path,
                provider: resolved_provider,
            },
        );
        self.locations.truncate(MAX_RECENT_LOCATIONS);
    }

    /// Removes a location matching `path`. Returns `true` if an entry was removed.
    pub fn remove(&mut self, path: &Path) -> bool {
        let target = canonicalize_or_keep(path.to_path_buf());
        let before = self.locations.len();
        self.locations
            .retain(|existing| !paths_match(&existing.path, path) && !paths_match(&existing.path, &target));
        self.locations.len() != before
    }

    /// Persists recent locations to the platform OS config directory.
    pub fn save(&self) -> Result<()> {
        let path = locations_file_path()
            .ok_or_else(|| anyhow!("Could not determine OS config directory for locations.json"))?;
        self.save_to(&path)
    }

    /// Persists recent locations to an explicit JSON file path.
    pub fn save_to(&self, file_path: &Path) -> Result<()> {
        if let Some(parent) = file_path.parent() {
            fs::create_dir_all(parent).with_context(|| {
                format!("Failed to create config directory {}", parent.display())
            })?;
        }
        let json = serde_json::to_string_pretty(self)?;
        let tmp_path = file_path.with_extension("json.tmp");
        if fs::write(&tmp_path, &json).is_ok() && fs::rename(&tmp_path, file_path).is_ok() {
            return Ok(());
        }
        let _ = fs::remove_file(&tmp_path);
        fs::write(file_path, json)
            .with_context(|| format!("Failed to write {}", file_path.display()))?;
        Ok(())
    }

    fn dedup_and_truncate(&mut self) {
        let mut seen: HashSet<String> = HashSet::new();
        self.locations.retain(|loc| {
            let key = normalized_path_key(&loc.path);
            !key.is_empty() && seen.insert(key)
        });
        self.locations.truncate(MAX_RECENT_LOCATIONS);
    }
}

/// Parsed browser link from a Google Drive for Desktop `.gdoc`/`.gsheet`/`.gslides` JSON stub.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GoogleWorkspaceLink {
    pub kind: &'static str,
    pub url: String,
}

/// Returns the OS-appropriate config path for `locations.json`:
/// - macOS: `~/Library/Application Support/rustidian/locations.json`
/// - Windows: `%APPDATA%\rustidian\locations.json`
/// - Fallback: `~/.config/rustidian/locations.json`
pub fn locations_file_path() -> Option<PathBuf> {
    #[cfg(target_os = "macos")]
    {
        if let Some(home) = home_dir() {
            return Some(
                home.join("Library")
                    .join("Application Support")
                    .join("rustidian")
                    .join("locations.json"),
            );
        }
    }

    #[cfg(target_os = "windows")]
    {
        if let Some(appdata) = std::env::var_os("APPDATA") {
            if !appdata.is_empty() {
                return Some(
                    PathBuf::from(appdata)
                        .join("rustidian")
                        .join("locations.json"),
                );
            }
        }
        if let Some(home) = home_dir() {
            return Some(
                home.join("AppData")
                    .join("Roaming")
                    .join("rustidian")
                    .join("locations.json"),
            );
        }
    }

    if let Some(xdg) = std::env::var_os("XDG_CONFIG_HOME") {
        if !xdg.is_empty() {
            return Some(PathBuf::from(xdg).join("rustidian").join("locations.json"));
        }
    }
    home_dir().map(|home| home.join(".config").join("rustidian").join("locations.json"))
}

/// Auto-discovers locally mounted Google Drive, iCloud Drive, OneDrive, and Dropbox roots
/// on macOS & Windows without OAuth or API configuration.
///
/// Always sorts `CloudProvider::GoogleDrive` entries first and guards all filesystem calls
/// gracefully against permission errors or unmounted cloud volumes.
pub fn detect_cloud_drives() -> Vec<DetectedDrive> {
    #[cfg(target_os = "macos")]
    {
        let home = home_dir();
        let cloud_storage = home.as_ref().map(|h| h.join("Library").join("CloudStorage"));
        let icloud_dir = home.as_ref().map(|h| {
            h.join("Library")
                .join("Mobile Documents")
                .join("com~apple~CloudDocs")
        });
        let legacy_dropbox = home.as_ref().map(|h| h.join("Dropbox"));
        let legacy_gdrive = PathBuf::from("/Volumes/GoogleDrive");

        detect_cloud_drives_in(
            cloud_storage.as_deref(),
            icloud_dir.as_deref(),
            Some(legacy_gdrive.as_path()),
            legacy_dropbox.as_deref(),
        )
    }

    #[cfg(target_os = "windows")]
    {
        let mut drives = Vec::new();

        // 1. Google Drive for Desktop virtual drive letters (D:\..Z:\)
        for letter in 'D'..='Z' {
            let account = format!("{letter}: Drive");
            let my_drive = PathBuf::from(format!("{letter}:\\My Drive"));
            if my_drive.is_dir() {
                push_detected_drive(
                    &mut drives,
                    CloudProvider::GoogleDrive,
                    account.clone(),
                    "My Drive".to_string(),
                    my_drive,
                );
            }
            let shared_drives = PathBuf::from(format!("{letter}:\\Shared drives"));
            if shared_drives.is_dir() {
                push_detected_drive(
                    &mut drives,
                    CloudProvider::GoogleDrive,
                    account,
                    "Shared drives".to_string(),
                    shared_drives,
                );
            }
        }

        // 2. Profile-based mounts (%USERPROFILE%\Google Drive, OneDrive*, Dropbox, iCloudDrive)
        if let Some(home) = home_dir() {
            let gdrive_profile = home.join("Google Drive");
            if gdrive_profile.is_dir() {
                scan_google_drive_mount_dir(&gdrive_profile, "Google Drive", &mut drives);
            }

            let my_drive_profile = home.join("My Drive");
            if my_drive_profile.is_dir() {
                push_detected_drive(
                    &mut drives,
                    CloudProvider::GoogleDrive,
                    "Google Drive".to_string(),
                    "My Drive".to_string(),
                    my_drive_profile,
                );
            }

            let onedrive_default = home.join("OneDrive");
            if onedrive_default.is_dir() {
                push_detected_drive(
                    &mut drives,
                    CloudProvider::OneDrive,
                    "Personal".to_string(),
                    "OneDrive".to_string(),
                    onedrive_default,
                );
            }

            if let Ok(entries) = fs::read_dir(&home) {
                for entry in entries.take(MAX_ROOT_SCAN_ENTRIES).flatten() {
                    let name = entry.file_name().to_string_lossy().into_owned();
                    if name == "OneDrive" || name.starts_with('.') {
                        continue;
                    }
                    if let Some(account) = parse_onedrive_account(&name) {
                        let path = entry.path();
                        if is_readable_dir(&entry, &path) {
                            push_detected_drive(
                                &mut drives,
                                CloudProvider::OneDrive,
                                account,
                                "OneDrive".to_string(),
                                path,
                            );
                        }
                    }
                }
            }

            let dropbox_dir = home.join("Dropbox");
            if dropbox_dir.is_dir() {
                push_detected_drive(
                    &mut drives,
                    CloudProvider::Dropbox,
                    "Personal".to_string(),
                    "Dropbox".to_string(),
                    dropbox_dir,
                );
            }

            let icloud_dir = home.join("iCloudDrive");
            if icloud_dir.is_dir() {
                push_detected_drive(
                    &mut drives,
                    CloudProvider::ICloudDrive,
                    String::new(),
                    "iCloud Drive".to_string(),
                    icloud_dir,
                );
            }
        }

        // Check OneDrive environment variables (OneDriveCommercial, OneDriveConsumer, OneDrive)
        for env_key in ["OneDriveCommercial", "OneDriveConsumer", "OneDrive"] {
            if let Some(val) = std::env::var_os(env_key) {
                let path = PathBuf::from(val);
                if path.is_dir() {
                    let account = path
                        .file_name()
                        .and_then(|n| parse_onedrive_account(&n.to_string_lossy()))
                        .unwrap_or_else(|| "Personal".to_string());
                    push_detected_drive(
                        &mut drives,
                        CloudProvider::OneDrive,
                        account,
                        "OneDrive".to_string(),
                        path,
                    );
                }
            }
        }

        dedup_and_sort_drives(&mut drives);
        drives
    }

    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    {
        let mut drives = Vec::new();
        if let Some(home) = home_dir() {
            let gdrive = home.join("Google Drive");
            if gdrive.is_dir() {
                scan_google_drive_mount_dir(&gdrive, "Google Drive", &mut drives);
            }
            let onedrive = home.join("OneDrive");
            if onedrive.is_dir() {
                push_detected_drive(
                    &mut drives,
                    CloudProvider::OneDrive,
                    "Personal".to_string(),
                    "OneDrive".to_string(),
                    onedrive,
                );
            }
            let dropbox = home.join("Dropbox");
            if dropbox.is_dir() {
                push_detected_drive(
                    &mut drives,
                    CloudProvider::Dropbox,
                    "Personal".to_string(),
                    "Dropbox".to_string(),
                    dropbox,
                );
            }
        }
        dedup_and_sort_drives(&mut drives);
        drives
    }
}

/// Testable directory-based cloud drive discovery helper (used by macOS discovery & unit tests).
pub fn detect_cloud_drives_in(
    cloud_storage_dir: Option<&Path>,
    icloud_dir: Option<&Path>,
    legacy_gdrive_volume: Option<&Path>,
    legacy_dropbox_dir: Option<&Path>,
) -> Vec<DetectedDrive> {
    let mut drives = Vec::new();

    if let Some(cs_dir) = cloud_storage_dir {
        scan_cloud_storage_dir(cs_dir, &mut drives);
    }

    if let Some(legacy_root) = legacy_gdrive_volume {
        if legacy_root.is_dir() {
            let my_drive = legacy_root.join("My Drive");
            if my_drive.is_dir() {
                push_detected_drive(
                    &mut drives,
                    CloudProvider::GoogleDrive,
                    "Mounted Volume".to_string(),
                    "My Drive".to_string(),
                    my_drive,
                );
            }
            let shared_drives = legacy_root.join("Shared drives");
            if shared_drives.is_dir() {
                push_detected_drive(
                    &mut drives,
                    CloudProvider::GoogleDrive,
                    "Mounted Volume".to_string(),
                    "Shared drives".to_string(),
                    shared_drives,
                );
            }
        }
    }

    if let Some(icloud) = icloud_dir {
        if icloud.is_dir() {
            push_detected_drive(
                &mut drives,
                CloudProvider::ICloudDrive,
                String::new(),
                "iCloud Drive".to_string(),
                icloud.to_path_buf(),
            );
        }
    }

    if let Some(dropbox) = legacy_dropbox_dir {
        if dropbox.is_dir() {
            push_detected_drive(
                &mut drives,
                CloudProvider::Dropbox,
                "Personal".to_string(),
                "Dropbox".to_string(),
                dropbox.to_path_buf(),
            );
        }
    }

    dedup_and_sort_drives(&mut drives);
    drives
}

/// Extracts the account name from a macOS CloudStorage directory like `GoogleDrive-alice@gmail.com`.
pub fn parse_google_drive_account(dir_name: &str) -> Option<String> {
    let rest = dir_name.strip_prefix("GoogleDrive-")?;
    let trimmed = rest.trim();
    if trimmed.is_empty() {
        Some("Google Drive".to_string())
    } else {
        Some(trimmed.to_string())
    }
}

/// Extracts the account/organization label from `OneDrive`, `OneDrive-Personal`, or `OneDrive - Acme`.
pub fn parse_onedrive_account(dir_name: &str) -> Option<String> {
    let rest = dir_name.strip_prefix("OneDrive")?;
    if rest.is_empty() {
        return Some("Personal".to_string());
    }
    let first = rest.chars().next()?;
    if !matches!(first, '-' | ' ' | '_' | '(') {
        return None;
    }
    let cleaned = rest
        .trim_matches(|c: char| matches!(c, '-' | ' ' | '_' | '(' | ')'))
        .trim();
    if cleaned.is_empty() {
        Some("Personal".to_string())
    } else {
        Some(cleaned.to_string())
    }
}

/// Extracts the account/team label from `Dropbox`, `Dropbox-Personal`, or `Dropbox (Team)`.
pub fn parse_dropbox_account(dir_name: &str) -> Option<String> {
    let rest = dir_name.strip_prefix("Dropbox")?;
    if rest.is_empty() {
        return Some("Personal".to_string());
    }
    let first = rest.chars().next()?;
    if !matches!(first, '-' | ' ' | '_' | '(') {
        return None;
    }
    let cleaned = rest
        .trim_matches(|c: char| matches!(c, '-' | ' ' | '_' | '(' | ')'))
        .trim();
    if cleaned.is_empty() {
        Some("Personal".to_string())
    } else {
        Some(cleaned.to_string())
    }
}

/// Lists up to `limit` immediate non-hidden child directories inside `root`, sorted alphabetically.
/// Uses `DirEntry::file_type()` so cloud FileProvider directories are listed without downloading files.
pub fn list_immediate_subfolders(root: &Path, limit: usize) -> Vec<DriveSubfolder> {
    if limit == 0 {
        return Vec::new();
    }
    let Ok(entries) = fs::read_dir(root) else {
        return Vec::new();
    };

    let mut folders = Vec::new();
    for entry in entries.take(MAX_ROOT_SCAN_ENTRIES) {
        let Ok(entry) = entry else {
            continue;
        };
        let name = entry.file_name().to_string_lossy().into_owned();
        if name.is_empty() || name.starts_with('.') || is_drive_temp_name(&name) {
            continue;
        }
        let upper = name.to_ascii_uppercase();
        if upper == "$RECYCLE.BIN" || upper == "SYSTEM VOLUME INFORMATION" {
            continue;
        }
        let path = entry.path();
        if !is_readable_dir(&entry, &path) {
            continue;
        }
        folders.push(DriveSubfolder {
            name,
            path: canonicalize_or_keep(path),
        });
    }

    folders.sort_by(|a, b| {
        a.name
            .to_lowercase()
            .cmp(&b.name.to_lowercase())
            .then_with(|| a.name.cmp(&b.name))
    });
    folders.truncate(limit);
    folders
}

/// Detects temporary/system artifacts produced by Google Drive for Desktop and OS shells
/// so the vault indexer and watcher can ignore them cleanly.
pub fn is_drive_temp_name(name: &str) -> bool {
    if name == "Icon\r" {
        return true;
    }
    let lower = name.to_ascii_lowercase();
    lower.starts_with(".tmp.driveupload")
        || lower.starts_with(".tmp.drivedownload")
        || matches!(
            lower.as_str(),
            "desktop.ini"
                | ".ds_store"
                | "thumbs.db"
                | ".shortcut-targets-by-id"
                | ".file-revisions-by-id"
        )
}

/// Returns `true` if the lowercase extension (without leading dot) is a Google Workspace stub.
pub fn is_google_workspace_ext(ext: &str) -> bool {
    google_workspace_kind_for_ext(ext).is_some()
}

/// Maps a Google Workspace stub extension (e.g. `"gdoc"`, `"gsheet"`, `"gslides"`) to its human label.
pub fn google_workspace_kind_for_ext(ext: &str) -> Option<&'static str> {
    workspace_spec_for_ext(ext).map(|(kind, _)| kind)
}

/// Parses a Google Drive for Desktop stub file (`.gdoc`, `.gsheet`, `.gslides`, `.gdraw`, `.gform`)
/// and extracts the real browser URL and Google Workspace document type label.
pub fn parse_google_workspace_stub(path: &Path) -> Option<GoogleWorkspaceLink> {
    let ext = path.extension()?.to_string_lossy().to_ascii_lowercase();
    if !is_google_workspace_ext(&ext) {
        return None;
    }
    let mut file = fs::File::open(path).ok()?;
    let mut raw = String::new();
    file.by_ref()
        .take(MAX_WORKSPACE_STUB_BYTES)
        .read_to_string(&mut raw)
        .ok()?;
    parse_google_workspace_json(&ext, &raw)
}

/// Pure JSON parser for Google Workspace stub payloads (`"url"` or `"doc_id"` + optional `"resource_key"`).
pub fn parse_google_workspace_json(ext: &str, raw_json: &str) -> Option<GoogleWorkspaceLink> {
    let (kind, url_segment) = workspace_spec_for_ext(ext)?;
    let trimmed = raw_json.strip_prefix('\u{feff}').unwrap_or(raw_json).trim();
    if trimmed.is_empty() {
        return None;
    }

    let val: serde_json::Value = serde_json::from_str(trimmed).ok()?;
    let obj = val.as_object()?;

    // 1. Prefer explicit `url` field when it is a safe http/https URL
    if let Some(url) = obj.get("url").and_then(|v| v.as_str()).map(str::trim) {
        if is_safe_http_url(url) {
            return Some(GoogleWorkspaceLink {
                kind,
                url: url.to_string(),
            });
        }
    }

    // 2. Otherwise synthesize canonical Google Docs/Sheets/Slides/Drawings/Forms URL from `doc_id`
    let doc_id = obj
        .get("doc_id")
        .or_else(|| obj.get("id"))
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|id| is_safe_drive_token(id))?;

    let mut url = format!("https://docs.google.com/{url_segment}/d/{doc_id}/edit");
    if let Some(rk) = obj
        .get("resource_key")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|rk| is_safe_drive_token(rk))
    {
        url.push_str("?resourcekey=");
        url.push_str(rk);
    }

    Some(GoogleWorkspaceLink { kind, url })
}

/// Infers the cloud provider for any path (including nested subfolders) purely from its path components.
pub fn infer_cloud_provider(path: &Path) -> Option<CloudProvider> {
    let raw = path.to_string_lossy();
    let normalized = raw.replace('\\', "/");
    let segments: Vec<&str> = normalized
        .split('/')
        .filter(|s| !s.is_empty())
        .collect();

    for (idx, seg) in segments.iter().enumerate() {
        let lower = seg.to_ascii_lowercase();
        if parse_google_drive_account(seg).is_some()
            || lower.starts_with("googledrive-")
            || lower == "google drive"
            || (lower == "googledrive"
                && idx > 0
                && segments[idx - 1].eq_ignore_ascii_case("volumes"))
        {
            return Some(CloudProvider::GoogleDrive);
        }
        // Windows virtual Google Drive letter root: e.g. `G:/My Drive/...` or `G:/Shared drives/...`
        if idx == 1
            && segments[0].len() == 2
            && segments[0].as_bytes()[0].is_ascii_alphabetic()
            && segments[0].as_bytes()[1] == b':'
            && matches!(lower.as_str(), "my drive" | "shared drives")
        {
            return Some(CloudProvider::GoogleDrive);
        }
        if lower == "com~apple~clouddocs" || lower == "iclouddrive" {
            return Some(CloudProvider::ICloudDrive);
        }
        if parse_onedrive_account(seg).is_some() {
            return Some(CloudProvider::OneDrive);
        }
        if parse_dropbox_account(seg).is_some() {
            return Some(CloudProvider::Dropbox);
        }
    }

    None
}

/// Formats a filesystem path compactly by replacing the user's home directory prefix with `~`.
pub fn shorten_home_path(path: &Path) -> String {
    if let Some(home) = home_dir() {
        if let Ok(rel) = path.strip_prefix(&home) {
            let rel_str = rel.to_string_lossy();
            if rel_str.is_empty() {
                return "~".to_string();
            }
            let sep = if cfg!(target_os = "windows") { '\\' } else { '/' };
            return format!("~{sep}{rel_str}");
        }
    }
    path.display().to_string()
}

/// Pure in-memory path equality helper (no disk I/O; safe to call during UI render).
pub fn paths_match(a: &Path, b: &Path) -> bool {
    a == b || normalized_path_key(a) == normalized_path_key(b)
}

/// Returns `true` if `child` is strictly inside `parent` (pure in-memory, no disk I/O).
pub fn path_is_within(child: &Path, parent: &Path) -> bool {
    let child_key = normalized_path_key(child);
    let parent_key = normalized_path_key(parent);
    if child_key.is_empty() || parent_key.is_empty() || child_key == parent_key {
        return false;
    }
    child_key
        .strip_prefix(&parent_key)
        .is_some_and(|rest| rest.starts_with('/'))
}

// ── Internal Helpers ─────────────────────────────────────────────────────────

fn workspace_spec_for_ext(ext: &str) -> Option<(&'static str, &'static str)> {
    match ext.to_ascii_lowercase().as_str() {
        "gdoc" => Some(("Google Doc", "document")),
        "gsheet" => Some(("Google Sheet", "spreadsheets")),
        "gslides" => Some(("Google Slides", "presentation")),
        "gdraw" => Some(("Google Drawings", "drawings")),
        "gform" => Some(("Google Form", "forms")),
        _ => None,
    }
}

fn is_safe_http_url(url: &str) -> bool {
    (url.starts_with("https://") || url.starts_with("http://"))
        && url.len() > 10
        && !url.chars().any(|c| c.is_whitespace() || c.is_control())
}

fn is_safe_drive_token(token: &str) -> bool {
    !token.is_empty()
        && token.len() <= 256
        && token
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

fn scan_cloud_storage_dir(cloud_storage: &Path, out: &mut Vec<DetectedDrive>) {
    let Ok(entries) = fs::read_dir(cloud_storage) else {
        return;
    };

    for entry in entries.take(MAX_ROOT_SCAN_ENTRIES) {
        let Ok(entry) = entry else {
            continue;
        };
        let name = entry.file_name().to_string_lossy().into_owned();
        if name.is_empty() || name.starts_with('.') || is_drive_temp_name(&name) {
            continue;
        }
        let path = entry.path();
        if !is_readable_dir(&entry, &path) {
            continue;
        }

        if let Some(account) = parse_google_drive_account(&name) {
            scan_google_drive_mount_dir(&path, &account, out);
        } else if let Some(account) = parse_onedrive_account(&name) {
            push_detected_drive(
                out,
                CloudProvider::OneDrive,
                account,
                "OneDrive".to_string(),
                path,
            );
        } else if let Some(account) = parse_dropbox_account(&name) {
            push_detected_drive(
                out,
                CloudProvider::Dropbox,
                account,
                "Dropbox".to_string(),
                path,
            );
        }
    }
}

fn scan_google_drive_mount_dir(mount_dir: &Path, account: &str, out: &mut Vec<DetectedDrive>) {
    let mut found_standard = false;

    let my_drive = mount_dir.join("My Drive");
    if my_drive.is_dir() {
        push_detected_drive(
            out,
            CloudProvider::GoogleDrive,
            account.to_string(),
            "My Drive".to_string(),
            my_drive,
        );
        found_standard = true;
    }

    let shared_drives = mount_dir.join("Shared drives");
    if shared_drives.is_dir() {
        push_detected_drive(
            out,
            CloudProvider::GoogleDrive,
            account.to_string(),
            "Shared drives".to_string(),
            shared_drives,
        );
        found_standard = true;
    }

    // Fallback for localized Google Drive root folder names (e.g., "Drive của tôi", "Mon Drive")
    if !found_standard {
        let children = list_immediate_subfolders(mount_dir, 4);
        if children.is_empty() {
            if mount_dir.is_dir() {
                push_detected_drive(
                    out,
                    CloudProvider::GoogleDrive,
                    account.to_string(),
                    "Google Drive".to_string(),
                    mount_dir.to_path_buf(),
                );
            }
        } else {
            for child in children {
                push_detected_drive(
                    out,
                    CloudProvider::GoogleDrive,
                    account.to_string(),
                    child.name,
                    child.path,
                );
            }
        }
    }
}

fn push_detected_drive(
    out: &mut Vec<DetectedDrive>,
    provider: CloudProvider,
    account: String,
    label: String,
    root_path: PathBuf,
) {
    let root_path = canonicalize_or_keep(root_path);
    let subfolders = list_immediate_subfolders(&root_path, MAX_DRIVE_SUBFOLDERS);
    out.push(DetectedDrive {
        provider,
        account,
        label,
        root_path,
        subfolders,
    });
}

fn dedup_and_sort_drives(drives: &mut Vec<DetectedDrive>) {
    drives.sort_by(|a, b| {
        let label_rank = |label: &str| match label {
            "My Drive" => 0u8,
            "Shared drives" => 1u8,
            _ => 2u8,
        };
        let is_legacy = |account: &str| account == "Mounted Volume";
        a.provider
            .cmp(&b.provider)
            .then_with(|| is_legacy(&a.account).cmp(&is_legacy(&b.account)))
            .then_with(|| label_rank(&a.label).cmp(&label_rank(&b.label)))
            .then_with(|| a.account.to_lowercase().cmp(&b.account.to_lowercase()))
            .then_with(|| a.label.to_lowercase().cmp(&b.label.to_lowercase()))
            .then_with(|| a.root_path.cmp(&b.root_path))
    });

    let mut seen: HashSet<String> = HashSet::new();
    drives.retain(|d| seen.insert(normalized_path_key(&d.root_path)));
}

fn is_readable_dir(entry: &fs::DirEntry, path: &Path) -> bool {
    match entry.file_type() {
        Ok(ft) if ft.is_dir() => true,
        Ok(ft) if ft.is_symlink() => path.is_dir(),
        Ok(_) => false,
        Err(_) => path.is_dir(),
    }
}

fn canonicalize_or_keep(path: PathBuf) -> PathBuf {
    fs::canonicalize(&path).unwrap_or(path)
}

fn normalized_path_key(path: &Path) -> String {
    let raw = path.to_string_lossy().replace('\\', "/");
    let trimmed = raw.trim_end_matches('/');
    let key = if trimmed.is_empty() && raw.starts_with('/') {
        "/".to_string()
    } else {
        trimmed.to_string()
    };

    #[cfg(any(target_os = "macos", target_os = "windows"))]
    {
        key.to_lowercase()
    }
    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    {
        key
    }
}

fn home_dir() -> Option<PathBuf> {
    #[cfg(target_os = "windows")]
    {
        if let Some(profile) = std::env::var_os("USERPROFILE") {
            if !profile.is_empty() {
                return Some(PathBuf::from(profile));
            }
        }
        if let (Some(drive), Some(path)) = (std::env::var_os("HOMEDRIVE"), std::env::var_os("HOMEPATH")) {
            let mut combined = drive;
            combined.push(path);
            if !combined.is_empty() {
                return Some(PathBuf::from(combined));
            }
        }
        None
    }
    #[cfg(not(target_os = "windows"))]
    {
        std::env::var_os("HOME")
            .filter(|h| !h.is_empty())
            .map(PathBuf::from)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_test_dir(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "rustidian_drive_{tag}_{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn parses_cloud_storage_account_names_cleanly() {
        assert_eq!(
            parse_google_drive_account("GoogleDrive-alice@gmail.com"),
            Some("alice@gmail.com".to_string())
        );
        assert_eq!(
            parse_google_drive_account("GoogleDrive-ops@company.io"),
            Some("ops@company.io".to_string())
        );
        assert_eq!(
            parse_google_drive_account("GoogleDrive-"),
            Some("Google Drive".to_string())
        );
        assert_eq!(parse_google_drive_account("GoogleDrive"), None);
        assert_eq!(parse_google_drive_account("OneDrive-Personal"), None);

        assert_eq!(
            parse_onedrive_account("OneDrive"),
            Some("Personal".to_string())
        );
        assert_eq!(
            parse_onedrive_account("OneDrive-Personal"),
            Some("Personal".to_string())
        );
        assert_eq!(
            parse_onedrive_account("OneDrive - Contoso Corp"),
            Some("Contoso Corp".to_string())
        );
        assert_eq!(parse_onedrive_account("OneDriveArchive"), None);

        assert_eq!(
            parse_dropbox_account("Dropbox"),
            Some("Personal".to_string())
        );
        assert_eq!(
            parse_dropbox_account("Dropbox (Studio)"),
            Some("Studio".to_string())
        );
    }

    #[test]
    fn detects_cloud_drives_sorted_with_google_drive_first_and_capped_subfolders() {
        let base = temp_test_dir("discover");
        let cloud_storage = base.join("CloudStorage");
        let icloud = base.join("CloudDocs");

        // Create Dropbox & OneDrive first on disk to verify sort order puts GoogleDrive first
        fs::create_dir_all(cloud_storage.join("Dropbox").join("Docs")).unwrap();
        fs::create_dir_all(cloud_storage.join("OneDrive-Personal").join("Notes")).unwrap();
        fs::create_dir_all(&icloud).unwrap();

        let my_drive = cloud_storage
            .join("GoogleDrive-alice@gmail.com")
            .join("My Drive");
        let shared_drives = cloud_storage
            .join("GoogleDrive-alice@gmail.com")
            .join("Shared drives");
        fs::create_dir_all(&my_drive).unwrap();
        fs::create_dir_all(&shared_drives.join("Engineering")).unwrap();

        // Create 15 visible subfolders + hidden/temp folders inside My Drive
        for i in 1..=15 {
            fs::create_dir_all(my_drive.join(format!("Folder-{i:02}"))).unwrap();
        }
        fs::create_dir_all(my_drive.join(".hidden")).unwrap();
        fs::create_dir_all(my_drive.join(".tmp.driveupload")).unwrap();
        fs::write(my_drive.join("README.md"), "# Root file").unwrap();

        let drives = detect_cloud_drives_in(Some(&cloud_storage), Some(&icloud), None, None);
        assert_eq!(drives.len(), 5);

        // Google Drive (My Drive then Shared drives) must always come first
        assert_eq!(drives[0].provider, CloudProvider::GoogleDrive);
        assert_eq!(drives[0].account, "alice@gmail.com");
        assert_eq!(drives[0].label, "My Drive");
        assert_eq!(drives[0].subfolders.len(), MAX_DRIVE_SUBFOLDERS);
        assert_eq!(drives[0].subfolders[0].name, "Folder-01");
        assert_eq!(drives[0].subfolders[11].name, "Folder-12");

        assert_eq!(drives[1].provider, CloudProvider::GoogleDrive);
        assert_eq!(drives[1].label, "Shared drives");
        assert_eq!(drives[1].subfolders.len(), 1);
        assert_eq!(drives[1].subfolders[0].name, "Engineering");

        assert_eq!(drives[2].provider, CloudProvider::ICloudDrive);
        assert_eq!(drives[3].provider, CloudProvider::OneDrive);
        assert_eq!(drives[4].provider, CloudProvider::Dropbox);

        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn parses_google_workspace_stub_json_and_files() {
        // 1. Explicit URL field (.gdoc)
        let gdoc = parse_google_workspace_json(
            "gdoc",
            r#"{"url": "https://docs.google.com/open?id=1AbC_dEf123", "doc_id": "1AbC_dEf123"}"#,
        )
        .unwrap();
        assert_eq!(gdoc.kind, "Google Doc");
        assert_eq!(gdoc.url, "https://docs.google.com/open?id=1AbC_dEf123");

        // 2. Modern stub with only `doc_id` (.gsheet)
        let gsheet = parse_google_workspace_json(
            "gsheet",
            r#"{"doc_id": "1SheetId_99-x", "email": "alice@gmail.com"}"#,
        )
        .unwrap();
        assert_eq!(gsheet.kind, "Google Sheet");
        assert_eq!(
            gsheet.url,
            "https://docs.google.com/spreadsheets/d/1SheetId_99-x/edit"
        );

        // 3. With `resource_key` (.gslides), plus .gdraw and .gform
        let gslides = parse_google_workspace_json(
            "gslides",
            r#"{"doc_id": "1Deck42", "resource_key": "0-KeyAbc"}"#,
        )
        .unwrap();
        assert_eq!(gslides.kind, "Google Slides");
        assert_eq!(
            gslides.url,
            "https://docs.google.com/presentation/d/1Deck42/edit?resourcekey=0-KeyAbc"
        );

        let gdraw = parse_google_workspace_json("gdraw", r#"{"doc_id": "1Draw9"}"#).unwrap();
        assert_eq!(gdraw.kind, "Google Drawings");
        assert_eq!(gdraw.url, "https://docs.google.com/drawings/d/1Draw9/edit");

        let gform = parse_google_workspace_json("gform", r#"{"doc_id": "1Form7"}"#).unwrap();
        assert_eq!(gform.kind, "Google Form");
        assert_eq!(gform.url, "https://docs.google.com/forms/d/1Form7/edit");

        // 4. Rejects unsafe URL schemes and unknown extensions
        assert!(
            parse_google_workspace_json("gdoc", r#"{"url": "javascript:alert(1)"}"#).is_none()
        );
        assert!(
            parse_google_workspace_json("gdoc", r#"{"url": "file:///etc/passwd"}"#).is_none()
        );
        assert!(
            parse_google_workspace_json("md", r#"{"url": "https://docs.google.com/document/d/1"}"#)
                .is_none()
        );

        // 5. Disk file round-trip
        let dir = temp_test_dir("stubs");
        let stub_path = dir.join("Q2 Roadmap.gdoc");
        fs::write(&stub_path, r#"{"doc_id": "1RoadmapDocId_77"}"#).unwrap();
        let parsed = parse_google_workspace_stub(&stub_path).unwrap();
        assert_eq!(parsed.kind, "Google Doc");
        assert_eq!(
            parsed.url,
            "https://docs.google.com/document/d/1RoadmapDocId_77/edit"
        );

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn identifies_google_drive_and_os_temp_artifacts() {
        assert!(is_drive_temp_name(".tmp.driveupload"));
        assert!(is_drive_temp_name(".tmp.driveupload.12345"));
        assert!(is_drive_temp_name(".tmp.drivedownload"));
        assert!(is_drive_temp_name("desktop.ini"));
        assert!(is_drive_temp_name("DESKTOP.INI"));
        assert!(is_drive_temp_name("Icon\r"));
        assert!(is_drive_temp_name(".shortcut-targets-by-id"));

        assert!(!is_drive_temp_name("README.md"));
        assert!(!is_drive_temp_name("Icon.png"));
        assert!(!is_drive_temp_name("drive.rs"));
        assert!(!is_drive_temp_name("Notes"));
    }

    #[test]
    fn recent_locations_round_trips_deduplicates_and_caps_at_8() {
        let dir = temp_test_dir("recent");
        let store_file = dir.join("nested").join("locations.json");

        let mut recents = RecentLocations::default();
        for i in 1..=10 {
            let vault_dir = dir.join(format!("vault-{i:02}"));
            fs::create_dir_all(&vault_dir).unwrap();
            recents.record(
                &vault_dir,
                format!("Vault {i:02}"),
                if i % 2 == 0 {
                    Some(CloudProvider::GoogleDrive)
                } else {
                    None
                },
            );
        }

        // Only the 8 most recent unique paths are retained, newest first
        assert_eq!(recents.len(), MAX_RECENT_LOCATIONS);
        assert_eq!(recents.locations()[0].name, "Vault 10");
        assert_eq!(recents.locations()[7].name, "Vault 03");

        // Re-recording an existing path moves it to the top without duplicating
        let v05 = dir.join("vault-05");
        recents.record(&v05, "Vault 05 Renamed", Some(CloudProvider::ICloudDrive));
        assert_eq!(recents.len(), MAX_RECENT_LOCATIONS);
        assert_eq!(recents.locations()[0].name, "Vault 05 Renamed");
        assert_eq!(
            recents.locations()[0].provider,
            Some(CloudProvider::ICloudDrive)
        );

        // Save & reload from disk
        recents.save_to(&store_file).unwrap();
        let mut reloaded = RecentLocations::load_from(&store_file);
        assert_eq!(reloaded, recents);

        // Remove entry
        assert!(reloaded.remove(&v05));
        assert_eq!(reloaded.len(), MAX_RECENT_LOCATIONS - 1);
        assert!(!reloaded.remove(&v05));

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn infers_cloud_provider_from_macos_and_windows_paths() {
        assert_eq!(
            infer_cloud_provider(Path::new(
                "/Users/alice/Library/CloudStorage/GoogleDrive-alice@gmail.com/My Drive/Notes"
            )),
            Some(CloudProvider::GoogleDrive)
        );
        assert_eq!(
            infer_cloud_provider(Path::new("G:\\My Drive\\Second Brain")),
            Some(CloudProvider::GoogleDrive)
        );
        assert_eq!(
            infer_cloud_provider(Path::new(
                "/Users/alice/Library/Mobile Documents/com~apple~CloudDocs/Vault"
            )),
            Some(CloudProvider::ICloudDrive)
        );
        assert_eq!(
            infer_cloud_provider(Path::new(
                "/Users/alice/Library/CloudStorage/OneDrive-Personal/Notes"
            )),
            Some(CloudProvider::OneDrive)
        );
        assert_eq!(
            infer_cloud_provider(Path::new("/Users/alice/Projects/rustidian")),
            None
        );
    }
}
