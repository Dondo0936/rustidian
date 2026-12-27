use std::collections::{BTreeMap, HashSet};
use std::fmt;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use anyhow::{Context, Result, bail};
use chrono::Utc;
use rand::RngCore;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use walkdir::WalkDir;

use super::drive_oauth::build_http_agent;

/// Production Google Drive API v3 REST base URL.
pub const GOOGLE_DRIVE_API_BASE: &str = "https://www.googleapis.com/drive/v3";

/// Production Google Drive API v3 Upload base URL.
pub const GOOGLE_DRIVE_UPLOAD_BASE: &str = "https://www.googleapis.com/upload/drive/v3";

/// Hidden sync metadata file persisted inside each mirrored vault directory.
/// Ignored by `VaultIndex` because it starts with `.`.
pub const SYNC_STATE_FILENAME: &str = ".rustidian-drive-sync.json";

/// Default app-managed folder name created in the user's Google Drive root.
pub const RUSTIDIAN_FOLDER_NAME: &str = "Rustidian";

const FOLDER_MIME: &str = "application/vnd.google-apps.folder";
const GDOC_MIME: &str = "application/vnd.google-apps.document";
const GSHEET_MIME: &str = "application/vnd.google-apps.spreadsheet";
const GOOGLE_WORKSPACE_MIME_PREFIX: &str = "application/vnd.google-apps.";

/// Maximum file size downloaded or uploaded into memory during mirror sync (50 MiB).
const MAX_SYNC_FILE_BYTES: u64 = 50 * 1024 * 1024;

/// Maximum subfolder recursion depth when walking a Google Drive folder tree.
const MAX_REMOTE_DEPTH: usize = 32;

/// Maximum pagination rounds per folder listing to prevent runaway loops.
const MAX_PAGES_PER_LISTING: usize = 200;

/// Directories excluded from local push walks (matches `crate::vault::IGNORED_DIRS`).
const SYNC_IGNORED_DIRS: &[&str] = &[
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

/// A Google Drive folder surfaced in the remote folder picker.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RemoteFolder {
    pub id: String,
    pub name: String,
}

/// Summary returned after completing a bidirectional Google Drive mirror sync.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SyncReport {
    pub pulled: usize,
    pub pushed: usize,
    pub deleted: usize,
    pub conflicts: usize,
    pub local_dir: PathBuf,
    pub synced_at_unix: i64,
}

impl SyncReport {
    /// Human-readable one-line summary for toasts and modal status readouts.
    pub fn summary(&self) -> String {
        let mut parts = Vec::new();
        if self.pulled > 0 {
            parts.push(format!("{} pulled", self.pulled));
        }
        if self.pushed > 0 {
            parts.push(format!("{} pushed", self.pushed));
        }
        if self.deleted > 0 {
            parts.push(format!("{} removed", self.deleted));
        }
        if self.conflicts > 0 {
            parts.push(format!("{} conflict(s) preserved", self.conflicts));
        }
        if parts.is_empty() {
            "Already up to date".to_string()
        } else {
            format!("Synced: {}", parts.join(", "))
        }
    }
}

/// Google Drive API v3 client with injectable base URLs for offline local-server testing.
#[derive(Clone)]
pub struct DriveApiClient {
    api_base: String,
    upload_base: String,
    agent: ureq::Agent,
}

impl Default for DriveApiClient {
    fn default() -> Self {
        Self::google()
    }
}

impl fmt::Debug for DriveApiClient {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("DriveApiClient")
            .field("api_base", &self.api_base)
            .field("upload_base", &self.upload_base)
            .finish()
    }
}

impl DriveApiClient {
    /// Creates a client targeting Google's production Drive API v3 endpoints.
    pub fn google() -> Self {
        Self::with_bases(GOOGLE_DRIVE_API_BASE, GOOGLE_DRIVE_UPLOAD_BASE)
    }

    /// Creates a client targeting custom REST and upload base URLs (e.g. local mock server).
    pub fn with_bases(api_base: impl Into<String>, upload_base: impl Into<String>) -> Self {
        let api_base = api_base.into().trim_end_matches('/').to_string();
        let upload_base = upload_base.into().trim_end_matches('/').to_string();
        let agent = build_http_agent(Duration::from_secs(120));
        Self {
            api_base,
            upload_base,
            agent,
        }
    }

    /// Lists non-trashed subfolders inside `parent_id` (or Drive `'root'` when `None`).
    pub fn list_remote_folders(
        &self,
        access_token: &str,
        parent_id: Option<&str>,
    ) -> Result<Vec<RemoteFolder>> {
        let parent = parent_id
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or("root");
        let query = format!(
            "'{}' in parents and mimeType = '{}' and trashed = false",
            escape_drive_query_literal(parent),
            FOLDER_MIME
        );

        let mut folders = Vec::new();
        let mut page_token: Option<String> = None;

        for _ in 0..MAX_PAGES_PER_LISTING {
            let mut req = self
                .agent
                .get(&format!("{}/files", self.api_base))
                .header("Authorization", bearer(access_token))
                .query("q", &query)
                .query("fields", "nextPageToken,files(id,name)")
                .query("orderBy", "name")
                .query("pageSize", "100")
                .query("supportsAllDrives", "true")
                .query("includeItemsFromAllDrives", "true");
            if let Some(ref token) = page_token {
                req = req.query("pageToken", token);
            }

            let mut resp = req
                .call()
                .context("Failed to list Google Drive folders")?;
            let body = read_json_response(&mut resp, "list Google Drive folders")?;
            let parsed: DriveFolderListResponse = serde_json::from_str(&body)
                .context("Failed to parse Google Drive folder list response")?;

            folders.extend(parsed.files);
            match parsed.next_page_token.filter(|t| !t.is_empty()) {
                Some(next) => page_token = Some(next),
                None => break,
            }
        }

        folders.sort_by(|a, b| {
            a.name
                .to_lowercase()
                .cmp(&b.name.to_lowercase())
                .then_with(|| a.id.cmp(&b.id))
        });
        Ok(folders)
    }

    /// Finds an existing `"Rustidian"` folder in Google Drive root or creates one if absent.
    pub fn ensure_rustidian_folder(&self, access_token: &str) -> Result<RemoteFolder> {
        let query = format!(
            "name = '{}' and 'root' in parents and mimeType = '{}' and trashed = false",
            escape_drive_query_literal(RUSTIDIAN_FOLDER_NAME),
            FOLDER_MIME
        );

        let mut resp = self
            .agent
            .get(&format!("{}/files", self.api_base))
            .header("Authorization", bearer(access_token))
            .query("q", &query)
            .query("fields", "files(id,name)")
            .query("pageSize", "10")
            .call()
            .context("Failed to search for Rustidian folder in Google Drive")?;

        let body = read_json_response(&mut resp, "search for Rustidian folder")?;
        let parsed: DriveFolderListResponse = serde_json::from_str(&body)
            .context("Failed to parse Google Drive folder search response")?;

        if let Some(existing) = parsed.files.into_iter().next() {
            return Ok(existing);
        }

        self.create_remote_folder(access_token, RUSTIDIAN_FOLDER_NAME, "root")
    }

    /// Synchronizes a remote Google Drive folder bidirectionally with `local_dir`.
    ///
    /// - Persists tracking state in `<local_dir>/.rustidian-drive-sync.json`.
    /// - **Pull**: recursively downloads new/changed files, exports Google Docs (`text/markdown`
    ///   with `text/plain` fallback -> `<name>.md`) and Google Sheets (`text/csv` -> `<name>.csv`),
    ///   and cleans up local mirror files deleted remotely (only when unmodified locally).
    /// - **Push**: uploads new local files and updates locally modified files (creating remote
    ///   subfolders as needed), ignoring dotfiles and `SYNC_IGNORED_DIRS`.
    /// - **Conflict protection**: when both remote and local changed since the last sync, saves
    ///   the local version as `<stem> (Conflict YYYY-MM-DD).<ext>` before pulling remote.
    pub fn sync_folder(
        &self,
        access_token: &str,
        remote_folder_id: &str,
        local_dir: &Path,
    ) -> Result<SyncReport> {
        let remote_folder_id = remote_folder_id.trim();
        if remote_folder_id.is_empty() {
            bail!("Remote Google Drive folder ID is empty");
        }
        if access_token.trim().is_empty() {
            bail!("Google Drive access token is empty");
        }

        fs::create_dir_all(local_dir).with_context(|| {
            format!(
                "Failed to create local Drive mirror directory {}",
                local_dir.display()
            )
        })?;

        let state_path = local_dir.join(SYNC_STATE_FILENAME);
        let mut state = load_sync_state(&state_path, remote_folder_id);

        // 1. Recursively index the remote Drive folder tree.
        let mut remote_files: BTreeMap<String, RemoteFileItem> = BTreeMap::new();
        let mut remote_folders: BTreeMap<String, String> = BTreeMap::new();
        let mut visited_folders: HashSet<String> = HashSet::new();
        let mut occupied_paths_lower: HashSet<String> = HashSet::new();
        visited_folders.insert(remote_folder_id.to_string());

        self.collect_remote_tree(
            access_token,
            remote_folder_id,
            "",
            0,
            &mut visited_folders,
            &mut occupied_paths_lower,
            &mut remote_folders,
            &mut remote_files,
        )?;

        let mut pulled = 0usize;
        let mut pushed = 0usize;
        let mut deleted = 0usize;
        let mut conflicts = 0usize;
        let mut conflict_copies_created: HashSet<String> = HashSet::new();

        // 2. REMOTE DELETION CLEANUP: remove local mirror files deleted remotely ONLY if unmodified
        // locally. Running cleanup before Pull cleanly allows remote file<->folder replacements.
        let stale_keys: Vec<String> = state
            .files
            .keys()
            .filter(|rel| !remote_files.contains_key(*rel))
            .cloned()
            .collect();

        for rel_path in stale_keys {
            let Some(prev) = state.files.get(&rel_path).cloned() else {
                continue;
            };
            let local_path = safe_join_rel(local_dir, &rel_path)?;
            if local_path.is_file() {
                let local_bytes = fs::read(&local_path).with_context(|| {
                    format!("Failed to read local file {}", local_path.display())
                })?;
                let local_hash = sha256_hex(&local_bytes);
                if local_hash == prev.local_sha256 {
                    fs::remove_file(&local_path).with_context(|| {
                        format!(
                            "Failed to delete remotely-removed mirror file {}",
                            local_path.display()
                        )
                    })?;
                    prune_empty_parent_dirs(local_dir, local_path.parent());
                    state.files.remove(&rel_path);
                    deleted += 1;
                } else {
                    // Modified locally while deleted remotely -> preserve local edits!
                    // Drop the deleted remote ID so Push pass re-uploads it safely.
                    state.files.remove(&rel_path);
                }
            } else {
                state.files.remove(&rel_path);
            }
        }

        // 3. PULL PASS: download new/changed remote files and preserve conflicts non-destructively.
        for (rel_path, remote) in &remote_files {
            let local_path = safe_join_rel(local_dir, rel_path)?;
            let local_bytes = if local_path.is_file() {
                Some(fs::read(&local_path).with_context(|| {
                    format!("Failed to read local file {}", local_path.display())
                })?)
            } else {
                None
            };
            let local_hash = local_bytes.as_deref().map(sha256_hex);

            match state.files.get(rel_path).cloned() {
                Some(prev) => {
                    let remote_changed = has_remote_changed(remote, &prev);
                    match (&local_bytes, &local_hash) {
                        (Some(existing_bytes), Some(existing_hash)) => {
                            let local_changed = existing_hash != &prev.local_sha256;
                            if remote_changed && local_changed {
                                let downloaded = self.download_remote_file(access_token, remote)?;
                                let remote_hash = sha256_hex(&downloaded);
                                if remote_hash != *existing_hash {
                                    let conflict_rel = create_conflict_copy(
                                        local_dir,
                                        rel_path,
                                        existing_bytes,
                                    )?;
                                    conflict_copies_created.insert(conflict_rel);
                                    write_file_atomic(&local_path, &downloaded)?;
                                    conflicts += 1;
                                    pulled += 1;
                                }
                                state.files.insert(
                                    rel_path.clone(),
                                    build_synced_record(remote, remote_hash, downloaded.len() as u64),
                                );
                            } else if remote_changed {
                                let downloaded = self.download_remote_file(access_token, remote)?;
                                let remote_hash = sha256_hex(&downloaded);
                                write_file_atomic(&local_path, &downloaded)?;
                                pulled += 1;
                                state.files.insert(
                                    rel_path.clone(),
                                    build_synced_record(remote, remote_hash, downloaded.len() as u64),
                                );
                            }
                            // If only local changed, handled in Push pass below.
                        }
                        _ => {
                            // Local mirror file is missing while still present remotely -> re-pull.
                            let downloaded = self.download_remote_file(access_token, remote)?;
                            let remote_hash = sha256_hex(&downloaded);
                            write_file_atomic(&local_path, &downloaded)?;
                            pulled += 1;
                            state.files.insert(
                                rel_path.clone(),
                                build_synced_record(remote, remote_hash, downloaded.len() as u64),
                            );
                        }
                    }
                }
                None => {
                    // Brand-new remote file not yet tracked in sync state.
                    let downloaded = self.download_remote_file(access_token, remote)?;
                    let remote_hash = sha256_hex(&downloaded);

                    if let (Some(existing_bytes), Some(existing_hash)) = (&local_bytes, &local_hash)
                    {
                        if *existing_hash != remote_hash {
                            let conflict_rel =
                                create_conflict_copy(local_dir, rel_path, existing_bytes)?;
                            conflict_copies_created.insert(conflict_rel);
                            write_file_atomic(&local_path, &downloaded)?;
                            conflicts += 1;
                            pulled += 1;
                        }
                    } else {
                        write_file_atomic(&local_path, &downloaded)?;
                        pulled += 1;
                    }

                    state.files.insert(
                        rel_path.clone(),
                        build_synced_record(remote, remote_hash, downloaded.len() as u64),
                    );
                }
            }
        }

        // 4. PUSH PASS: walk local_dir, upload new files, update modified tracked files.
        let local_files = collect_local_files(local_dir);
        for (rel_path, abs_path) in local_files {
            if conflict_copies_created.contains(&rel_path) {
                continue;
            }

            let meta = match fs::metadata(&abs_path) {
                Ok(m) => m,
                Err(_) => continue,
            };
            if meta.len() > MAX_SYNC_FILE_BYTES {
                continue;
            }

            let bytes = fs::read(&abs_path)
                .with_context(|| format!("Failed to read local file {}", abs_path.display()))?;
            let local_hash = sha256_hex(&bytes);
            let mime = guess_mime_type(&rel_path);

            match state.files.get(&rel_path).cloned() {
                Some(prev) => {
                    // Exported Google Docs/Sheets are pull-only snapshots: never PATCH raw media
                    // bytes onto a native `application/vnd.google-apps.*` ID (which either 400s
                    // or destructively overwrites formulas, tabs, comments, and embedded media).
                    // Local edits remain safely on disk and trigger a non-destructive conflict
                    // copy in Pass 2 if the remote Google Doc/Sheet later changes.
                    if prev.is_google_workspace_export {
                        continue;
                    }
                    if local_hash != prev.local_sha256 {
                        let updated = self.update_remote_file_media(
                            access_token,
                            &prev.remote_id,
                            mime,
                            &bytes,
                        )?;
                        state.files.insert(
                            rel_path,
                            SyncedFileRecord {
                                remote_id: updated.id,
                                remote_mime_type: if updated.mime_type.is_empty() {
                                    prev.remote_mime_type
                                } else {
                                    updated.mime_type
                                },
                                is_google_workspace_export: prev.is_google_workspace_export,
                                remote_modified_time: updated.modified_time,
                                remote_md5: updated.md5_checksum,
                                local_sha256: local_hash,
                                local_size: bytes.len() as u64,
                            },
                        );
                        pushed += 1;
                    }
                }
                None => {
                    let parent_rel = parent_rel_path(&rel_path);
                    let parent_remote_id = self.ensure_remote_subfolder_chain(
                        access_token,
                        remote_folder_id,
                        &parent_rel,
                        &mut remote_folders,
                    )?;
                    let file_name = rel_path
                        .rsplit('/')
                        .next()
                        .unwrap_or(rel_path.as_str());
                    let created = self.upload_new_remote_file(
                        access_token,
                        file_name,
                        &parent_remote_id,
                        mime,
                        &bytes,
                    )?;
                    state.files.insert(
                        rel_path,
                        SyncedFileRecord {
                            remote_id: created.id,
                            remote_mime_type: if created.mime_type.is_empty() {
                                mime.to_string()
                            } else {
                                created.mime_type
                            },
                            is_google_workspace_export: false,
                            remote_modified_time: created.modified_time,
                            remote_md5: created.md5_checksum,
                            local_sha256: local_hash,
                            local_size: bytes.len() as u64,
                        },
                    );
                    pushed += 1;
                }
            }
        }

        let synced_at_unix = Utc::now().timestamp();
        state.remote_folder_id = remote_folder_id.to_string();
        state.folders = remote_folders;
        state.last_synced_unix = synced_at_unix;
        save_sync_state(&state_path, &state)?;

        Ok(SyncReport {
            pulled,
            pushed,
            deleted,
            conflicts,
            local_dir: local_dir.to_path_buf(),
            synced_at_unix,
        })
    }

    #[allow(clippy::too_many_arguments)]
    fn collect_remote_tree(
        &self,
        access_token: &str,
        folder_id: &str,
        rel_prefix: &str,
        depth: usize,
        visited_folders: &mut HashSet<String>,
        occupied_paths_lower: &mut HashSet<String>,
        remote_folders: &mut BTreeMap<String, String>,
        remote_files: &mut BTreeMap<String, RemoteFileItem>,
    ) -> Result<()> {
        if depth > MAX_REMOTE_DEPTH {
            return Ok(());
        }

        let query = format!(
            "'{}' in parents and trashed = false",
            escape_drive_query_literal(folder_id)
        );
        let mut children: Vec<DriveApiFile> = Vec::new();
        let mut page_token: Option<String> = None;

        for _ in 0..MAX_PAGES_PER_LISTING {
            let mut req = self
                .agent
                .get(&format!("{}/files", self.api_base))
                .header("Authorization", bearer(access_token))
                .query("q", &query)
                .query(
                    "fields",
                    "nextPageToken,files(id,name,mimeType,modifiedTime,md5Checksum,size,trashed)",
                )
                .query("pageSize", "100")
                .query("supportsAllDrives", "true")
                .query("includeItemsFromAllDrives", "true");
            if let Some(ref token) = page_token {
                req = req.query("pageToken", token);
            }

            let mut resp = req
                .call()
                .context("Failed to list remote Google Drive folder contents")?;
            let body = read_json_response(&mut resp, "list Google Drive folder contents")?;
            let parsed: DriveFileListResponse = serde_json::from_str(&body)
                .context("Failed to parse Google Drive file list response")?;

            children.extend(parsed.files);
            match parsed.next_page_token.filter(|t| !t.is_empty()) {
                Some(next) => page_token = Some(next),
                None => break,
            }
        }

        // Process folders before files so sibling files sharing a folder's name are disambiguated
        // cleanly instead of colliding with directory paths (`EISDIR`).
        children.sort_by(|a, b| {
            let a_is_file = a.mime_type != FOLDER_MIME;
            let b_is_file = b.mime_type != FOLDER_MIME;
            a_is_file.cmp(&b_is_file).then_with(|| a.id.cmp(&b.id))
        });

        for item in children {
            if item.trashed.unwrap_or(false) {
                continue;
            }
            let Some(clean_name) = sanitize_remote_segment(&item.name) else {
                continue;
            };

            if item.mime_type == FOLDER_MIME {
                if SYNC_IGNORED_DIRS.contains(&clean_name.as_str()) {
                    continue;
                }
                if !visited_folders.insert(item.id.clone()) {
                    continue;
                }
                let sub_rel = allocate_unique_rel_path(
                    rel_prefix,
                    &clean_name,
                    &item.id,
                    true,
                    occupied_paths_lower,
                );
                remote_folders.insert(sub_rel.clone(), item.id.clone());
                self.collect_remote_tree(
                    access_token,
                    &item.id,
                    &sub_rel,
                    depth + 1,
                    visited_folders,
                    occupied_paths_lower,
                    remote_folders,
                    remote_files,
                )?;
                continue;
            }

            let (local_name, export_kind) = match item.mime_type.as_str() {
                GDOC_MIME => {
                    let name = if clean_name.to_ascii_lowercase().ends_with(".md") {
                        clean_name
                    } else {
                        format!("{clean_name}.md")
                    };
                    (name, RemoteTransferKind::ExportGoogleDoc)
                }
                GSHEET_MIME => {
                    let name = if clean_name.to_ascii_lowercase().ends_with(".csv") {
                        clean_name
                    } else {
                        format!("{clean_name}.csv")
                    };
                    (name, RemoteTransferKind::ExportGoogleSheet)
                }
                m if m.starts_with(GOOGLE_WORKSPACE_MIME_PREFIX) => {
                    // Non-exportable native Google Workspace item (e.g. Form, Shortcut, Site).
                    continue;
                }
                _ => {
                    if let Some(size_bytes) = item.size.as_deref().and_then(|s| s.parse::<u64>().ok())
                    {
                        if size_bytes > MAX_SYNC_FILE_BYTES {
                            continue;
                        }
                    }
                    (clean_name, RemoteTransferKind::MediaDownload)
                }
            };

            let rel_path = allocate_unique_rel_path(
                rel_prefix,
                &local_name,
                &item.id,
                false,
                occupied_paths_lower,
            );

            remote_files.insert(
                rel_path,
                RemoteFileItem {
                    id: item.id,
                    mime_type: item.mime_type,
                    modified_time: item.modified_time.unwrap_or_default(),
                    md5_checksum: item.md5_checksum.filter(|s| !s.is_empty()),
                    transfer: export_kind,
                },
            );
        }

        Ok(())
    }

    fn download_remote_file(
        &self,
        access_token: &str,
        remote: &RemoteFileItem,
    ) -> Result<Vec<u8>> {
        let encoded_id = percent_encode_segment(&remote.id);
        match remote.transfer {
            RemoteTransferKind::MediaDownload => {
                let url = format!("{}/files/{}", self.api_base, encoded_id);
                let mut resp = self
                    .agent
                    .get(&url)
                    .header("Authorization", bearer(access_token))
                    .query("alt", "media")
                    .query("supportsAllDrives", "true")
                    .call()
                    .with_context(|| format!("Failed to download Drive file {}", remote.id))?;
                read_bytes_response(&mut resp, &format!("download file {}", remote.id))
            }
            RemoteTransferKind::ExportGoogleDoc => {
                let url = format!("{}/files/{}/export", self.api_base, encoded_id);
                let mut md_resp = self
                    .agent
                    .get(&url)
                    .header("Authorization", bearer(access_token))
                    .query("mimeType", "text/markdown")
                    .call()
                    .with_context(|| format!("Failed to export Google Doc {}", remote.id))?;

                let status = md_resp.status().as_u16();
                if (200..300).contains(&status) {
                    return md_resp
                        .body_mut()
                        .with_config()
                        .limit(MAX_SYNC_FILE_BYTES)
                        .read_to_vec()
                        .context("Failed to read exported Google Doc Markdown bytes");
                }

                // Drain failed response before falling back to text/plain export.
                let _ = md_resp.body_mut().read_to_string();

                let mut txt_resp = self
                    .agent
                    .get(&url)
                    .header("Authorization", bearer(access_token))
                    .query("mimeType", "text/plain")
                    .call()
                    .with_context(|| {
                        format!("Failed to export Google Doc {} as text/plain", remote.id)
                    })?;
                read_bytes_response(
                    &mut txt_resp,
                    &format!("export Google Doc {} as text/plain", remote.id),
                )
            }
            RemoteTransferKind::ExportGoogleSheet => {
                let url = format!("{}/files/{}/export", self.api_base, encoded_id);
                let mut resp = self
                    .agent
                    .get(&url)
                    .header("Authorization", bearer(access_token))
                    .query("mimeType", "text/csv")
                    .call()
                    .with_context(|| format!("Failed to export Google Sheet {}", remote.id))?;
                read_bytes_response(&mut resp, &format!("export Google Sheet {}", remote.id))
            }
        }
    }

    fn create_remote_folder(
        &self,
        access_token: &str,
        name: &str,
        parent_id: &str,
    ) -> Result<RemoteFolder> {
        let payload = serde_json::json!({
            "name": name,
            "mimeType": FOLDER_MIME,
            "parents": [parent_id],
        });
        let body_bytes = serde_json::to_vec(&payload)?;

        let mut resp = self
            .agent
            .post(&format!("{}/files", self.api_base))
            .header("Authorization", bearer(access_token))
            .query("fields", "id,name")
            .query("supportsAllDrives", "true")
            .content_type("application/json; charset=UTF-8")
            .send(body_bytes.as_slice())
            .with_context(|| format!("Failed to create Google Drive folder '{name}'"))?;

        let text = read_json_response(&mut resp, &format!("create folder '{name}'"))?;
        serde_json::from_str::<RemoteFolder>(&text)
            .context("Failed to parse created Google Drive folder JSON")
    }

    fn ensure_remote_subfolder_chain(
        &self,
        access_token: &str,
        root_folder_id: &str,
        parent_rel: &str,
        remote_folders: &mut BTreeMap<String, String>,
    ) -> Result<String> {
        if parent_rel.is_empty() {
            return Ok(root_folder_id.to_string());
        }
        if let Some(id) = remote_folders.get(parent_rel) {
            return Ok(id.clone());
        }

        let mut current_parent_id = root_folder_id.to_string();
        let mut current_rel = String::new();
        for seg in parent_rel.split('/') {
            if seg.is_empty() {
                continue;
            }
            if !current_rel.is_empty() {
                current_rel.push('/');
            }
            current_rel.push_str(seg);

            if let Some(existing_id) = remote_folders.get(&current_rel) {
                current_parent_id = existing_id.clone();
            } else {
                let created =
                    self.create_remote_folder(access_token, seg, &current_parent_id)?;
                remote_folders.insert(current_rel.clone(), created.id.clone());
                current_parent_id = created.id;
            }
        }

        Ok(current_parent_id)
    }

    fn upload_new_remote_file(
        &self,
        access_token: &str,
        file_name: &str,
        parent_id: &str,
        mime_type: &str,
        content: &[u8],
    ) -> Result<DriveFileMutationResponse> {
        let metadata = serde_json::json!({
            "name": file_name,
            "parents": [parent_id],
        });
        let metadata_json = serde_json::to_vec(&metadata)?;
        let boundary = pick_multipart_boundary(content);

        let mut body = Vec::with_capacity(metadata_json.len() + content.len() + 256);
        body.extend_from_slice(format!("--{boundary}\r\n").as_bytes());
        body.extend_from_slice(b"Content-Type: application/json; charset=UTF-8\r\n\r\n");
        body.extend_from_slice(&metadata_json);
        body.extend_from_slice(format!("\r\n--{boundary}\r\n").as_bytes());
        body.extend_from_slice(format!("Content-Type: {mime_type}\r\n\r\n").as_bytes());
        body.extend_from_slice(content);
        body.extend_from_slice(format!("\r\n--{boundary}--\r\n").as_bytes());

        let mut resp = self
            .agent
            .post(&format!("{}/files", self.upload_base))
            .header("Authorization", bearer(access_token))
            .query("uploadType", "multipart")
            .query("fields", "id,name,mimeType,modifiedTime,md5Checksum,size")
            .query("supportsAllDrives", "true")
            .content_type(format!("multipart/related; boundary={boundary}"))
            .send(body.as_slice())
            .with_context(|| format!("Failed to upload new file '{file_name}' to Google Drive"))?;

        let text = read_json_response(&mut resp, &format!("upload new file '{file_name}'"))?;
        serde_json::from_str::<DriveFileMutationResponse>(&text)
            .context("Failed to parse Google Drive multipart upload response")
    }

    fn update_remote_file_media(
        &self,
        access_token: &str,
        remote_id: &str,
        mime_type: &str,
        content: &[u8],
    ) -> Result<DriveFileMutationResponse> {
        let encoded_id = percent_encode_segment(remote_id);
        let mut resp = self
            .agent
            .patch(&format!("{}/files/{}", self.upload_base, encoded_id))
            .header("Authorization", bearer(access_token))
            .query("uploadType", "media")
            .query("fields", "id,name,mimeType,modifiedTime,md5Checksum,size")
            .query("supportsAllDrives", "true")
            .content_type(mime_type)
            .send(content)
            .with_context(|| format!("Failed to update remote Drive file {remote_id}"))?;

        let text = read_json_response(&mut resp, &format!("update file {remote_id}"))?;
        serde_json::from_str::<DriveFileMutationResponse>(&text)
            .context("Failed to parse Google Drive media update response")
    }
}

/// Resolves the OS cache directory used as the local mirror vault for a Google Drive `folder_id`:
/// - macOS: `~/Library/Caches/rustidian/drive/<sanitized_id>`
/// - Windows: `%LOCALAPPDATA%\rustidian\drive\<sanitized_id>`
/// - Fallback: `$XDG_CACHE_HOME/rustidian/drive/<sanitized_id>` or `~/.cache/rustidian/drive/<sanitized_id>`
pub fn local_mirror_dir(folder_id: &str) -> PathBuf {
    let safe_id = sanitize_folder_id(folder_id);

    #[cfg(target_os = "macos")]
    {
        if let Some(home) = home_dir() {
            return home
                .join("Library")
                .join("Caches")
                .join("rustidian")
                .join("drive")
                .join(&safe_id);
        }
    }

    #[cfg(target_os = "windows")]
    {
        if let Some(local_appdata) = std::env::var_os("LOCALAPPDATA") {
            if !local_appdata.is_empty() {
                return PathBuf::from(local_appdata)
                    .join("rustidian")
                    .join("drive")
                    .join(&safe_id);
            }
        }
        if let Some(home) = home_dir() {
            return home
                .join("AppData")
                .join("Local")
                .join("rustidian")
                .join("drive")
                .join(&safe_id);
        }
    }

    if let Some(xdg) = std::env::var_os("XDG_CACHE_HOME") {
        if !xdg.is_empty() {
            return PathBuf::from(xdg)
                .join("rustidian")
                .join("drive")
                .join(&safe_id);
        }
    }

    if let Some(home) = home_dir() {
        return home
            .join(".cache")
            .join("rustidian")
            .join("drive")
            .join(&safe_id);
    }

    std::env::temp_dir()
        .join("rustidian")
        .join("drive")
        .join(&safe_id)
}

/// Sanitizes an arbitrary Google Drive folder ID into a safe single directory component.
pub fn sanitize_folder_id(folder_id: &str) -> String {
    let trimmed = folder_id.trim();
    if trimmed.is_empty() {
        return "default".to_string();
    }

    let mut clean = String::with_capacity(trimmed.len().min(64));
    let mut modified = false;
    for ch in trimmed.chars() {
        if ch.is_ascii_alphanumeric() || ch == '-' || ch == '_' {
            if clean.len() < 64 {
                clean.push(ch);
            } else {
                modified = true;
            }
        } else {
            modified = true;
            if clean.len() < 64 && !clean.ends_with('_') {
                clean.push('_');
            }
        }
    }

    let clean = clean.trim_matches('_').to_string();
    if clean.is_empty() {
        let short_hash = &sha256_hex(trimmed.as_bytes())[..12];
        return format!("folder_{short_hash}");
    }

    if modified {
        let short_hash = &sha256_hex(trimmed.as_bytes())[..8];
        format!("{clean}_{short_hash}")
    } else {
        clean
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum RemoteTransferKind {
    MediaDownload,
    ExportGoogleDoc,
    ExportGoogleSheet,
}

#[derive(Clone, Debug)]
struct RemoteFileItem {
    id: String,
    mime_type: String,
    modified_time: String,
    md5_checksum: Option<String>,
    transfer: RemoteTransferKind,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
struct SyncState {
    #[serde(default = "default_state_version")]
    version: u32,
    #[serde(default)]
    remote_folder_id: String,
    #[serde(default)]
    files: BTreeMap<String, SyncedFileRecord>,
    #[serde(default)]
    folders: BTreeMap<String, String>,
    #[serde(default)]
    last_synced_unix: i64,
}

const fn default_state_version() -> u32 {
    1
}

#[derive(Clone, Debug, Serialize, Deserialize)]
struct SyncedFileRecord {
    remote_id: String,
    #[serde(default)]
    remote_mime_type: String,
    #[serde(default)]
    is_google_workspace_export: bool,
    #[serde(default)]
    remote_modified_time: String,
    #[serde(default)]
    remote_md5: Option<String>,
    local_sha256: String,
    #[serde(default)]
    local_size: u64,
}

#[derive(Deserialize)]
struct DriveFolderListResponse {
    #[serde(default)]
    files: Vec<RemoteFolder>,
    #[serde(default, rename = "nextPageToken")]
    next_page_token: Option<String>,
}

#[derive(Deserialize)]
struct DriveFileListResponse {
    #[serde(default)]
    files: Vec<DriveApiFile>,
    #[serde(default, rename = "nextPageToken")]
    next_page_token: Option<String>,
}

#[derive(Deserialize)]
struct DriveApiFile {
    id: String,
    name: String,
    #[serde(default, rename = "mimeType")]
    mime_type: String,
    #[serde(default, rename = "modifiedTime")]
    modified_time: Option<String>,
    #[serde(default, rename = "md5Checksum")]
    md5_checksum: Option<String>,
    #[serde(default)]
    size: Option<String>,
    #[serde(default)]
    trashed: Option<bool>,
}

#[derive(Deserialize)]
struct DriveFileMutationResponse {
    id: String,
    #[serde(default, rename = "mimeType")]
    mime_type: String,
    #[serde(default, rename = "modifiedTime")]
    modified_time: String,
    #[serde(default, rename = "md5Checksum")]
    md5_checksum: Option<String>,
}

#[derive(Deserialize)]
struct DriveApiErrorWrapper {
    error: Option<DriveApiErrorInner>,
}

#[derive(Deserialize)]
struct DriveApiErrorInner {
    #[serde(default)]
    message: Option<String>,
}

fn bearer(access_token: &str) -> String {
    format!("Bearer {}", access_token.trim())
}

fn read_json_response(
    resp: &mut ureq::http::Response<ureq::Body>,
    action: &str,
) -> Result<String> {
    let status = resp.status().as_u16();
    let body = resp
        .body_mut()
        .read_to_string()
        .with_context(|| format!("Failed to read response body while attempting to {action}"))?;
    if !(200..300).contains(&status) {
        bail!(
            "Google Drive API error (HTTP {status}) while attempting to {action}: {}",
            extract_drive_error_message(&body)
        );
    }
    Ok(body)
}

fn read_bytes_response(
    resp: &mut ureq::http::Response<ureq::Body>,
    action: &str,
) -> Result<Vec<u8>> {
    let status = resp.status().as_u16();
    if !(200..300).contains(&status) {
        let body = resp.body_mut().read_to_string().unwrap_or_default();
        bail!(
            "Google Drive API error (HTTP {status}) while attempting to {action}: {}",
            extract_drive_error_message(&body)
        );
    }
    resp.body_mut()
        .with_config()
        .limit(MAX_SYNC_FILE_BYTES)
        .read_to_vec()
        .with_context(|| format!("Failed to read response bytes while attempting to {action}"))
}

fn extract_drive_error_message(body: &str) -> String {
    if let Ok(wrapper) = serde_json::from_str::<DriveApiErrorWrapper>(body) {
        if let Some(msg) = wrapper.error.and_then(|e| e.message) {
            if !msg.trim().is_empty() {
                return msg.trim().to_string();
            }
        }
    }
    let trimmed = body.trim();
    if trimmed.is_empty() {
        "empty error response".to_string()
    } else if trimmed.chars().count() > 240 {
        format!("{}...", trimmed.chars().take(237).collect::<String>())
    } else {
        trimmed.to_string()
    }
}

fn escape_drive_query_literal(value: &str) -> String {
    value.replace('\\', "\\\\").replace('\'', "\\'")
}

fn percent_encode_segment(segment: &str) -> String {
    let mut out = String::with_capacity(segment.len());
    for byte in segment.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.' | b'~') {
            out.push(byte as char);
        } else {
            out.push_str(&format!("%{byte:02X}"));
        }
    }
    out
}

fn pick_multipart_boundary(content: &[u8]) -> String {
    let mut rng = rand::rng();
    loop {
        let mut raw = [0u8; 12];
        rng.fill_bytes(&mut raw);
        let hex: String = raw.iter().map(|b| format!("{b:02x}")).collect();
        let candidate = format!("rustidian_drive_boundary_{hex}");
        if !content
            .windows(candidate.len())
            .any(|w| w == candidate.as_bytes())
        {
            return candidate;
        }
    }
}

fn has_remote_changed(remote: &RemoteFileItem, prev: &SyncedFileRecord) -> bool {
    if remote.id != prev.remote_id {
        return true;
    }
    if remote.modified_time != prev.remote_modified_time {
        return true;
    }
    if remote.md5_checksum != prev.remote_md5 {
        return true;
    }
    false
}

fn build_synced_record(
    remote: &RemoteFileItem,
    local_sha256: String,
    local_size: u64,
) -> SyncedFileRecord {
    SyncedFileRecord {
        remote_id: remote.id.clone(),
        remote_mime_type: remote.mime_type.clone(),
        is_google_workspace_export: !matches!(remote.transfer, RemoteTransferKind::MediaDownload),
        remote_modified_time: remote.modified_time.clone(),
        remote_md5: remote.md5_checksum.clone(),
        local_sha256,
        local_size,
    }
}

fn load_sync_state(state_path: &Path, remote_folder_id: &str) -> SyncState {
    let Ok(raw) = fs::read_to_string(state_path) else {
        return SyncState {
            version: default_state_version(),
            remote_folder_id: remote_folder_id.to_string(),
            ..Default::default()
        };
    };
    let parsed: SyncState = serde_json::from_str(&raw).unwrap_or_default();
    if parsed.remote_folder_id == remote_folder_id {
        parsed
    } else {
        SyncState {
            version: default_state_version(),
            remote_folder_id: remote_folder_id.to_string(),
            ..Default::default()
        }
    }
}

fn save_sync_state(state_path: &Path, state: &SyncState) -> Result<()> {
    let bytes = serde_json::to_vec_pretty(state)?;
    write_file_atomic(state_path, &bytes)
}

fn write_file_atomic(target: &Path, content: &[u8]) -> Result<()> {
    static TMP_COUNTER: AtomicU64 = AtomicU64::new(0);
    if let Some(parent) = target.parent() {
        fs::create_dir_all(parent)
            .with_context(|| format!("Failed to create directory {}", parent.display()))?;
    }

    let id = TMP_COUNTER.fetch_add(1, Ordering::Relaxed);
    let tmp_name = format!(".rustidian-sync.tmp.{}.{id}", std::process::id());
    let tmp_path = target
        .parent()
        .map(|p| p.join(&tmp_name))
        .unwrap_or_else(|| PathBuf::from(&tmp_name));

    if fs::write(&tmp_path, content).is_ok() {
        if fs::rename(&tmp_path, target).is_ok() {
            return Ok(());
        }
        let _ = fs::remove_file(&tmp_path);
    }

    fs::write(target, content)
        .with_context(|| format!("Failed to write file {}", target.display()))?;
    Ok(())
}

fn create_conflict_copy(local_dir: &Path, rel_path: &str, local_bytes: &[u8]) -> Result<String> {
    let date = Utc::now().format("%Y-%m-%d").to_string();
    let parent = parent_rel_path(rel_path);
    let file_name = rel_path.rsplit('/').next().unwrap_or(rel_path);
    let (stem, ext) = split_stem_ext(file_name);

    for attempt in 0..1000u32 {
        let suffix = if attempt == 0 {
            format!(" (Conflict {date})")
        } else {
            format!(" (Conflict {date} {})", attempt + 1)
        };
        let candidate_name = match ext {
            Some(e) => format!("{stem}{suffix}.{e}"),
            None => format!("{stem}{suffix}"),
        };
        let candidate_rel = join_rel(&parent, &candidate_name);
        let candidate_abs = safe_join_rel(local_dir, &candidate_rel)?;
        if !candidate_abs.exists() {
            write_file_atomic(&candidate_abs, local_bytes)?;
            return Ok(candidate_rel);
        }
    }

    bail!("Failed to allocate unique conflict filename for {rel_path}")
}

fn split_stem_ext(file_name: &str) -> (&str, Option<&str>) {
    match file_name.rfind('.') {
        Some(idx) if idx > 0 && idx + 1 < file_name.len() => {
            (&file_name[..idx], Some(&file_name[idx + 1..]))
        }
        _ => (file_name, None),
    }
}

fn sanitize_remote_segment(raw: &str) -> Option<String> {
    let mut cleaned = String::with_capacity(raw.len());
    for ch in raw.trim().chars() {
        if matches!(
            ch,
            '/' | '\\' | '\0' | ':' | '*' | '?' | '"' | '<' | '>' | '|'
        ) || ch.is_control()
        {
            cleaned.push('_');
        } else {
            cleaned.push(ch);
        }
    }
    let cleaned = cleaned.trim().trim_end_matches('.').to_string();
    if cleaned.is_empty() || cleaned == "." || cleaned == ".." || cleaned.starts_with('.') {
        return None;
    }
    Some(cleaned)
}

fn allocate_unique_rel_path(
    rel_prefix: &str,
    candidate_name: &str,
    item_id: &str,
    is_folder: bool,
    occupied_paths_lower: &mut HashSet<String>,
) -> String {
    let initial = join_rel(rel_prefix, candidate_name);
    if occupied_paths_lower.insert(initial.to_lowercase()) {
        return initial;
    }

    let id_hash = sha256_hex(item_id.as_bytes());
    let short_hash = &id_hash[..8];
    for attempt in 0..1000u32 {
        let tag = if attempt == 0 {
            short_hash.to_string()
        } else {
            format!("{short_hash}-{}", attempt + 1)
        };
        let disambiguated = if is_folder {
            format!("{candidate_name} ({tag})")
        } else {
            let (stem, ext) = split_stem_ext(candidate_name);
            match ext {
                Some(e) => format!("{stem} ({tag}).{e}"),
                None => format!("{stem} ({tag})"),
            }
        };
        let candidate_rel = join_rel(rel_prefix, &disambiguated);
        if occupied_paths_lower.insert(candidate_rel.to_lowercase()) {
            return candidate_rel;
        }
    }

    let fallback = join_rel(rel_prefix, &format!("{candidate_name} ({id_hash})"));
    occupied_paths_lower.insert(fallback.to_lowercase());
    fallback
}

fn join_rel(prefix: &str, name: &str) -> String {
    if prefix.is_empty() {
        name.to_string()
    } else {
        format!("{prefix}/{name}")
    }
}

fn parent_rel_path(rel_path: &str) -> String {
    match rel_path.rfind('/') {
        Some(idx) => rel_path[..idx].to_string(),
        None => String::new(),
    }
}

fn safe_join_rel(local_dir: &Path, rel_path: &str) -> Result<PathBuf> {
    let mut path = local_dir.to_path_buf();
    for seg in rel_path.split('/') {
        if seg.is_empty() || seg == "." || seg == ".." || seg.contains('\\') {
            bail!("Unsafe relative path segment in '{rel_path}'");
        }
        path.push(seg);
    }
    Ok(path)
}

fn prune_empty_parent_dirs(root: &Path, mut dir: Option<&Path>) {
    while let Some(current) = dir {
        if current == root || !current.starts_with(root) {
            break;
        }
        let is_empty = fs::read_dir(current)
            .map(|mut it| it.next().is_none())
            .unwrap_or(false);
        if !is_empty {
            break;
        }
        if fs::remove_dir(current).is_err() {
            break;
        }
        dir = current.parent();
    }
}

fn collect_local_files(local_dir: &Path) -> Vec<(String, PathBuf)> {
    let mut out = Vec::new();
    let walker = WalkDir::new(local_dir).follow_links(false).into_iter();
    for entry in walker.filter_entry(|e| !should_ignore_local_entry(e, local_dir)) {
        let Ok(entry) = entry else {
            continue;
        };
        if !entry.file_type().is_file() {
            continue;
        }
        let abs = entry.path().to_path_buf();
        let Ok(rel) = abs.strip_prefix(local_dir) else {
            continue;
        };
        let rel_str = rel
            .components()
            .filter_map(|c| match c {
                std::path::Component::Normal(s) => Some(s.to_string_lossy().into_owned()),
                _ => None,
            })
            .collect::<Vec<_>>()
            .join("/");
        if !rel_str.is_empty() {
            out.push((rel_str, abs));
        }
    }
    out.sort_by(|a, b| a.0.cmp(&b.0));
    out
}

fn should_ignore_local_entry(entry: &walkdir::DirEntry, root: &Path) -> bool {
    if entry.path() == root {
        return false;
    }
    let name = entry.file_name().to_string_lossy();
    if name.starts_with('.') {
        return true;
    }
    if entry.file_type().is_dir() && SYNC_IGNORED_DIRS.contains(&name.as_ref()) {
        return true;
    }
    is_transient_sync_file(&name)
}

fn is_transient_sync_file(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    name.starts_with("~$")
        || name == "Icon\r"
        || lower == "desktop.ini"
        || lower == "thumbs.db"
        || lower.ends_with(".tmp")
        || lower.ends_with(".crdownload")
        || lower.ends_with(".part")
        || lower.ends_with(".download")
        || lower.ends_with(".gdoc")
        || lower.ends_with(".gsheet")
        || lower.ends_with(".gslides")
        || lower.ends_with(".gdraw")
        || lower.ends_with(".gform")
}

fn guess_mime_type(rel_path: &str) -> &'static str {
    let ext = Path::new(rel_path)
        .extension()
        .and_then(|e| e.to_str())
        .map(|s| s.to_ascii_lowercase())
        .unwrap_or_default();
    match ext.as_str() {
        "md" | "markdown" | "mdx" => "text/markdown",
        "txt" => "text/plain",
        "json" => "application/json",
        "csv" => "text/csv",
        "html" | "htm" => "text/html",
        "css" => "text/css",
        "js" => "application/javascript",
        "ts" | "tsx" | "rs" | "toml" | "yaml" | "yml" | "py" | "sh" | "xml" => "text/plain",
        "svg" => "image/svg+xml",
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "gif" => "image/gif",
        "webp" => "image/webp",
        "pdf" => "application/pdf",
        _ => "application/octet-stream",
    }
}

fn sha256_hex(bytes: &[u8]) -> String {
    let digest = Sha256::digest(bytes);
    let mut out = String::with_capacity(64);
    for b in digest {
        use std::fmt::Write as _;
        let _ = write!(&mut out, "{b:02x}");
    }
    out
}

fn home_dir() -> Option<PathBuf> {
    #[cfg(target_os = "windows")]
    {
        if let Some(p) = std::env::var_os("USERPROFILE") {
            if !p.is_empty() {
                return Some(PathBuf::from(p));
            }
        }
    }
    std::env::var_os("HOME")
        .filter(|h| !h.is_empty())
        .map(PathBuf::from)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;
    use std::io::{Read, Write};
    use std::net::{TcpListener, TcpStream};
    use std::sync::atomic::{AtomicBool, AtomicUsize};
    use std::sync::{Arc, Mutex};
    use std::thread;
    use url::Url;

    fn temp_mirror_dir(prefix: &str) -> PathBuf {
        static COUNTER: AtomicUsize = AtomicUsize::new(0);
        let id = COUNTER.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!(
            "rustidian_drive_sync_test_{prefix}_{}_{id}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).expect("create test mirror dir");
        dir
    }

    #[derive(Clone)]
    struct MockDriveEntry {
        id: String,
        name: String,
        parent: String,
        mime_type: String,
        modified_time: String,
        md5_checksum: Option<String>,
        content: Vec<u8>,
        /// When set, `export?mimeType=text/markdown` fails with HTTP 400 to test `text/plain` fallback.
        fail_markdown_export: bool,
        plain_export_content: Option<Vec<u8>>,
        /// Optional reported size override (for testing >MAX_SYNC_FILE_BYTES skipping cleanly).
        size_override: Option<u64>,
        trashed: bool,
    }

    struct MockDriveState {
        entries: Vec<MockDriveEntry>,
        next_id: usize,
        page_limit: usize,
        expected_token: String,
        patch_calls: Vec<String>,
    }

    impl MockDriveState {
        fn new(expected_token: &str) -> Self {
            Self {
                entries: Vec::new(),
                next_id: 1,
                page_limit: 50,
                expected_token: expected_token.to_string(),
                patch_calls: Vec::new(),
            }
        }

        fn alloc_id(&mut self, prefix: &str) -> String {
            let id = format!("{prefix}_{}", self.next_id);
            self.next_id += 1;
            id
        }

        fn add_folder(&mut self, parent: &str, name: &str) -> String {
            let id = self.alloc_id("fld");
            self.entries.push(MockDriveEntry {
                id: id.clone(),
                name: name.to_string(),
                parent: parent.to_string(),
                mime_type: FOLDER_MIME.to_string(),
                modified_time: "2026-12-27T10:00:00Z".to_string(),
                md5_checksum: None,
                content: Vec::new(),
                fail_markdown_export: false,
                plain_export_content: None,
                size_override: None,
                trashed: false,
            });
            id
        }

        fn add_file(
            &mut self,
            parent: &str,
            name: &str,
            mime_type: &str,
            modified_time: &str,
            content: &[u8],
        ) -> String {
            let id = self.alloc_id("file");
            self.add_file_with_id(&id, parent, name, mime_type, modified_time, content)
        }

        fn add_file_with_id(
            &mut self,
            id: &str,
            parent: &str,
            name: &str,
            mime_type: &str,
            modified_time: &str,
            content: &[u8],
        ) -> String {
            let md5 = if mime_type.starts_with(GOOGLE_WORKSPACE_MIME_PREFIX) {
                None
            } else {
                Some(sha256_hex(content)[..32].to_string())
            };
            self.entries.push(MockDriveEntry {
                id: id.to_string(),
                name: name.to_string(),
                parent: parent.to_string(),
                mime_type: mime_type.to_string(),
                modified_time: modified_time.to_string(),
                md5_checksum: md5,
                content: content.to_vec(),
                fail_markdown_export: false,
                plain_export_content: None,
                size_override: None,
                trashed: false,
            });
            id.to_string()
        }
    }

    struct MockHttpServer {
        api_base: String,
        upload_base: String,
        state: Arc<Mutex<MockDriveState>>,
        stop: Arc<AtomicBool>,
        handle: Option<thread::JoinHandle<()>>,
    }

    impl MockHttpServer {
        fn start(state: MockDriveState) -> Self {
            let listener = TcpListener::bind(("127.0.0.1", 0)).expect("bind mock drive server");
            let addr = listener.local_addr().expect("mock drive addr");
            listener.set_nonblocking(true).expect("nonblocking");

            let state = Arc::new(Mutex::new(state));
            let stop = Arc::new(AtomicBool::new(false));
            let state_srv = state.clone();
            let stop_srv = stop.clone();

            let handle = thread::spawn(move || {
                while !stop_srv.load(Ordering::Relaxed) {
                    match listener.accept() {
                        Ok((mut stream, _)) => {
                            if let Some(req) = read_http_req(&mut stream) {
                                let (status, content_type, body) =
                                    handle_mock_drive_request(&state_srv, &req);
                                let _ = write_http_bytes(&mut stream, status, content_type, &body);
                            }
                        }
                        Err(err) if err.kind() == std::io::ErrorKind::WouldBlock => {
                            thread::sleep(Duration::from_millis(5));
                        }
                        Err(_) => break,
                    }
                }
            });

            Self {
                api_base: format!("http://{addr}/drive/v3"),
                upload_base: format!("http://{addr}/upload/drive/v3"),
                state,
                stop,
                handle: Some(handle),
            }
        }

        fn client(&self) -> DriveApiClient {
            DriveApiClient::with_bases(&self.api_base, &self.upload_base)
        }
    }

    impl Drop for MockHttpServer {
        fn drop(&mut self) {
            self.stop.store(true, Ordering::Relaxed);
            if let Some(h) = self.handle.take() {
                let _ = h.join();
            }
        }
    }

    struct ParsedMockReq {
        method: String,
        target: String,
        headers: HashMap<String, String>,
        body: Vec<u8>,
    }

    fn read_http_req(stream: &mut TcpStream) -> Option<ParsedMockReq> {
        let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
        let mut raw = Vec::new();
        let mut buf = [0u8; 4096];
        let mut header_end = None;
        let mut content_length = 0usize;

        loop {
            match stream.read(&mut buf) {
                Ok(0) => break,
                Ok(n) => {
                    raw.extend_from_slice(&buf[..n]);
                    if header_end.is_none() {
                        if let Some(pos) = raw.windows(4).position(|w| w == b"\r\n\r\n") {
                            header_end = Some(pos + 4);
                            let head = String::from_utf8_lossy(&raw[..pos]);
                            for line in head.lines().skip(1) {
                                if let Some((k, v)) = line.split_once(':') {
                                    if k.trim().eq_ignore_ascii_case("content-length") {
                                        content_length = v.trim().parse().unwrap_or(0);
                                    }
                                }
                            }
                        }
                    }
                    if let Some(end) = header_end {
                        if raw.len() >= end + content_length {
                            break;
                        }
                    }
                }
                Err(_) => break,
            }
        }

        let end = header_end?;
        let head = String::from_utf8_lossy(&raw[..end - 4]);
        let mut lines = head.lines();
        let req_line = lines.next()?;
        let mut parts = req_line.split_whitespace();
        let method = parts.next()?.to_string();
        let target = parts.next()?.to_string();

        let mut headers = HashMap::new();
        for line in lines {
            if let Some((k, v)) = line.split_once(':') {
                headers.insert(k.trim().to_ascii_lowercase(), v.trim().to_string());
            }
        }

        let body_end = (end + content_length).min(raw.len());
        let body = raw[end..body_end].to_vec();
        Some(ParsedMockReq {
            method,
            target,
            headers,
            body,
        })
    }

    fn write_http_bytes(
        stream: &mut TcpStream,
        status: &str,
        content_type: &str,
        body: &[u8],
    ) -> std::io::Result<()> {
        let head = format!(
            "HTTP/1.1 {status}\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
            body.len()
        );
        stream.write_all(head.as_bytes())?;
        stream.write_all(body)?;
        stream.flush()
    }

    fn extract_quoted_before(haystack: &str, needle: &str) -> Option<String> {
        let idx = haystack.find(needle)?;
        let prefix = haystack[..idx].trim_end();
        let without_end = prefix.strip_suffix('\'')?;
        let start = without_end.rfind('\'')?;
        Some(without_end[start + 1..].to_string())
    }

    fn extract_quoted_after(haystack: &str, needle: &str) -> Option<String> {
        let idx = haystack.find(needle)?;
        let rest = &haystack[idx + needle.len()..];
        let end = rest.find('\'')?;
        Some(rest[..end].to_string())
    }

    fn parse_multipart_related(
        content_type: &str,
        body: &[u8],
    ) -> Option<(serde_json::Value, Vec<u8>)> {
        let boundary = content_type
            .split(';')
            .find_map(|p| p.trim().strip_prefix("boundary="))?
            .trim_matches('"');
        let delim = format!("--{boundary}");
        let delim_bytes = delim.as_bytes();

        let mut positions = Vec::new();
        let mut i = 0;
        while i + delim_bytes.len() <= body.len() {
            if &body[i..i + delim_bytes.len()] == delim_bytes {
                positions.push(i);
                i += delim_bytes.len();
            } else {
                i += 1;
            }
        }
        if positions.len() < 3 {
            return None;
        }

        let part1 = &body[positions[0] + delim_bytes.len()..positions[1]];
        let part2 = &body[positions[1] + delim_bytes.len()..positions[2]];

        let p1_body_start = part1.windows(4).position(|w| w == b"\r\n\r\n")? + 4;
        let p1_bytes = part1[p1_body_start..].strip_suffix(b"\r\n").unwrap_or(&part1[p1_body_start..]);
        let meta: serde_json::Value = serde_json::from_slice(p1_bytes).ok()?;

        let p2_body_start = part2.windows(4).position(|w| w == b"\r\n\r\n")? + 4;
        let p2_bytes = part2[p2_body_start..].strip_suffix(b"\r\n").unwrap_or(&part2[p2_body_start..]);
        Some((meta, p2_bytes.to_vec()))
    }

    fn handle_mock_drive_request(
        state_lock: &Arc<Mutex<MockDriveState>>,
        req: &ParsedMockReq,
    ) -> (&'static str, &'static str, Vec<u8>) {
        let mut state = state_lock.lock().unwrap();
        let expected_auth = format!("Bearer {}", state.expected_token);
        if req.headers.get("authorization").map(String::as_str) != Some(expected_auth.as_str()) {
            return (
                "401 Unauthorized",
                "application/json",
                br#"{"error":{"code":401,"message":"Invalid Credentials"}}"#.to_vec(),
            );
        }

        let parsed = Url::parse(&format!("http://127.0.0.1{}", req.target)).unwrap();
        let path = parsed.path().to_string();
        let query: HashMap<String, String> = parsed
            .query_pairs()
            .map(|(k, v)| (k.into_owned(), v.into_owned()))
            .collect();

        // GET /drive/v3/files
        if req.method == "GET" && path == "/drive/v3/files" {
            let q = query.get("q").map(String::as_str).unwrap_or("");
            let parent_filter = extract_quoted_before(q, " in parents");
            let name_filter = extract_quoted_after(q, "name = '");
            let folders_only = q.contains(&format!("mimeType = '{FOLDER_MIME}'"));

            let filtered: Vec<&MockDriveEntry> = state
                .entries
                .iter()
                .filter(|e| !e.trashed)
                .filter(|e| {
                    parent_filter
                        .as_deref()
                        .map(|p| e.parent == p)
                        .unwrap_or(true)
                })
                .filter(|e| {
                    name_filter
                        .as_deref()
                        .map(|n| e.name == n)
                        .unwrap_or(true)
                })
                .filter(|e| !folders_only || e.mime_type == FOLDER_MIME)
                .collect();

            let offset: usize = query
                .get("pageToken")
                .and_then(|t| t.strip_prefix("page_"))
                .and_then(|n| n.parse().ok())
                .unwrap_or(0);
            let limit = state.page_limit.max(1);
            let end = (offset + limit).min(filtered.len());
            let page_items: Vec<serde_json::Value> = filtered[offset..end]
                .iter()
                .map(|e| {
                    serde_json::json!({
                        "id": e.id,
                        "name": e.name,
                        "mimeType": e.mime_type,
                        "modifiedTime": e.modified_time,
                        "md5Checksum": e.md5_checksum,
                        "size": e.size_override.unwrap_or(e.content.len() as u64).to_string(),
                        "trashed": e.trashed,
                    })
                })
                .collect();
            let next_token = if end < filtered.len() {
                Some(format!("page_{end}"))
            } else {
                None
            };
            let payload = serde_json::json!({
                "files": page_items,
                "nextPageToken": next_token,
            });
            return (
                "200 OK",
                "application/json",
                serde_json::to_vec(&payload).unwrap(),
            );
        }

        // POST /drive/v3/files (create folder)
        if req.method == "POST" && path == "/drive/v3/files" {
            let meta: serde_json::Value = serde_json::from_slice(&req.body).unwrap();
            let name = meta["name"].as_str().unwrap().to_string();
            let parent = meta["parents"][0].as_str().unwrap_or("root").to_string();
            let id = state.add_folder(&parent, &name);
            let payload = serde_json::json!({ "id": id, "name": name });
            return (
                "200 OK",
                "application/json",
                serde_json::to_vec(&payload).unwrap(),
            );
        }

        // GET /drive/v3/files/{id}/export
        if req.method == "GET" && path.starts_with("/drive/v3/files/") && path.ends_with("/export")
        {
            let id = path
                .trim_start_matches("/drive/v3/files/")
                .trim_end_matches("/export");
            let mime = query.get("mimeType").map(String::as_str).unwrap_or("");
            if let Some(entry) = state.entries.iter().find(|e| e.id == id && !e.trashed) {
                if mime == "text/markdown" && entry.fail_markdown_export {
                    return (
                        "400 Bad Request",
                        "application/json",
                        br#"{"error":{"code":400,"message":"Export format text/markdown not supported"}}"#
                            .to_vec(),
                    );
                }
                if mime == "text/plain" {
                    let bytes = entry
                        .plain_export_content
                        .clone()
                        .unwrap_or_else(|| entry.content.clone());
                    return ("200 OK", "text/plain; charset=utf-8", bytes);
                }
                return ("200 OK", "application/octet-stream", entry.content.clone());
            }
            return (
                "404 Not Found",
                "application/json",
                br#"{"error":{"code":404,"message":"File not found"}}"#.to_vec(),
            );
        }

        // GET /drive/v3/files/{id}?alt=media
        if req.method == "GET"
            && path.starts_with("/drive/v3/files/")
            && query.get("alt").map(String::as_str) == Some("media")
        {
            let id = path.trim_start_matches("/drive/v3/files/");
            if let Some(entry) = state.entries.iter().find(|e| e.id == id && !e.trashed) {
                return ("200 OK", "application/octet-stream", entry.content.clone());
            }
            return (
                "404 Not Found",
                "application/json",
                br#"{"error":{"code":404,"message":"File not found"}}"#.to_vec(),
            );
        }

        // POST /upload/drive/v3/files?uploadType=multipart
        if req.method == "POST" && path == "/upload/drive/v3/files" {
            let ct = req
                .headers
                .get("content-type")
                .map(String::as_str)
                .unwrap_or("");
            let Some((meta, content)) = parse_multipart_related(ct, &req.body) else {
                return (
                    "400 Bad Request",
                    "application/json",
                    br#"{"error":{"code":400,"message":"Invalid multipart/related upload"}}"#
                        .to_vec(),
                );
            };
            let name = meta["name"].as_str().unwrap().to_string();
            let parent = meta["parents"][0].as_str().unwrap_or("root").to_string();
            let mime = guess_mime_type(&name);
            let id = state.add_file(&parent, &name, mime, "2026-12-27T11:00:00Z", &content);
            let entry = state.entries.iter().find(|e| e.id == id).unwrap();
            let payload = serde_json::json!({
                "id": entry.id,
                "name": entry.name,
                "mimeType": entry.mime_type,
                "modifiedTime": entry.modified_time,
                "md5Checksum": entry.md5_checksum,
                "size": entry.content.len().to_string(),
            });
            return (
                "200 OK",
                "application/json",
                serde_json::to_vec(&payload).unwrap(),
            );
        }

        // PATCH /upload/drive/v3/files/{id}?uploadType=media
        if req.method == "PATCH" && path.starts_with("/upload/drive/v3/files/") {
            let id = path.trim_start_matches("/upload/drive/v3/files/");
            state.patch_calls.push(id.to_string());
            let next_sec = state.next_id % 60;
            state.next_id += 1;
            if let Some(entry) = state.entries.iter_mut().find(|e| e.id == id && !e.trashed) {
                entry.content = req.body.clone();
                entry.modified_time = format!("2026-12-27T12:00:{next_sec:02}Z");
                entry.md5_checksum = Some(sha256_hex(&entry.content)[..32].to_string());
                let payload = serde_json::json!({
                    "id": entry.id,
                    "name": entry.name,
                    "mimeType": entry.mime_type,
                    "modifiedTime": entry.modified_time,
                    "md5Checksum": entry.md5_checksum,
                    "size": entry.content.len().to_string(),
                });
                return (
                    "200 OK",
                    "application/json",
                    serde_json::to_vec(&payload).unwrap(),
                );
            }
            return (
                "404 Not Found",
                "application/json",
                br#"{"error":{"code":404,"message":"File not found"}}"#.to_vec(),
            );
        }

        (
            "404 Not Found",
            "application/json",
            br#"{"error":{"code":404,"message":"Unhandled route"}}"#.to_vec(),
        )
    }

    #[test]
    fn local_mirror_dir_sanitizes_folder_id() {
        let normal = local_mirror_dir("1AbC_dEf-99");
        assert!(normal.ends_with(Path::new("rustidian").join("drive").join("1AbC_dEf-99")));

        let traversal = local_mirror_dir("../../etc/passwd");
        let leaf = traversal.file_name().unwrap().to_string_lossy();
        assert!(!leaf.contains('/'));
        assert!(!leaf.contains(".."));
        assert!(traversal.parent().unwrap().ends_with("drive"));

        let empty = local_mirror_dir("   ");
        assert_eq!(empty.file_name().unwrap(), "default");
    }

    #[test]
    fn ensure_rustidian_folder_creates_then_reuses_and_lists_paginated() {
        let mut mock = MockDriveState::new("tok_123");
        mock.page_limit = 2; // Force pagination across multiple pages
        mock.add_folder("root", "Work");
        mock.add_folder("root", "Archive");
        mock.add_folder("root", "Journal");

        let server = MockHttpServer::start(mock);
        let client = server.client();

        let created = client
            .ensure_rustidian_folder("tok_123")
            .expect("create Rustidian folder");
        assert_eq!(created.name, RUSTIDIAN_FOLDER_NAME);

        let reused = client
            .ensure_rustidian_folder("tok_123")
            .expect("reuse Rustidian folder");
        assert_eq!(reused.id, created.id);

        let folders = client
            .list_remote_folders("tok_123", None)
            .expect("list paginated folders");
        let names: Vec<&str> = folders.iter().map(|f| f.name.as_str()).collect();
        assert_eq!(names, vec!["Archive", "Journal", "Rustidian", "Work"]);
    }

    #[test]
    fn sync_initial_pull_with_exports_and_incremental_push() {
        let mut mock = MockDriveState::new("tok_sync");
        mock.page_limit = 2;
        let root_id = mock.add_folder("root", "Rustidian");
        let sub_id = mock.add_folder(&root_id, "Research");

        let note_id = mock.add_file(
            &root_id,
            "Index.md",
            "text/markdown",
            "2026-12-27T10:00:00Z",
            b"# Index\n\nSee [[Paper]].\n",
        );
        mock.add_file(
            &sub_id,
            "Paper.md",
            "text/markdown",
            "2026-12-27T10:01:00Z",
            b"# Paper\n\nDetailed notes.\n",
        );
        // Google Doc exported cleanly as text/markdown
        mock.add_file(
            &root_id,
            "Meeting Notes",
            GDOC_MIME,
            "2026-12-27T10:02:00Z",
            b"# Meeting Notes\n\n- Action item 1\n",
        );
        // Google Doc whose text/markdown export fails -> falls back to text/plain
        let fallback_doc_id = mock.add_file(
            &root_id,
            "Legacy Memo",
            GDOC_MIME,
            "2026-12-27T10:03:00Z",
            b"",
        );
        if let Some(doc) = mock.entries.iter_mut().find(|e| e.id == fallback_doc_id) {
            doc.fail_markdown_export = true;
            doc.plain_export_content = Some(b"Plain text fallback body".to_vec());
        }
        // Google Sheet exported to CSV
        mock.add_file(
            &root_id,
            "Budget",
            GSHEET_MIME,
            "2026-12-27T10:04:00Z",
            b"Item,Cost\nServer,12\n",
        );

        let server = MockHttpServer::start(mock);
        let client = server.client();
        let local_dir = temp_mirror_dir("pull_push");

        // 1. Initial pull
        let report1 = client
            .sync_folder("tok_sync", &root_id, &local_dir)
            .expect("initial sync");
        assert_eq!(report1.pulled, 5);
        assert_eq!(report1.pushed, 0);
        assert_eq!(report1.deleted, 0);
        assert_eq!(report1.conflicts, 0);

        assert_eq!(
            fs::read_to_string(local_dir.join("Index.md")).unwrap(),
            "# Index\n\nSee [[Paper]].\n"
        );
        assert_eq!(
            fs::read_to_string(local_dir.join("Research/Paper.md")).unwrap(),
            "# Paper\n\nDetailed notes.\n"
        );
        assert_eq!(
            fs::read_to_string(local_dir.join("Meeting Notes.md")).unwrap(),
            "# Meeting Notes\n\n- Action item 1\n"
        );
        assert_eq!(
            fs::read_to_string(local_dir.join("Legacy Memo.md")).unwrap(),
            "Plain text fallback body"
        );
        assert_eq!(
            fs::read_to_string(local_dir.join("Budget.csv")).unwrap(),
            "Item,Cost\nServer,12\n"
        );
        assert!(local_dir.join(SYNC_STATE_FILENAME).is_file());

        // 2. Immediate second sync is a clean no-op
        let report2 = client
            .sync_folder("tok_sync", &root_id, &local_dir)
            .expect("idempotent resync");
        assert_eq!(report2.pulled, 0);
        assert_eq!(report2.pushed, 0);
        assert_eq!(report2.deleted, 0);
        assert_eq!(report2.conflicts, 0);
        assert_eq!(report2.summary(), "Already up to date");

        // 3. Incremental push: edit existing file, add new nested file, add ignored dotfiles
        fs::write(local_dir.join("Index.md"), "# Index\n\nUpdated locally!\n").unwrap();
        fs::create_dir_all(local_dir.join("Journal")).unwrap();
        fs::write(local_dir.join("Journal/Day1.md"), "# Day 1\n\nHello Drive\n").unwrap();
        fs::write(local_dir.join(".rustidian-colors.json"), "{}").unwrap();
        fs::create_dir_all(local_dir.join(".git")).unwrap();
        fs::write(local_dir.join(".git/HEAD"), "ref: refs/heads/main").unwrap();

        let report3 = client
            .sync_folder("tok_sync", &root_id, &local_dir)
            .expect("incremental push");
        assert_eq!(report3.pulled, 0);
        assert_eq!(report3.pushed, 2);
        assert_eq!(report3.conflicts, 0);

        // Verify mock Drive state received the update and new nested folder + file (and no dotfiles!)
        let st = server.state.lock().unwrap();
        let updated_index = st.entries.iter().find(|e| e.id == note_id).unwrap();
        assert_eq!(updated_index.content, b"# Index\n\nUpdated locally!\n");

        let journal_folder = st
            .entries
            .iter()
            .find(|e| e.parent == root_id && e.name == "Journal" && e.mime_type == FOLDER_MIME)
            .expect("Journal subfolder created remotely");
        let day1 = st
            .entries
            .iter()
            .find(|e| e.parent == journal_folder.id && e.name == "Day1.md")
            .expect("Day1.md uploaded into Journal");
        assert_eq!(day1.content, b"# Day 1\n\nHello Drive\n");
        assert!(
            !st.entries
                .iter()
                .any(|e| e.name.starts_with('.') || e.name == "HEAD"),
            "dotfiles and .git must never be pushed"
        );

        let _ = fs::remove_dir_all(&local_dir);
    }

    #[test]
    fn sync_remote_deletion_cleanup_and_local_edit_protection() {
        let mut mock = MockDriveState::new("tok_del");
        let root_id = mock.add_folder("root", "Rustidian");
        let clean_id = mock.add_file(
            &root_id,
            "DeleteMe.md",
            "text/markdown",
            "2026-12-27T10:00:00Z",
            b"Old content",
        );
        let edited_id = mock.add_file(
            &root_id,
            "KeepMyEdits.md",
            "text/markdown",
            "2026-12-27T10:00:00Z",
            b"Original",
        );

        let server = MockHttpServer::start(mock);
        let client = server.client();
        let local_dir = temp_mirror_dir("remote_del");

        client
            .sync_folder("tok_del", &root_id, &local_dir)
            .expect("initial pull");
        assert!(local_dir.join("DeleteMe.md").is_file());
        assert!(local_dir.join("KeepMyEdits.md").is_file());

        // Trash both files remotely, but modify KeepMyEdits.md locally!
        {
            let mut st = server.state.lock().unwrap();
            for entry in &mut st.entries {
                if entry.id == clean_id || entry.id == edited_id {
                    entry.trashed = true;
                }
            }
        }
        fs::write(local_dir.join("KeepMyEdits.md"), "Important unsaved local edits").unwrap();

        let report = client
            .sync_folder("tok_del", &root_id, &local_dir)
            .expect("sync after remote deletions");

        // Unmodified file was cleanly deleted locally; locally edited file was preserved & re-pushed!
        assert_eq!(report.deleted, 1);
        assert_eq!(report.pushed, 1);
        assert!(!local_dir.join("DeleteMe.md").exists());
        assert_eq!(
            fs::read_to_string(local_dir.join("KeepMyEdits.md")).unwrap(),
            "Important unsaved local edits"
        );

        let _ = fs::remove_dir_all(&local_dir);
    }

    #[test]
    fn sync_conflict_creates_nondestructive_copy() {
        let mut mock = MockDriveState::new("tok_conf");
        let root_id = mock.add_folder("root", "Rustidian");
        let note_id = mock.add_file(
            &root_id,
            "Architecture.md",
            "text/markdown",
            "2026-12-27T10:00:00Z",
            b"Version 1",
        );

        let server = MockHttpServer::start(mock);
        let client = server.client();
        let local_dir = temp_mirror_dir("conflict");

        client
            .sync_folder("tok_conf", &root_id, &local_dir)
            .expect("initial sync");

        // Diverge BOTH remote and local!
        {
            let mut st = server.state.lock().unwrap();
            let entry = st.entries.iter_mut().find(|e| e.id == note_id).unwrap();
            entry.content = b"Version 2 (Remote edit)".to_vec();
            entry.modified_time = "2026-12-27T11:30:00Z".to_string();
            entry.md5_checksum = Some(sha256_hex(&entry.content)[..32].to_string());
        }
        fs::write(local_dir.join("Architecture.md"), "Version 2 (Local edit)").unwrap();

        let report = client
            .sync_folder("tok_conf", &root_id, &local_dir)
            .expect("conflict sync");

        assert_eq!(report.conflicts, 1);
        assert_eq!(report.pulled, 1);
        assert_eq!(report.pushed, 0);

        // Original path holds remote version; conflict copy holds local version with zero data loss!
        assert_eq!(
            fs::read_to_string(local_dir.join("Architecture.md")).unwrap(),
            "Version 2 (Remote edit)"
        );

        let expected_conflict_name = format!(
            "Architecture (Conflict {}).md",
            Utc::now().format("%Y-%m-%d")
        );
        let conflict_path = local_dir.join(&expected_conflict_name);
        assert!(
            conflict_path.is_file(),
            "expected conflict copy at {}",
            conflict_path.display()
        );
        assert_eq!(
            fs::read_to_string(&conflict_path).unwrap(),
            "Version 2 (Local edit)"
        );

        let _ = fs::remove_dir_all(&local_dir);
    }

    #[test]
    fn sync_google_workspace_exports_are_pull_only_and_never_patched() {
        let mut mock = MockDriveState::new("tok_ws");
        let root_id = mock.add_folder("root", "Rustidian");
        let doc_id = mock.add_file(
            &root_id,
            "Roadmap",
            GDOC_MIME,
            "2026-12-27T10:00:00Z",
            b"# Roadmap v1\n",
        );
        let sheet_id = mock.add_file(
            &root_id,
            "Metrics",
            GSHEET_MIME,
            "2026-12-27T10:00:00Z",
            b"Metric,Value\nUsers,42\n",
        );

        let server = MockHttpServer::start(mock);
        let client = server.client();
        let local_dir = temp_mirror_dir("workspace_pull_only");

        let report1 = client
            .sync_folder("tok_ws", &root_id, &local_dir)
            .expect("initial workspace pull");
        assert_eq!(report1.pulled, 2);
        assert_eq!(report1.pushed, 0);

        // User edits both exported snapshots locally
        fs::write(local_dir.join("Roadmap.md"), "# Roadmap local scratchpad\n").unwrap();
        fs::write(local_dir.join("Metrics.csv"), "Metric,Value\nUsers,999\n").unwrap();

        // Next sync MUST NOT PATCH native Google Docs/Sheets IDs, and must preserve local edits!
        let report2 = client
            .sync_folder("tok_ws", &root_id, &local_dir)
            .expect("sync with local edits on exported workspace files");
        assert_eq!(report2.pushed, 0);
        assert_eq!(report2.pulled, 0);
        assert!(
            server.state.lock().unwrap().patch_calls.is_empty(),
            "native Google Workspace file IDs must never be PATCHed"
        );
        assert_eq!(
            fs::read_to_string(local_dir.join("Roadmap.md")).unwrap(),
            "# Roadmap local scratchpad\n"
        );
        assert_eq!(
            fs::read_to_string(local_dir.join("Metrics.csv")).unwrap(),
            "Metric,Value\nUsers,999\n"
        );

        // Remote Google Doc changes -> Pass 2 preserves local edits in a conflict copy & pulls remote
        {
            let mut st = server.state.lock().unwrap();
            let doc = st.entries.iter_mut().find(|e| e.id == doc_id).unwrap();
            doc.content = b"# Roadmap v2 (Remote)\n".to_vec();
            doc.modified_time = "2026-12-27T11:45:00Z".to_string();
            let sheet = st.entries.iter().find(|e| e.id == sheet_id).unwrap();
            assert_eq!(sheet.content, b"Metric,Value\nUsers,42\n");
        }

        let report3 = client
            .sync_folder("tok_ws", &root_id, &local_dir)
            .expect("conflict pull on modified workspace doc");
        assert_eq!(report3.conflicts, 1);
        assert_eq!(report3.pulled, 1);
        assert_eq!(report3.pushed, 0);
        assert!(server.state.lock().unwrap().patch_calls.is_empty());
        assert_eq!(
            fs::read_to_string(local_dir.join("Roadmap.md")).unwrap(),
            "# Roadmap v2 (Remote)\n"
        );
        let conflict_name = format!("Roadmap (Conflict {}).md", Utc::now().format("%Y-%m-%d"));
        assert_eq!(
            fs::read_to_string(local_dir.join(&conflict_name)).unwrap(),
            "# Roadmap local scratchpad\n"
        );

        let _ = fs::remove_dir_all(&local_dir);
    }

    #[test]
    fn sync_handles_case_prefix_and_file_folder_collisions_cleanly() {
        let mut mock = MockDriveState::new("tok_col");
        let root_id = mock.add_folder("root", "Rustidian");

        // Folder + sibling file with the exact same name (no EISDIR!)
        let specs_folder_id = mock.add_folder(&root_id, "Specs");
        mock.add_file_with_id(
            "file_spec_child",
            &specs_folder_id,
            "API.md",
            "text/markdown",
            "2026-12-27T10:00:00Z",
            b"# API\n",
        );
        mock.add_file_with_id(
            "file_spec_sibling",
            &root_id,
            "Specs",
            "text/plain",
            "2026-12-27T10:00:00Z",
            b"sibling file named Specs",
        );

        // Case-insensitive collisions + identical names whose IDs share the same 6-char prefix ("file10")
        mock.add_file_with_id(
            "file_100",
            &root_id,
            "Notes.md",
            "text/markdown",
            "2026-12-27T10:00:00Z",
            b"content A",
        );
        mock.add_file_with_id(
            "file_101",
            &root_id,
            "notes.md",
            "text/markdown",
            "2026-12-27T10:00:00Z",
            b"content B",
        );
        mock.add_file_with_id(
            "file_102",
            &root_id,
            "Notes.md",
            "text/markdown",
            "2026-12-27T10:00:00Z",
            b"content C",
        );

        let server = MockHttpServer::start(mock);
        let client = server.client();
        let local_dir = temp_mirror_dir("collisions");

        let report1 = client
            .sync_folder("tok_col", &root_id, &local_dir)
            .expect("sync with collisions must succeed without EISDIR");
        assert_eq!(report1.pulled, 5);
        assert_eq!(report1.conflicts, 0);
        assert_eq!(report1.pushed, 0);

        // All 5 distinct contents must exist as separate local files on disk
        let local_files = collect_local_files(&local_dir);
        assert_eq!(local_files.len(), 5, "expected 5 distinct local files: {local_files:?}");
        let mut contents: Vec<String> = local_files
            .iter()
            .map(|(_, abs)| fs::read_to_string(abs).unwrap())
            .collect();
        contents.sort();
        assert_eq!(
            contents,
            vec![
                "# API\n",
                "content A",
                "content B",
                "content C",
                "sibling file named Specs",
            ]
        );
        assert!(local_dir.join("Specs").is_dir());
        assert!(local_dir.join("Specs/API.md").is_file());

        // Second sync must be a clean no-op (no false conflicts, no bogus pushes!)
        let report2 = client
            .sync_folder("tok_col", &root_id, &local_dir)
            .expect("second collision sync");
        assert_eq!(report2.pulled, 0);
        assert_eq!(report2.pushed, 0);
        assert_eq!(report2.conflicts, 0);
        assert!(server.state.lock().unwrap().patch_calls.is_empty());

        let _ = fs::remove_dir_all(&local_dir);
    }

    #[test]
    fn sync_skips_oversized_media_and_only_applies_ignored_dirs_to_folders() {
        let mut mock = MockDriveState::new("tok_edge");
        let root_id = mock.add_folder("root", "Rustidian");

        // Regular Google Doc named "build" & file named "target" MUST be pulled (not ignored as dirs!)
        mock.add_file(
            &root_id,
            "build",
            GDOC_MIME,
            "2026-12-27T10:00:00Z",
            b"# Build Runbook\n",
        );
        mock.add_file(
            &root_id,
            "target",
            "text/plain",
            "2026-12-27T10:00:00Z",
            b"quarterly targets",
        );

        // Folder named "node_modules" MUST be skipped
        let nm_id = mock.add_folder(&root_id, "node_modules");
        mock.add_file(
            &nm_id,
            "junk.js",
            "application/javascript",
            "2026-12-27T10:00:00Z",
            b"console.log(1);",
        );

        // Oversized >50 MiB remote media file MUST be skipped without failing sync
        let huge_id = mock.add_file(
            &root_id,
            "Recording.mov",
            "video/quicktime",
            "2026-12-27T10:00:00Z",
            b"placeholder",
        );
        if let Some(entry) = mock.entries.iter_mut().find(|e| e.id == huge_id) {
            entry.size_override = Some(MAX_SYNC_FILE_BYTES + 1024);
        }

        let server = MockHttpServer::start(mock);
        let client = server.client();
        let local_dir = temp_mirror_dir("size_and_ignored");

        let report = client
            .sync_folder("tok_edge", &root_id, &local_dir)
            .expect("sync should skip oversized media and ignored dirs cleanly");
        assert_eq!(report.pulled, 2);
        assert_eq!(report.pushed, 0);
        assert_eq!(
            fs::read_to_string(local_dir.join("build.md")).unwrap(),
            "# Build Runbook\n"
        );
        assert_eq!(
            fs::read_to_string(local_dir.join("target")).unwrap(),
            "quarterly targets"
        );
        assert!(!local_dir.join("node_modules").exists());
        assert!(!local_dir.join("Recording.mov").exists());

        let _ = fs::remove_dir_all(&local_dir);
    }
}
