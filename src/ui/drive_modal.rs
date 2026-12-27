use std::path::Path;
use std::time::{Duration, UNIX_EPOCH};

use chrono::{DateTime, Local};
use gpui::{Context, Div, FontWeight, MouseButton, SharedString, div, prelude::*, px, rgb};

use crate::assets::{
    ICON_ALERT, ICON_CHECK, ICON_CHEVRON_DOWN, ICON_CHEVRON_RIGHT, ICON_CLOSE, ICON_CLOUD,
    ICON_EXTERNAL, ICON_FOLDER, ICON_FOLDER_OPEN, ICON_REFRESH, ICON_USER,
};
use crate::theme::Theme;
use crate::ui::app::RustidianApp;
use crate::ui::primitives::{
    ButtonVariant, action_button, icon, section_heading, segmented_item, segmented_track,
    status_dot, tool_button,
};
use crate::ui::tooltip::{TooltipExt, mod_shortcut};
use crate::vault::drive::{
    CloudProvider, DetectedDrive, GOOGLE_DRIVE_DOWNLOAD_URL, SavedLocation, path_is_within,
    paths_match, shorten_home_path,
};
use crate::vault::drive_oauth::{
    DriveScope, GOOGLE_CLOUD_CONSOLE_CREDENTIALS_URL, OAuthClientSource, OAuthTokens,
    has_bundled_client_id, is_valid_broker_url, is_valid_google_client_id,
};
use crate::vault::drive_sync::{RUSTIDIAN_FOLDER_NAME, local_mirror_dir};

/// Active tab inside the Cloud Drive connection modal.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum DriveModalTab {
    /// Tier 1: Zero-OAuth local mount auto-discovery (Google Drive for Desktop, iCloud, OneDrive, Dropbox).
    #[default]
    LocalDrives,
    /// Tier 2: In-app Google OAuth 2.0 PKCE sign-in + Drive API v3 bidirectional local mirror sync.
    GoogleAccount,
}

impl RustidianApp {
    /// Cloud Drive & Recent Vaults floating dialog (`rounded(12px)`, `--noi` shadow)
    /// uniting Tier 1 (`Local Drives`) and Tier 2 (`Google Account` OAuth PKCE + Drive API v3 sync).
    ///
    /// Strictly obeys Giấy UI rules:
    /// - Floating dialog container uses `Theme::RADIUS_DIALOG` (`12px`) with `Theme::overlay_shadow()`.
    /// - Content cards inside remain square paper (`0px`); dashed borders mark unconnected/pending states.
    /// - Only interactive controls (buttons, segmented pills, subfolder/folder chips, clickable rows) are rounded.
    /// - Every interactive button and row carries a 1.5-second `.paper_tooltip(...)`.
    pub(crate) fn render_drive_modal(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let active_tab = self.drive_modal_tab;
        let drives = self.detected_drives.clone();
        let recents = self.recent_locations.locations().to_vec();
        let active_root = self.vault.root.clone();
        let signed_in_tokens = self.oauth_tokens.clone();
        let signed_in_email = signed_in_tokens
            .as_ref()
            .and_then(|t| t.email.clone());
        let is_signed_in = signed_in_tokens.is_some();

        let google_drive_count = drives
            .iter()
            .filter(|d| d.provider == CloudProvider::GoogleDrive)
            .count();
        let has_google_drive = google_drive_count > 0;

        let subtitle = match active_tab {
            DriveModalTab::LocalDrives => {
                if has_google_drive {
                    if google_drive_count == 1 {
                        "Google Drive mounted locally · 1-click connect, zero OAuth".to_string()
                    } else {
                        format!("{google_drive_count} Google Drive mounts ready · 1-click connect")
                    }
                } else if !drives.is_empty() {
                    format!(
                        "{} cloud {} detected · Zero OAuth setup",
                        drives.len(),
                        if drives.len() == 1 { "drive" } else { "drives" }
                    )
                } else {
                    "Instant local mount discovery · Or connect via Google Account tab".to_string()
                }
            }
            DriveModalTab::GoogleAccount => {
                if let Some(email) = &signed_in_email {
                    format!("Signed in as {email} · Tokens stored in OS Keychain")
                } else if is_signed_in {
                    "Signed in with Google · Tokens stored in OS Keychain".to_string()
                } else if self.oauth_config.has_valid_client_id()
                    && self
                        .oauth_config
                        .effective_broker_url()
                        .as_deref()
                        .is_none_or(is_valid_broker_url)
                {
                    "1-click OAuth 2.0 PKCE sign-in · Bidirectional local mirror sync".to_string()
                } else {
                    "In-app OAuth 2.0 PKCE sign-in · Bidirectional local mirror sync".to_string()
                }
            }
        };

        let header_refresh_tip = match active_tab {
            DriveModalTab::LocalDrives => {
                "Re-scan mounted Google Drive and cloud storage folders"
            }
            DriveModalTab::GoogleAccount => {
                if is_signed_in {
                    "Refresh remote Google Drive folders"
                } else {
                    "Re-scan local cloud mounts"
                }
            }
        };

        let footer_hint = match active_tab {
            DriveModalTab::LocalDrives => {
                "Tip: Pick a single subfolder on large Drives for instant graph indexing."
            }
            DriveModalTab::GoogleAccount => {
                "Google Docs export to Markdown; sync conflicts are always preserved as separate copies."
            }
        };

        div()
            .id("drive-modal-scrim")
            .absolute()
            .inset_0()
            .bg(Theme::scrim())
            .flex()
            .items_start()
            .justify_center()
            .pt(px(48.))
            .px(px(16.))
            .pb(px(24.))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, window, cx| {
                    this.close_drive_modal(window, cx);
                }),
            )
            .child(
                div()
                    .id("drive-modal-card")
                    .w(px(640.))
                    .max_h(px(640.))
                    .bg(Theme::paper())
                    .rounded(px(Theme::RADIUS_DIALOG))
                    .shadow(Theme::overlay_shadow())
                    .overflow_hidden()
                    .flex()
                    .flex_col()
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    // ── Header + Concentric Tab Switcher ─────────────────────
                    .child(
                        div()
                            .flex_shrink_0()
                            .flex()
                            .flex_col()
                            .gap(px(10.))
                            .px(px(16.))
                            .py(px(12.))
                            .border_b_1()
                            .border_color(Theme::hairline())
                            // Title row
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .justify_between()
                                    .gap(px(12.))
                                    .child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .gap(px(10.))
                                            .min_w_0()
                                            .child(icon(ICON_CLOUD, 18.0, Theme::ink()))
                                            .child(
                                                div()
                                                    .flex()
                                                    .flex_col()
                                                    .gap(px(1.))
                                                    .min_w_0()
                                                    .child(
                                                        div()
                                                            .font_weight(FontWeight::SEMIBOLD)
                                                            .text_size(px(Theme::TEXT_BODY))
                                                            .text_color(Theme::ink())
                                                            .child("Connect Cloud Drive"),
                                                    )
                                                    .child(
                                                        div()
                                                            .w_full()
                                                            .min_w_0()
                                                            .overflow_hidden()
                                                            .whitespace_nowrap()
                                                            .text_ellipsis()
                                                            .text_size(px(Theme::TEXT_SM))
                                                            .text_color(Theme::ink_muted())
                                                            .child(subtitle),
                                                    ),
                                            ),
                                    )
                                    .child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .gap(px(4.))
                                            .flex_shrink_0()
                                            .child(
                                                tool_button(
                                                    "drive-modal-rescan",
                                                    ICON_REFRESH,
                                                    false,
                                                )
                                                .paper_tooltip(header_refresh_tip)
                                                .on_click(cx.listener(move |this, _, _, cx| {
                                                    match this.drive_modal_tab {
                                                        DriveModalTab::LocalDrives => {
                                                            this.rescan_drives(cx);
                                                        }
                                                        DriveModalTab::GoogleAccount => {
                                                            if this.oauth_tokens.is_some() {
                                                                this.refresh_remote_drive_folders(
                                                                    cx,
                                                                );
                                                            } else {
                                                                this.rescan_drives(cx);
                                                            }
                                                        }
                                                    }
                                                })),
                                            )
                                            .child(
                                                tool_button(
                                                    "drive-modal-close",
                                                    ICON_CLOSE,
                                                    false,
                                                )
                                                .paper_tooltip_with_shortcut("Close", "Esc")
                                                .on_click(cx.listener(|this, _, window, cx| {
                                                    this.close_drive_modal(window, cx);
                                                })),
                                            ),
                                    ),
                            )
                            // Concentric segmented tab control (`Local Drives` | `Google Account`)
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .justify_between()
                                    .gap(px(10.))
                                    .child(
                                        segmented_track()
                                            .child(
                                                segmented_item(
                                                    "drive-tab-local",
                                                    "Local Drives",
                                                    Some(ICON_FOLDER_OPEN),
                                                    active_tab == DriveModalTab::LocalDrives,
                                                )
                                                .paper_tooltip(
                                                    "Zero-OAuth auto-discovery for Google Drive for Desktop, iCloud, OneDrive & Dropbox",
                                                )
                                                .on_click(cx.listener(|this, _, _, cx| {
                                                    this.drive_modal_tab =
                                                        DriveModalTab::LocalDrives;
                                                    cx.notify();
                                                })),
                                            )
                                            .child(
                                                segmented_item(
                                                    "drive-tab-google",
                                                    "Google Account",
                                                    Some(ICON_USER),
                                                    active_tab == DriveModalTab::GoogleAccount,
                                                )
                                                .paper_tooltip(
                                                    "Sign in directly with Google OAuth 2.0 PKCE and sync a Drive folder locally",
                                                )
                                                .on_click(cx.listener(|this, _, _, cx| {
                                                    this.drive_modal_tab =
                                                        DriveModalTab::GoogleAccount;
                                                    if this.oauth_tokens.is_some()
                                                        && this.remote_folders.is_empty()
                                                        && !this.drive_syncing
                                                    {
                                                        this.refresh_remote_drive_folders(cx);
                                                    }
                                                    cx.notify();
                                                })),
                                            ),
                                    )
                                    // Live connection status pill on the right of the tab bar
                                    .child(self.render_header_status_badge(
                                        has_google_drive,
                                        is_signed_in,
                                        signed_in_email.as_deref(),
                                    )),
                            ),
                    )
                    // ── Scrollable Tab Body ──────────────────────────────────
                    .child(
                        div()
                            .id("drive-modal-body")
                            .flex_1()
                            .min_h_0()
                            .overflow_y_scroll()
                            .p(px(16.))
                            .flex()
                            .flex_col()
                            .gap(px(16.))
                            .when(active_tab == DriveModalTab::LocalDrives, |this| {
                                this.child(self.render_local_drives_tab(
                                    drives,
                                    recents,
                                    &active_root,
                                    has_google_drive,
                                    cx,
                                ))
                            })
                            .when(active_tab == DriveModalTab::GoogleAccount, |this| {
                                this.child(self.render_google_account_tab(
                                    signed_in_tokens,
                                    &active_root,
                                    cx,
                                ))
                            }),
                    )
                    // ── Footer ───────────────────────────────────────────────
                    .child(
                        div()
                            .flex_shrink_0()
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap(px(12.))
                            .px(px(16.))
                            .py(px(10.))
                            .bg(Theme::surface())
                            .border_t_1()
                            .border_color(Theme::hairline())
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .text_size(px(11.))
                                    .text_color(Theme::ink_muted())
                                    .child(footer_hint),
                            )
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(6.))
                                    .flex_shrink_0()
                                    .when(active_tab == DriveModalTab::LocalDrives, |this| {
                                        this.child(
                                            action_button(
                                                "drive-footer-manual",
                                                "Choose Folder...",
                                                Some(ICON_FOLDER_OPEN),
                                                ButtonVariant::Secondary,
                                            )
                                            .paper_tooltip_with_shortcut(
                                                "Choose any local or cloud folder as a vault",
                                                mod_shortcut("O"),
                                            )
                                            .on_click(cx.listener(|this, _, window, cx| {
                                                this.close_drive_modal(window, cx);
                                                this.prompt_open_folder(cx);
                                            })),
                                        )
                                    })
                                    .child(
                                        action_button(
                                            "drive-footer-done",
                                            "Done",
                                            None,
                                            ButtonVariant::Ghost,
                                        )
                                        .paper_tooltip_with_shortcut("Close dialog", "Esc")
                                        .on_click(cx.listener(|this, _, window, cx| {
                                            this.close_drive_modal(window, cx);
                                        })),
                                    ),
                            ),
                    ),
            )
    }

    fn render_header_status_badge(
        &self,
        has_google_drive: bool,
        is_signed_in: bool,
        signed_in_email: Option<&str>,
    ) -> impl IntoElement {
        if self.drive_syncing {
            div()
                .flex()
                .items_center()
                .gap(px(5.))
                .flex_shrink_0()
                .font_family(Theme::font_mono())
                .text_size(px(11.))
                .text_color(Theme::ballpoint_blue())
                .child(status_dot(Theme::ballpoint_blue()))
                .child("Syncing...")
                .into_any_element()
        } else if self.oauth_signing_in {
            div()
                .flex()
                .items_center()
                .gap(px(5.))
                .flex_shrink_0()
                .font_family(Theme::font_mono())
                .text_size(px(11.))
                .text_color(Theme::ballpoint_blue())
                .child(status_dot(Theme::ballpoint_blue()))
                .child("Awaiting sign-in...")
                .into_any_element()
        } else if is_signed_in {
            let label = signed_in_email
                .map(str::to_string)
                .unwrap_or_else(|| "Google Account".to_string());
            div()
                .flex()
                .items_center()
                .gap(px(5.))
                .max_w(px(230.))
                .min_w_0()
                .font_family(Theme::font_mono())
                .text_size(px(11.))
                .text_color(Theme::added_green())
                .child(status_dot(Theme::added_green()))
                .child(
                    div()
                        .min_w_0()
                        .overflow_hidden()
                        .whitespace_nowrap()
                        .text_ellipsis()
                        .child(label),
                )
                .into_any_element()
        } else if has_google_drive {
            div()
                .flex()
                .items_center()
                .gap(px(5.))
                .flex_shrink_0()
                .font_family(Theme::font_mono())
                .text_size(px(11.))
                .text_color(Theme::ink_muted())
                .child(status_dot(rgb(CloudProvider::GoogleDrive.accent_hex())))
                .child("Drive mounted")
                .into_any_element()
        } else {
            div().into_any_element()
        }
    }

    // ── Tier 1: Local Cloud Mounts Tab ───────────────────────────────────────

    fn render_local_drives_tab(
        &self,
        drives: Vec<DetectedDrive>,
        recents: Vec<SavedLocation>,
        active_root: &Path,
        has_google_drive: bool,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        div()
            .flex()
            .flex_col()
            .gap(px(16.))
            // Square `0px` dashed paper card whenever Google Drive for Desktop is not mounted
            .when(!has_google_drive, |this| {
                this.child(self.render_missing_gdrive_card(cx))
            })
            // Detected Cloud Drives section
            .when(!drives.is_empty(), |this| {
                let count = drives.len();
                this.child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(8.))
                        .child(section_heading("Detected Drives", Some(count)))
                        .children(drives.into_iter().enumerate().map(|(idx, drive)| {
                            let emphasize =
                                idx == 0 && drive.provider == CloudProvider::GoogleDrive;
                            self.render_detected_drive_card(
                                idx,
                                drive,
                                active_root,
                                emphasize,
                                cx,
                            )
                        })),
                )
            })
            // Recent Vaults & Drives section
            .when(!recents.is_empty(), |this| {
                let count = recents.len();
                this.child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(6.))
                        .child(section_heading("Recent Vaults & Drives", Some(count)))
                        .child(
                            div()
                                .bg(Theme::paper())
                                .border_1()
                                .border_color(Theme::hairline())
                                .flex()
                                .flex_col()
                                .children(recents.into_iter().enumerate().map(|(idx, loc)| {
                                    self.render_recent_location_row(
                                        idx,
                                        loc,
                                        active_root,
                                        idx > 0,
                                        cx,
                                    )
                                })),
                        ),
                )
            })
    }

    /// Square `0px` dashed paper card displayed when no Google Drive mount is detected.
    fn render_missing_gdrive_card(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let mount_hint = if cfg!(target_os = "macos") {
            "Auto-detects ~/Library/CloudStorage/GoogleDrive-* and /Volumes/GoogleDrive"
        } else if cfg!(target_os = "windows") {
            "Auto-detects D:\\..Z:\\My Drive and %USERPROFILE%\\Google Drive"
        } else {
            "Auto-detects ~/Google Drive when mounted locally"
        };

        div()
            .bg(Theme::surface())
            .border_1()
            .border_dashed()
            .border_color(Theme::rule())
            .p(px(14.))
            .flex()
            .flex_col()
            .gap(px(10.))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .child(status_dot(rgb(CloudProvider::GoogleDrive.accent_hex())))
                    .child(
                        div()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_size(px(Theme::TEXT_UI))
                            .text_color(Theme::ink())
                            .child("Google Drive for Desktop not detected"),
                    ),
            )
            .child(
                div()
                    .text_size(px(Theme::TEXT_SM))
                    .line_height(px(18.))
                    .text_color(Theme::ink_muted())
                    .child(
                        "Zero-OAuth option: install Google Drive for Desktop, sign in once, and click Re-scan. Your Drive appears here with 1-click subfolder vaults and browser-linked .gdoc/.gsheet/.gslides files — or switch to the Google Account tab to sign in directly inside Rustidian.",
                    ),
            )
            .child(
                div()
                    .font_family(Theme::font_mono())
                    .text_size(px(11.))
                    .text_color(Theme::ink_subtle())
                    .child(mount_hint),
            )
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap(px(8.))
                    .pt(px(2.))
                    .child(
                        action_button(
                            "drive-install-gdrive",
                            "Install Google Drive for Desktop",
                            Some(ICON_EXTERNAL),
                            ButtonVariant::Ink,
                        )
                        .paper_tooltip("Open official Google Drive for Desktop download page")
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.open_drive_url(GOOGLE_DRIVE_DOWNLOAD_URL, cx);
                        })),
                    )
                    .child(
                        action_button(
                            "drive-choose-manual",
                            "Choose Folder Manually...",
                            Some(ICON_FOLDER_OPEN),
                            ButtonVariant::Secondary,
                        )
                        .paper_tooltip("Select any folder on disk or inside a synced drive")
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.close_drive_modal(window, cx);
                            this.prompt_open_folder(cx);
                        })),
                    )
                    .child(
                        action_button(
                            "drive-switch-oauth-tab",
                            "Sign in with Google Account",
                            Some(ICON_USER),
                            ButtonVariant::Ghost,
                        )
                        .paper_tooltip(
                            "Connect directly via in-app Google OAuth 2.0 without installing Google Drive for Desktop",
                        )
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.drive_modal_tab = DriveModalTab::GoogleAccount;
                            if this.oauth_tokens.is_some()
                                && this.remote_folders.is_empty()
                                && !this.drive_syncing
                            {
                                this.refresh_remote_drive_folders(cx);
                            }
                            cx.notify();
                        })),
                    ),
            )
    }

    /// Square paper card (`0px`) for a detected cloud drive with 1-click root & subfolder chips.
    fn render_detected_drive_card(
        &self,
        idx: usize,
        drive: DetectedDrive,
        active_root: &Path,
        emphasize_primary: bool,
        cx: &mut Context<Self>,
    ) -> Div {
        let is_active_root = paths_match(active_root, &drive.root_path);
        let is_active_child = !is_active_root && path_is_within(active_root, &drive.root_path);
        let root_path_open = drive.root_path.clone();
        let display_path = shorten_home_path(&drive.root_path);
        let full_path_tip = drive.root_path.display().to_string();
        let provider_label = drive.provider.label();
        let accent = rgb(drive.provider.accent_hex());
        let drive_account = drive.account;
        let drive_label = drive.label;
        let has_account = !drive_account.is_empty();
        let show_drive_label = drive_label != provider_label;
        let open_root_tip = if is_active_root {
            format!("Currently connected to {}", drive.root_path.display())
        } else {
            format!("Open {drive_label} root as your active vault")
        };
        let subfolders = drive.subfolders;

        div()
            .bg(Theme::paper())
            .border_1()
            .border_color(if is_active_root || is_active_child {
                Theme::ink()
            } else {
                Theme::hairline()
            })
            .p(px(12.))
            .flex()
            .flex_col()
            .gap(px(10.))
            // Top row: provider badge + account/path + Open Root / Pick Subfolder actions
            .child(
                div()
                    .flex()
                    .items_start()
                    .justify_between()
                    .gap(px(10.))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .gap(px(3.))
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(6.))
                                    .min_w_0()
                                    .child(status_dot(accent))
                                    .child(
                                        div()
                                            .flex_shrink_0()
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_size(px(Theme::TEXT_UI))
                                            .text_color(Theme::ink())
                                            .child(provider_label),
                                    )
                                    .when(show_drive_label, |this| {
                                        this.child(
                                            div()
                                                .flex_shrink_0()
                                                .px(px(6.))
                                                .py(px(1.))
                                                .bg(Theme::track())
                                                .text_size(px(11.))
                                                .font_weight(FontWeight::MEDIUM)
                                                .text_color(Theme::ink_muted())
                                                .child(drive_label),
                                        )
                                    })
                                    .when(is_active_root || is_active_child, |this| {
                                        this.child(
                                            div()
                                                .flex()
                                                .items_center()
                                                .gap(px(3.))
                                                .flex_shrink_0()
                                                .px(px(6.))
                                                .py(px(1.))
                                                .bg(Theme::added_green_bg())
                                                .text_size(px(11.))
                                                .font_weight(FontWeight::MEDIUM)
                                                .text_color(Theme::added_green())
                                                .child(icon(ICON_CHECK, 11.0, Theme::added_green()))
                                                .child(if is_active_root {
                                                    "Connected"
                                                } else {
                                                    "Subfolder open"
                                                }),
                                        )
                                    }),
                            )
                            .when(has_account, |this| {
                                this.child(
                                    div()
                                        .w_full()
                                        .min_w_0()
                                        .overflow_hidden()
                                        .whitespace_nowrap()
                                        .text_ellipsis()
                                        .text_size(px(Theme::TEXT_SM))
                                        .text_color(Theme::ink_muted())
                                        .child(drive_account),
                                )
                            })
                            .child(
                                div()
                                    .id(SharedString::from(format!("drive-path-{idx}")))
                                    .w_full()
                                    .min_w_0()
                                    .overflow_hidden()
                                    .whitespace_nowrap()
                                    .text_ellipsis()
                                    .font_family(Theme::font_mono())
                                    .text_size(px(11.))
                                    .text_color(Theme::ink_subtle())
                                    .paper_tooltip(full_path_tip)
                                    .child(display_path),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(6.))
                            .flex_shrink_0()
                            .child(
                                action_button(
                                    SharedString::from(format!("drive-open-root-{idx}")),
                                    if is_active_root {
                                        "Connected"
                                    } else {
                                        "Open Root"
                                    },
                                    Some(if is_active_root {
                                        ICON_CHECK
                                    } else {
                                        ICON_FOLDER_OPEN
                                    }),
                                    if is_active_root {
                                        ButtonVariant::Secondary
                                    } else if emphasize_primary {
                                        ButtonVariant::Ink
                                    } else {
                                        ButtonVariant::Secondary
                                    },
                                )
                                .paper_tooltip(open_root_tip)
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    if is_active_root {
                                        this.close_drive_modal(window, cx);
                                    } else if root_path_open.is_dir() {
                                        this.close_drive_modal(window, cx);
                                        this.open_vault_path(root_path_open.clone(), cx);
                                    } else {
                                        this.show_toast(
                                            "Drive folder is unavailable — click Re-scan",
                                            true,
                                        );
                                        cx.notify();
                                    }
                                })),
                            )
                            .child(
                                action_button(
                                    SharedString::from(format!("drive-pick-sub-{idx}")),
                                    "Pick Subfolder...",
                                    Some(ICON_FOLDER),
                                    ButtonVariant::Ghost,
                                )
                                .paper_tooltip(
                                    "Browse folders manually to connect any nested directory",
                                )
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.close_drive_modal(window, cx);
                                    this.prompt_open_folder(cx);
                                })),
                            ),
                    ),
            )
            // Subfolder 1-click quick-connect chips
            .when(!subfolders.is_empty(), |this| {
                this.child(
                    div()
                        .pt(px(8.))
                        .border_t_1()
                        .border_color(Theme::hairline())
                        .flex()
                        .flex_col()
                        .gap(px(6.))
                        .child(
                            div()
                                .text_size(px(11.))
                                .text_color(Theme::ink_muted())
                                .child("1-click connect a top-level subfolder:"),
                        )
                        .child(
                            div()
                                .flex()
                                .flex_wrap()
                                .gap(px(6.))
                                .children(subfolders.into_iter().enumerate().map(|(sidx, sub)| {
                                    let is_sub_active = paths_match(active_root, &sub.path);
                                    let sub_path = sub.path.clone();
                                    let sub_tip = if is_sub_active {
                                        format!("Active vault: {}", sub.path.display())
                                    } else {
                                        format!("Open subfolder \"{}\"", sub.name)
                                    };

                                    div()
                                        .id(SharedString::from(format!(
                                            "drive-{idx}-sub-{sidx}"
                                        )))
                                        .flex()
                                        .items_center()
                                        .gap(px(5.))
                                        .h(px(26.))
                                        .px(px(8.))
                                        .rounded(px(Theme::RADIUS_SM))
                                        .border_1()
                                        .border_color(if is_sub_active {
                                            Theme::ink()
                                        } else {
                                            Theme::hairline()
                                        })
                                        .bg(if is_sub_active {
                                            Theme::ink()
                                        } else {
                                            Theme::surface()
                                        })
                                        .text_color(if is_sub_active {
                                            Theme::paper()
                                        } else {
                                            Theme::ink()
                                        })
                                        .text_size(px(Theme::TEXT_SM))
                                        .font_weight(if is_sub_active {
                                            FontWeight::MEDIUM
                                        } else {
                                            FontWeight::NORMAL
                                        })
                                        .cursor_pointer()
                                        .hover(move |s| {
                                            if is_sub_active {
                                                s
                                            } else {
                                                s.bg(Theme::hover()).border_color(Theme::rule())
                                            }
                                        })
                                        .paper_tooltip(sub_tip)
                                        .on_click(cx.listener(move |this, _, window, cx| {
                                            if is_sub_active {
                                                this.close_drive_modal(window, cx);
                                            } else if sub_path.is_dir() {
                                                this.close_drive_modal(window, cx);
                                                this.open_vault_path(sub_path.clone(), cx);
                                            } else {
                                                this.show_toast(
                                                    "Subfolder is unavailable — click Re-scan",
                                                    true,
                                                );
                                                cx.notify();
                                            }
                                        }))
                                        .child(icon(
                                            if is_sub_active {
                                                ICON_CHECK
                                            } else {
                                                ICON_FOLDER
                                            },
                                            13.0,
                                            if is_sub_active {
                                                Theme::paper()
                                            } else {
                                                Theme::ink_muted()
                                            },
                                        ))
                                        .child(
                                            div()
                                                .max_w(px(180.))
                                                .min_w_0()
                                                .overflow_hidden()
                                                .whitespace_nowrap()
                                                .text_ellipsis()
                                                .child(sub.name),
                                        )
                                })),
                        ),
                )
            })
    }

    /// Clickable row inside **Recent Vaults & Drives** with active indicator and remove action.
    fn render_recent_location_row(
        &self,
        idx: usize,
        loc: SavedLocation,
        active_root: &Path,
        top_divider: bool,
        cx: &mut Context<Self>,
    ) -> Div {
        let is_active = paths_match(active_root, &loc.path);
        let open_path = loc.path.clone();
        let remove_path = loc.path.clone();
        let display_path = shorten_home_path(&loc.path);
        let row_tip = if is_active {
            format!("Currently active vault: {}", loc.path.display())
        } else {
            format!("Switch vault to {}", loc.path.display())
        };

        div()
            .flex()
            .items_center()
            .gap(px(6.))
            .px(px(8.))
            .py(px(5.))
            .when(top_divider, |this| {
                this.border_t_1().border_color(Theme::hairline())
            })
            .child(
                div()
                    .id(SharedString::from(format!("drive-recent-{idx}")))
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .px(px(6.))
                    .py(px(4.))
                    .rounded(px(Theme::RADIUS_SM))
                    .cursor_pointer()
                    .bg(if is_active {
                        Theme::selected()
                    } else {
                        gpui::rgba(0)
                    })
                    .hover(move |s| {
                        if is_active {
                            s
                        } else {
                            s.bg(Theme::hover())
                        }
                    })
                    .paper_tooltip(row_tip)
                    .on_click(cx.listener(move |this, _, window, cx| {
                        if is_active {
                            this.close_drive_modal(window, cx);
                        } else if open_path.is_dir() {
                            this.close_drive_modal(window, cx);
                            this.open_vault_path(open_path.clone(), cx);
                        } else {
                            this.show_toast("Folder is unavailable or unmounted on disk", true);
                            cx.notify();
                        }
                    }))
                    .child(icon(
                        if is_active { ICON_CHECK } else { ICON_FOLDER },
                        14.0,
                        if is_active {
                            Theme::added_green()
                        } else {
                            Theme::ink_muted()
                        },
                    ))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .gap(px(1.))
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(6.))
                                    .min_w_0()
                                    .child(
                                        div()
                                            .min_w_0()
                                            .overflow_hidden()
                                            .whitespace_nowrap()
                                            .text_ellipsis()
                                            .font_weight(if is_active {
                                                FontWeight::SEMIBOLD
                                            } else {
                                                FontWeight::MEDIUM
                                            })
                                            .text_size(px(Theme::TEXT_UI))
                                            .text_color(Theme::ink())
                                            .child(loc.name),
                                    )
                                    .when_some(loc.provider, |this, provider| {
                                        this.child(
                                            div()
                                                .flex()
                                                .items_center()
                                                .gap(px(4.))
                                                .flex_shrink_0()
                                                .text_size(px(11.))
                                                .text_color(Theme::ink_muted())
                                                .child(status_dot(rgb(provider.accent_hex())))
                                                .child(provider.short_label()),
                                        )
                                    })
                                    .when(is_active, |this| {
                                        this.child(
                                            div()
                                                .flex_shrink_0()
                                                .font_family(Theme::font_mono())
                                                .text_size(px(11.))
                                                .text_color(Theme::added_green())
                                                .child("Active"),
                                        )
                                    }),
                            )
                            .child(
                                div()
                                    .w_full()
                                    .min_w_0()
                                    .overflow_hidden()
                                    .whitespace_nowrap()
                                    .text_ellipsis()
                                    .font_family(Theme::font_mono())
                                    .text_size(px(11.))
                                    .text_color(Theme::ink_subtle())
                                    .child(display_path),
                            ),
                    ),
            )
            .child(
                tool_button(
                    SharedString::from(format!("drive-recent-rm-{idx}")),
                    ICON_CLOSE,
                    false,
                )
                .paper_tooltip("Remove from recent locations")
                .on_click(cx.listener(move |this, _, _, cx| {
                    if this.recent_locations.remove(&remove_path) {
                        let _ = this.recent_locations.save();
                        cx.notify();
                    }
                })),
            )
    }

    // ── Tier 2: Google Account (OAuth 2.0 PKCE + Drive API v3 Mirror Sync) ───

    fn render_google_account_tab(
        &self,
        signed_in_tokens: Option<OAuthTokens>,
        active_root: &Path,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        match signed_in_tokens {
            None => self
                .render_google_signed_out(cx)
                .into_any_element(),
            Some(tokens) => self
                .render_google_signed_in(tokens, active_root, cx)
                .into_any_element(),
        }
    }

    fn render_scope_selector(&self, id_prefix: &'static str, cx: &mut Context<Self>) -> impl IntoElement {
        let scope = self.oauth_config.scope;
        let disabled = self.oauth_signing_in;

        div()
            .flex()
            .flex_col()
            .gap(px(6.))
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(8.))
                    .child(
                        div()
                            .text_size(px(11.))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(Theme::ink_muted())
                            .child("Google Drive Access Scope"),
                    )
                    .child(
                        segmented_track()
                            .child(
                                segmented_item(
                                    SharedString::from(format!("{id_prefix}-appfiles")),
                                    DriveScope::AppFiles.short_label(),
                                    None,
                                    scope == DriveScope::AppFiles,
                                )
                                .paper_tooltip(DriveScope::AppFiles.description())
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    if !disabled {
                                        this.set_oauth_scope(DriveScope::AppFiles, cx);
                                    }
                                })),
                            )
                            .child(
                                segmented_item(
                                    SharedString::from(format!("{id_prefix}-fulldrive")),
                                    DriveScope::FullDrive.short_label(),
                                    None,
                                    scope == DriveScope::FullDrive,
                                )
                                .paper_tooltip(DriveScope::FullDrive.description())
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    if !disabled {
                                        this.set_oauth_scope(DriveScope::FullDrive, cx);
                                    }
                                })),
                            ),
                    ),
            )
            .child(
                div()
                    .text_size(px(Theme::TEXT_SM))
                    .line_height(px(18.))
                    .text_color(Theme::ink_muted())
                    .child(scope.description()),
            )
    }

    fn render_oauth_waiting_banner(&self, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .bg(Theme::ballpoint_blue_bg())
            .border_1()
            .border_dashed()
            .border_color(Theme::ballpoint_blue())
            .p(px(12.))
            .flex()
            .items_center()
            .justify_between()
            .gap(px(12.))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .min_w_0()
                    .flex_1()
                    .child(status_dot(Theme::ballpoint_blue()))
                    .child(
                        div()
                            .text_size(px(Theme::TEXT_SM))
                            .line_height(px(18.))
                            .text_color(Theme::ink())
                            .child(
                                "Complete Google sign-in in your browser. Waiting for local loopback callback...",
                            ),
                    ),
            )
            .child(
                action_button(
                    "drive-oauth-cancel",
                    "Cancel",
                    Some(ICON_CLOSE),
                    ButtonVariant::Danger,
                )
                .paper_tooltip("Cancel Google sign-in and close the localhost callback listener")
                .on_click(cx.listener(|this, _, _, cx| {
                    this.cancel_google_oauth_sign_in(cx);
                })),
            )
    }

    fn render_invalid_client_id_note(
        &self,
        clear_btn_id: &'static str,
        show_clear: bool,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        div()
            .flex()
            .items_center()
            .justify_between()
            .gap(px(8.))
            .px(px(8.))
            .py(px(6.))
            .bg(Theme::stamp_red_bg())
            .border_1()
            .border_dashed()
            .border_color(Theme::stamp_red())
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .min_w_0()
                    .flex_1()
                    .text_size(px(Theme::TEXT_SM))
                    .line_height(px(17.))
                    .text_color(Theme::stamp_red())
                    .child(icon(ICON_ALERT, 13.0, Theme::stamp_red()))
                    .child("Expected a Google Desktop Client ID ending in .apps.googleusercontent.com"),
            )
            .when(show_clear, |this| {
                this.child(
                    div()
                        .id(clear_btn_id)
                        .flex()
                        .items_center()
                        .gap(px(3.))
                        .flex_shrink_0()
                        .h(px(22.))
                        .px(px(7.))
                        .rounded(px(Theme::RADIUS_SM))
                        .bg(Theme::paper())
                        .border_1()
                        .border_color(gpui::rgba(0xb3122a40))
                        .text_size(px(11.))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(Theme::stamp_red())
                        .cursor_pointer()
                        .hover(|s| s.bg(Theme::stamp_red()).text_color(Theme::paper()))
                        .paper_tooltip("Clear invalid Client ID input")
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.clear_oauth_client_id(window, cx);
                        }))
                        .child("Clear"),
                )
            })
    }

    fn render_invalid_broker_note(
        &self,
        clear_btn_id: &'static str,
        show_clear: bool,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        div()
            .flex()
            .items_center()
            .justify_between()
            .gap(px(8.))
            .px(px(8.))
            .py(px(6.))
            .bg(Theme::stamp_red_bg())
            .border_1()
            .border_dashed()
            .border_color(Theme::stamp_red())
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .min_w_0()
                    .flex_1()
                    .text_size(px(Theme::TEXT_SM))
                    .line_height(px(17.))
                    .text_color(Theme::stamp_red())
                    .child(icon(ICON_ALERT, 13.0, Theme::stamp_red()))
                    .child("Expected a Token Broker URL starting with https:// (e.g. https://oauth.example.workers.dev)"),
            )
            .when(show_clear, |this| {
                this.child(
                    div()
                        .id(clear_btn_id)
                        .flex()
                        .items_center()
                        .gap(px(3.))
                        .flex_shrink_0()
                        .h(px(22.))
                        .px(px(7.))
                        .rounded(px(Theme::RADIUS_SM))
                        .bg(Theme::paper())
                        .border_1()
                        .border_color(gpui::rgba(0xb3122a40))
                        .text_size(px(11.))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(Theme::stamp_red())
                        .cursor_pointer()
                        .hover(|s| s.bg(Theme::stamp_red()).text_color(Theme::paper()))
                        .paper_tooltip("Clear invalid Token Broker URL")
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.clear_oauth_broker_url(window, cx);
                        }))
                        .child("Clear"),
                )
            })
    }

    fn render_google_signed_out(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let raw_client_id = self.oauth_config.client_id.trim();
        let has_custom_id = !raw_client_id.is_empty();
        let effective_id = self.oauth_config.effective_client_id();
        let has_valid_id = effective_id
            .as_deref()
            .is_some_and(is_valid_google_client_id);
        let id_invalid = effective_id
            .as_deref()
            .is_some_and(|id| !is_valid_google_client_id(id));

        let raw_broker_url = self.oauth_config.broker_url.as_deref().unwrap_or("").trim();
        let has_custom_broker = !raw_broker_url.is_empty();
        let effective_broker = self.oauth_config.effective_broker_url();
        let uses_valid_broker = effective_broker
            .as_deref()
            .is_some_and(is_valid_broker_url);
        let broker_invalid = effective_broker
            .as_deref()
            .is_some_and(|u| !is_valid_broker_url(u));

        let can_sign_in = has_valid_id && !broker_invalid;
        let client_source = self.oauth_config.client_id_source();
        let has_any_custom_input = has_custom_id
            || self.oauth_config.client_secret.is_some()
            || !raw_broker_url.is_empty();
        let advanced_open = self.oauth_advanced_open;

        let ready_badge_text = match (client_source, uses_valid_broker) {
            (OAuthClientSource::RuntimeEnv, true) => {
                "Ready for 1-click Google sign-in · env client + Token Broker"
            }
            (OAuthClientSource::RuntimeEnv, false) => {
                "Ready for 1-click Google sign-in · via RUSTIDIAN_GOOGLE_CLIENT_ID"
            }
            (OAuthClientSource::Bundled, true) => {
                "Ready for 1-click Google sign-in · stateless Token Broker"
            }
            (_, true) => "Ready for 1-click Google sign-in · Token Broker active",
            _ => "Ready for 1-click Google sign-in",
        };

        let security_tag = if uses_valid_broker {
            "PKCE S256 · Token Broker · OS Keychain"
        } else {
            "PKCE S256 · OS Keychain"
        };

        let advanced_hint = if id_invalid || broker_invalid {
            ("Needs fix", true)
        } else if has_any_custom_input {
            ("Custom active", false)
        } else if has_bundled_client_id() || client_source == OAuthClientSource::RuntimeEnv {
            ("Optional override", false)
        } else {
            ("Self-build setup", false)
        };

        let advanced_toggle_tip = if advanced_open {
            "Collapse custom Google OAuth Desktop Client ID, Secret, and Token Broker fields"
        } else {
            "Expand to configure a custom Google OAuth Desktop Client ID, Secret, or Token Broker URL"
        };

        let cta_caption = if can_sign_in {
            "Opens your default browser on a local 127.0.0.1 callback."
        } else if id_invalid {
            "Fix or clear the Google Client ID above before signing in."
        } else if broker_invalid {
            "Fix or clear the Token Broker URL above before signing in."
        } else {
            "Add a Google Desktop Client ID in Advanced settings to enable sign-in."
        };

        let muted_cta_tip = if id_invalid {
            "Enter a valid Google Desktop Client ID ending in .apps.googleusercontent.com first"
        } else if broker_invalid {
            "Fix or clear the Token Broker URL (must start with https://) first"
        } else {
            "Enter a Google Desktop Client ID under Advanced settings to sign in"
        };

        div()
            .flex()
            .flex_col()
            .gap(px(12.))
            // 1. Dashed square-paper intro, readiness badge & scope selector (unconnected state)
            .child(
                div()
                    .bg(Theme::surface())
                    .border_1()
                    .border_dashed()
                    .border_color(Theme::rule())
                    .p(px(14.))
                    .flex()
                    .flex_col()
                    .gap(px(10.))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap(px(8.))
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(8.))
                                    .child(icon(ICON_USER, 15.0, Theme::ink()))
                                    .child(
                                        div()
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_size(px(Theme::TEXT_UI))
                                            .text_color(Theme::ink())
                                            .child("Sign in to Google Drive"),
                                    ),
                            )
                            .child(
                                div()
                                    .font_family(Theme::font_mono())
                                    .text_size(px(11.))
                                    .text_color(Theme::ink_subtle())
                                    .child(security_tag),
                            ),
                    )
                    .when(can_sign_in, |this| {
                        this.child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(6.))
                                .px(px(8.))
                                .py(px(6.))
                                .bg(Theme::added_green_bg())
                                .text_size(px(Theme::TEXT_SM))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(Theme::added_green())
                                .child(icon(ICON_CHECK, 13.0, Theme::added_green()))
                                .child(ready_badge_text),
                        )
                    })
                    .when(!advanced_open && id_invalid, |this| {
                        this.child(self.render_invalid_client_id_note(
                            "drive-oauth-clear-collapsed-id",
                            has_custom_id,
                            cx,
                        ))
                    })
                    .when(!advanced_open && !id_invalid && broker_invalid, |this| {
                        this.child(self.render_invalid_broker_note(
                            "drive-oauth-clear-collapsed-broker",
                            has_custom_broker,
                            cx,
                        ))
                    })
                    .child(self.render_scope_selector("scope-signed-out", cx)),
            )
            // 2. Quiet collapsible "Advanced: Custom OAuth Client" disclosure row + optional card
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(8.))
                    .child(
                        div()
                            .id("drive-oauth-advanced-toggle")
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap(px(8.))
                            .h(px(Theme::ROW_H))
                            .px(px(8.))
                            .rounded(px(Theme::RADIUS_SM))
                            .cursor_pointer()
                            .hover(|s| s.bg(Theme::hover()))
                            .paper_tooltip(advanced_toggle_tip)
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.oauth_advanced_open = !this.oauth_advanced_open;
                                cx.notify();
                            }))
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(6.))
                                    .child(icon(
                                        if advanced_open {
                                            ICON_CHEVRON_DOWN
                                        } else {
                                            ICON_CHEVRON_RIGHT
                                        },
                                        13.0,
                                        Theme::ink_muted(),
                                    ))
                                    .child(
                                        div()
                                            .text_size(px(Theme::TEXT_SM))
                                            .font_weight(FontWeight::MEDIUM)
                                            .text_color(Theme::ink_muted())
                                            .child("Advanced: Custom OAuth Client"),
                                    ),
                            )
                            .child(
                                div()
                                    .font_family(Theme::font_mono())
                                    .text_size(px(11.))
                                    .text_color(if advanced_hint.1 {
                                        Theme::stamp_red()
                                    } else {
                                        Theme::ink_subtle()
                                    })
                                    .child(advanced_hint.0),
                            ),
                    )
                    .when(advanced_open, |this| {
                        this.child(
                            div()
                                .bg(Theme::paper())
                                .border_1()
                                .border_color(Theme::hairline())
                                .p(px(14.))
                                .flex()
                                .flex_col()
                                .gap(px(10.))
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .justify_between()
                                        .gap(px(8.))
                                        .child(
                                            div()
                                                .font_weight(FontWeight::SEMIBOLD)
                                                .text_size(px(Theme::TEXT_UI))
                                                .text_color(Theme::ink())
                                                .child("OAuth Desktop Client"),
                                        )
                                        .child(
                                            div()
                                                .flex()
                                                .items_center()
                                                .gap(px(4.))
                                                .flex_shrink_0()
                                                .when(has_any_custom_input, |this| {
                                                    this.child(
                                                        action_button(
                                                            "drive-oauth-clear-custom",
                                                            "Clear",
                                                            Some(ICON_CLOSE),
                                                            ButtonVariant::Ghost,
                                                        )
                                                        .paper_tooltip(
                                                            "Clear saved custom Client ID, Secret, and Token Broker URL",
                                                        )
                                                        .on_click(cx.listener(
                                                            |this, _, window, cx| {
                                                                this.clear_custom_oauth_client(
                                                                    window, cx,
                                                                );
                                                            },
                                                        )),
                                                    )
                                                })
                                                .child(
                                                    action_button(
                                                        "drive-open-gcp-console",
                                                        "Google Cloud Console",
                                                        Some(ICON_EXTERNAL),
                                                        ButtonVariant::Ghost,
                                                    )
                                                    .paper_tooltip(
                                                        "Open Google Cloud Console to create a Desktop App OAuth Client ID",
                                                    )
                                                    .on_click(cx.listener(|this, _, _, cx| {
                                                        this.open_drive_url(
                                                            GOOGLE_CLOUD_CONSOLE_CREDENTIALS_URL,
                                                            cx,
                                                        );
                                                    })),
                                                ),
                                        ),
                                )
                                .child(
                                    div()
                                        .flex()
                                        .flex_col()
                                        .gap(px(4.))
                                        .child(
                                            div()
                                                .text_size(px(11.))
                                                .font_weight(FontWeight::MEDIUM)
                                                .text_color(Theme::ink_muted())
                                                .child("Google OAuth Client ID (Desktop App)"),
                                        )
                                        .child(self.oauth_client_id_input.clone())
                                        .when(id_invalid, |this| {
                                            this.child(self.render_invalid_client_id_note(
                                                "drive-oauth-clear-invalid-id",
                                                has_custom_id,
                                                cx,
                                            ))
                                        }),
                                )
                                .child(
                                    div()
                                        .flex()
                                        .flex_col()
                                        .gap(px(4.))
                                        .child(
                                            div()
                                                .text_size(px(11.))
                                                .font_weight(FontWeight::MEDIUM)
                                                .text_color(Theme::ink_muted())
                                                .child(if uses_valid_broker {
                                                    "Client Secret (optional — omitted when Token Broker is active)"
                                                } else {
                                                    "Client Secret (optional for Google Desktop clients)"
                                                }),
                                        )
                                        .child(self.oauth_client_secret_input.clone()),
                                )
                                .child(
                                    div()
                                        .flex()
                                        .flex_col()
                                        .gap(px(4.))
                                        .child(
                                            div()
                                                .text_size(px(11.))
                                                .font_weight(FontWeight::MEDIUM)
                                                .text_color(Theme::ink_muted())
                                                .child("Token Broker URL (optional — keeps Client Secret server-side)"),
                                        )
                                        .child(self.oauth_broker_url_input.clone())
                                        .when(broker_invalid, |this| {
                                            this.child(self.render_invalid_broker_note(
                                                "drive-oauth-clear-invalid-broker",
                                                has_custom_broker,
                                                cx,
                                            ))
                                        }),
                                )
                                .child(
                                    div()
                                        .text_size(px(11.))
                                        .text_color(Theme::ink_subtle())
                                        .child(
                                            "OAuth tokens are encrypted in your native OS Keychain and never written to config files.",
                                        ),
                                ),
                        )
                    }),
            )
            // 3. Waiting banner OR Primary 1-Click Sign-in CTA
            .when(self.oauth_signing_in, |this| {
                this.child(self.render_oauth_waiting_banner(cx))
            })
            .when(!self.oauth_signing_in, |this| {
                this.child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap(px(10.))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .text_size(px(Theme::TEXT_SM))
                                .text_color(if id_invalid || broker_invalid {
                                    Theme::stamp_red()
                                } else {
                                    Theme::ink_muted()
                                })
                                .child(cta_caption),
                        )
                        .child(if can_sign_in {
                            action_button(
                                "drive-oauth-signin",
                                "Sign in with Google",
                                Some(ICON_USER),
                                ButtonVariant::Ink,
                            )
                            .paper_tooltip(
                                "Start Google OAuth 2.0 PKCE sign-in in your browser",
                            )
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.start_google_oauth_sign_in(window, cx);
                            }))
                            .into_any_element()
                        } else {
                            div()
                                .id("drive-oauth-signin")
                                .flex()
                                .items_center()
                                .justify_center()
                                .gap(px(6.))
                                .flex_shrink_0()
                                .h(px(26.))
                                .px(px(10.))
                                .rounded(px(Theme::RADIUS_SM))
                                .bg(Theme::track())
                                .border_1()
                                .border_dashed()
                                .border_color(Theme::rule())
                                .text_color(Theme::ink_subtle())
                                .text_size(px(Theme::TEXT_SM))
                                .font_weight(FontWeight::MEDIUM)
                                .cursor_pointer()
                                .hover(|s| s.bg(Theme::hover()))
                                .paper_tooltip(muted_cta_tip)
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.start_google_oauth_sign_in(window, cx);
                                }))
                                .child(icon(ICON_USER, 14.0, Theme::ink_subtle()))
                                .child("Sign in with Google")
                                .into_any_element()
                        }),
                )
            })
    }

    fn render_google_signed_in(
        &self,
        tokens: OAuthTokens,
        active_root: &Path,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let account_email = tokens
            .email
            .clone()
            .unwrap_or_else(|| "Connected Google Account".to_string());
        let selected_scope = self.oauth_config.scope;
        let granted_scope_label = granted_scope_tag(&tokens.scope);
        let uses_broker = self
            .oauth_config
            .effective_broker_url()
            .as_deref()
            .is_some_and(is_valid_broker_url);
        let scope_needs_reauth = !selected_scope.matches_granted_scope(&tokens.scope);
        let synced_folder_id = self.oauth_config.synced_folder_id.clone();
        let synced_folder_name = self.oauth_config.synced_folder_name.clone();
        let remote_folders = self.remote_folders.clone();
        let last_report = self.last_sync_report.clone();
        let is_syncing = self.drive_syncing;
        let is_signing_in = self.oauth_signing_in;

        let create_rustidian_label = format!("Create \"{RUSTIDIAN_FOLDER_NAME}\" Folder");

        div()
            .flex()
            .flex_col()
            .gap(px(14.))
            // 1. Settled Connected Account card (solid border = connected!)
            .child(
                div()
                    .bg(Theme::paper())
                    .border_1()
                    .border_color(Theme::ink())
                    .p(px(12.))
                    .flex()
                    .flex_col()
                    .gap(px(10.))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap(px(10.))
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(8.))
                                    .min_w_0()
                                    .flex_1()
                                    .child(icon(ICON_USER, 16.0, Theme::ink()))
                                    .child(
                                        div()
                                            .min_w_0()
                                            .flex_1()
                                            .flex()
                                            .flex_col()
                                            .gap(px(2.))
                                            .child(
                                                div()
                                                    .flex()
                                                    .items_center()
                                                    .gap(px(6.))
                                                    .min_w_0()
                                                    .child(
                                                        div()
                                                            .min_w_0()
                                                            .overflow_hidden()
                                                            .whitespace_nowrap()
                                                            .text_ellipsis()
                                                            .font_weight(FontWeight::SEMIBOLD)
                                                            .text_size(px(Theme::TEXT_UI))
                                                            .text_color(Theme::ink())
                                                            .child(account_email),
                                                    )
                                                    .child(
                                                        div()
                                                            .flex()
                                                            .items_center()
                                                            .gap(px(3.))
                                                            .flex_shrink_0()
                                                            .px(px(6.))
                                                            .py(px(1.))
                                                            .bg(Theme::added_green_bg())
                                                            .text_size(px(11.))
                                                            .font_weight(FontWeight::MEDIUM)
                                                            .text_color(Theme::added_green())
                                                            .child(icon(
                                                                ICON_CHECK,
                                                                11.0,
                                                                Theme::added_green(),
                                                            ))
                                                            .child("Signed in"),
                                                    ),
                                            )
                                            .child(
                                                div()
                                                    .font_family(Theme::font_mono())
                                                    .text_size(px(11.))
                                                    .text_color(Theme::ink_subtle())
                                                    .child(if uses_broker {
                                                        format!(
                                                            "Granted scope: {granted_scope_label} · Token Broker · OS Keychain"
                                                        )
                                                    } else {
                                                        format!(
                                                            "Granted scope: {granted_scope_label} · OS Keychain"
                                                        )
                                                    }),
                                            ),
                                    ),
                            )
                            .child(
                                action_button(
                                    "drive-oauth-signout",
                                    "Sign Out",
                                    Some(ICON_CLOSE),
                                    ButtonVariant::Danger,
                                )
                                .paper_tooltip(
                                    "Sign out and delete OAuth tokens from your OS Keychain",
                                )
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.sign_out_google_account(cx);
                                })),
                            ),
                    )
                    .child(
                        div()
                            .pt(px(8.))
                            .border_t_1()
                            .border_color(Theme::hairline())
                            .child(self.render_scope_selector("scope-signed-in", cx)),
                    )
                    .when(scope_needs_reauth && !is_signing_in, |this| {
                        this.child(
                            div()
                                .flex()
                                .items_center()
                                .justify_between()
                                .gap(px(10.))
                                .px(px(10.))
                                .py(px(8.))
                                .bg(Theme::surface())
                                .border_1()
                                .border_dashed()
                                .border_color(Theme::rule())
                                .child(
                                    div()
                                        .text_size(px(Theme::TEXT_SM))
                                        .text_color(Theme::ink_muted())
                                        .child(format!(
                                            "Re-authorize in your browser to grant {} permission.",
                                            selected_scope.scope_tag()
                                        )),
                                )
                                .child(
                                    action_button(
                                        "drive-oauth-reauth",
                                        "Re-authorize",
                                        Some(ICON_EXTERNAL),
                                        ButtonVariant::Secondary,
                                    )
                                    .paper_tooltip(
                                        "Sign in again to grant the newly selected Google Drive scope",
                                    )
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.start_google_oauth_sign_in(window, cx);
                                    })),
                                ),
                        )
                    }),
            )
            // Re-auth waiting banner when upgrading scope
            .when(is_signing_in, |this| {
                this.child(self.render_oauth_waiting_banner(cx))
            })
            // 2. Active Synced Folder & Sync Controls card
            .child(self.render_synced_folder_card(
                synced_folder_id.as_deref(),
                synced_folder_name.as_deref(),
                last_report.as_ref(),
                active_root,
                is_syncing,
                &create_rustidian_label,
                cx,
            ))
            // 3. Remote Folder Picker section
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(8.))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap(px(8.))
                            .child(section_heading(
                                "Remote Google Drive Folders",
                                Some(remote_folders.len()),
                            ))
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(6.))
                                    .flex_shrink_0()
                                    .child(
                                        action_button(
                                            "drive-create-rustidian-folder",
                                            create_rustidian_label,
                                            Some(ICON_FOLDER),
                                            ButtonVariant::Secondary,
                                        )
                                        .paper_tooltip(
                                            "Find or create a dedicated 'Rustidian' folder in your Google Drive root",
                                        )
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            if !this.drive_syncing {
                                                this.create_remote_rustidian_folder(cx);
                                            }
                                        })),
                                    )
                                    .child(
                                        tool_button("drive-remote-refresh", ICON_REFRESH, false)
                                            .paper_tooltip(
                                                "Reload remote folders from Google Drive",
                                            )
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                if !this.drive_syncing {
                                                    this.refresh_remote_drive_folders(cx);
                                                }
                                            })),
                                    ),
                            ),
                    )
                    .when(remote_folders.is_empty(), |this| {
                        this.child(
                            div()
                                .bg(Theme::surface())
                                .border_1()
                                .border_dashed()
                                .border_color(Theme::rule())
                                .p(px(12.))
                                .text_size(px(Theme::TEXT_SM))
                                .line_height(px(18.))
                                .text_color(Theme::ink_muted())
                                .child(
                                    "No remote folders listed yet. Click Create \"Rustidian\" Folder for a dedicated app vault, or click Refresh to list accessible folders in your Google Drive.",
                                ),
                        )
                    })
                    .when(!remote_folders.is_empty(), |this| {
                        this.child(
                            div()
                                .bg(Theme::paper())
                                .border_1()
                                .border_color(Theme::hairline())
                                .p(px(10.))
                                .flex()
                                .flex_wrap()
                                .gap(px(6.))
                                .children(remote_folders.into_iter().enumerate().map(
                                    |(idx, folder)| {
                                        let selected = synced_folder_id.as_deref()
                                            == Some(folder.id.as_str());
                                        let fid = folder.id.clone();
                                        let fname = folder.name.clone();
                                        let tip = if selected {
                                            format!(
                                                "Selected sync folder \"{}\" (click Sync Now above)",
                                                folder.name
                                            )
                                        } else {
                                            format!(
                                                "Select Google Drive folder \"{}\" for local mirror sync",
                                                folder.name
                                            )
                                        };

                                        div()
                                            .id(SharedString::from(format!(
                                                "drive-remote-folder-{idx}"
                                            )))
                                            .flex()
                                            .items_center()
                                            .gap(px(5.))
                                            .h(px(26.))
                                            .px(px(8.))
                                            .rounded(px(Theme::RADIUS_SM))
                                            .border_1()
                                            .border_color(if selected {
                                                Theme::ink()
                                            } else {
                                                Theme::hairline()
                                            })
                                            .bg(if selected {
                                                Theme::ink()
                                            } else {
                                                Theme::surface()
                                            })
                                            .text_color(if selected {
                                                Theme::paper()
                                            } else {
                                                Theme::ink()
                                            })
                                            .text_size(px(Theme::TEXT_SM))
                                            .font_weight(if selected {
                                                FontWeight::MEDIUM
                                            } else {
                                                FontWeight::NORMAL
                                            })
                                            .cursor_pointer()
                                            .hover(move |s| {
                                                if selected {
                                                    s
                                                } else {
                                                    s.bg(Theme::hover())
                                                        .border_color(Theme::rule())
                                                }
                                            })
                                            .paper_tooltip(tip)
                                            .on_click(cx.listener(move |this, _, _, cx| {
                                                if !this.drive_syncing {
                                                    this.select_remote_drive_folder(
                                                        fid.clone(),
                                                        fname.clone(),
                                                        cx,
                                                    );
                                                }
                                            }))
                                            .child(icon(
                                                if selected { ICON_CHECK } else { ICON_FOLDER },
                                                13.0,
                                                if selected {
                                                    Theme::paper()
                                                } else {
                                                    Theme::ink_muted()
                                                },
                                            ))
                                            .child(
                                                div()
                                                    .max_w(px(200.))
                                                    .min_w_0()
                                                    .overflow_hidden()
                                                    .whitespace_nowrap()
                                                    .text_ellipsis()
                                                    .child(folder.name),
                                            )
                                    },
                                )),
                        )
                    }),
            )
    }

    #[allow(clippy::too_many_arguments)]
    fn render_synced_folder_card(
        &self,
        synced_folder_id: Option<&str>,
        synced_folder_name: Option<&str>,
        last_report: Option<&crate::vault::drive_sync::SyncReport>,
        active_root: &Path,
        is_syncing: bool,
        create_rustidian_label: &str,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let Some(folder_id) = synced_folder_id else {
            return div()
                .bg(Theme::surface())
                .border_1()
                .border_dashed()
                .border_color(Theme::rule())
                .p(px(12.))
                .flex()
                .items_center()
                .justify_between()
                .gap(px(12.))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .text_size(px(Theme::TEXT_SM))
                        .line_height(px(18.))
                        .text_color(Theme::ink_muted())
                        .child(
                            "No Google Drive folder selected yet. Pick a folder below or create a dedicated \"Rustidian\" folder to start syncing.",
                        ),
                )
                .child(
                    action_button(
                        "drive-create-rustidian-cta",
                        create_rustidian_label.to_string(),
                        Some(ICON_FOLDER),
                        ButtonVariant::Ink,
                    )
                    .paper_tooltip(
                        "Find or create a 'Rustidian' folder in your Google Drive root and select it for sync",
                    )
                    .on_click(cx.listener(|this, _, _, cx| {
                        if !this.drive_syncing {
                            this.create_remote_rustidian_folder(cx);
                        }
                    })),
                )
                .into_any_element();
        };

        let folder_display = synced_folder_name
            .filter(|s| !s.trim().is_empty())
            .unwrap_or(RUSTIDIAN_FOLDER_NAME)
            .to_string();
        let mirror_path = local_mirror_dir(folder_id);
        let mirror_display = shorten_home_path(&mirror_path);
        let mirror_full_tip = mirror_path.display().to_string();
        let is_open_vault = paths_match(active_root, &mirror_path);
        let report_summary = last_report.map(|r| {
            format!(
                "{} · {}",
                r.summary(),
                format_sync_timestamp(r.synced_at_unix)
            )
        });

        div()
            .bg(Theme::paper())
            .border_1()
            .border_color(Theme::hairline())
            .flex()
            .flex_col()
            .child(
                div()
                    .p(px(12.))
                    .flex()
                    .items_start()
                    .justify_between()
                    .gap(px(10.))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .gap(px(3.))
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(6.))
                                    .min_w_0()
                                    .child(icon(ICON_CLOUD, 14.0, rgb(CloudProvider::GoogleDrive.accent_hex())))
                                    .child(
                                        div()
                                            .min_w_0()
                                            .overflow_hidden()
                                            .whitespace_nowrap()
                                            .text_ellipsis()
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_size(px(Theme::TEXT_UI))
                                            .text_color(Theme::ink())
                                            .child(folder_display),
                                    )
                                    .when(is_open_vault, |this| {
                                        this.child(
                                            div()
                                                .flex()
                                                .items_center()
                                                .gap(px(3.))
                                                .flex_shrink_0()
                                                .px(px(6.))
                                                .py(px(1.))
                                                .bg(Theme::added_green_bg())
                                                .text_size(px(11.))
                                                .font_weight(FontWeight::MEDIUM)
                                                .text_color(Theme::added_green())
                                                .child(icon(ICON_CHECK, 11.0, Theme::added_green()))
                                                .child("Active vault"),
                                        )
                                    }),
                            )
                            .child(
                                div()
                                    .id("drive-mirror-local-path")
                                    .w_full()
                                    .min_w_0()
                                    .overflow_hidden()
                                    .whitespace_nowrap()
                                    .text_ellipsis()
                                    .font_family(Theme::font_mono())
                                    .text_size(px(11.))
                                    .text_color(Theme::ink_subtle())
                                    .paper_tooltip(format!("Local mirror cache: {mirror_full_tip}"))
                                    .child(format!("Mirror: {mirror_display}")),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(6.))
                            .flex_shrink_0()
                            .child(
                                action_button(
                                    "drive-sync-now",
                                    if is_syncing { "Syncing..." } else { "Sync Now" },
                                    Some(ICON_REFRESH),
                                    ButtonVariant::Ink,
                                )
                                .paper_tooltip(
                                    "Pull remote files, export Google Docs to Markdown, and push local changes",
                                )
                                .on_click(cx.listener(|this, _, _, cx| {
                                    if !this.drive_syncing {
                                        this.sync_google_drive_now(cx);
                                    }
                                })),
                            )
                            .child(
                                action_button(
                                    "drive-open-synced-vault",
                                    if is_open_vault {
                                        "Connected"
                                    } else {
                                        "Open Vault"
                                    },
                                    Some(if is_open_vault {
                                        ICON_CHECK
                                    } else {
                                        ICON_FOLDER_OPEN
                                    }),
                                    ButtonVariant::Secondary,
                                )
                                .paper_tooltip(
                                    "Open the synced local mirror folder as your active Rustidian vault",
                                )
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.open_synced_drive_vault(window, cx);
                                })),
                            ),
                    ),
            )
            .when_some(report_summary, |this, summary| {
                this.child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(6.))
                        .px(px(12.))
                        .py(px(7.))
                        .bg(Theme::surface())
                        .border_t_1()
                        .border_color(Theme::hairline())
                        .font_family(Theme::font_mono())
                        .text_size(px(11.))
                        .text_color(Theme::ink_muted())
                        .child(icon(ICON_CHECK, 12.0, Theme::added_green()))
                        .child(summary),
                )
            })
            .into_any_element()
    }
}

fn granted_scope_tag(granted_scope: &str) -> &'static str {
    if DriveScope::FullDrive.matches_granted_scope(granted_scope) {
        DriveScope::FullDrive.scope_tag()
    } else if DriveScope::AppFiles.matches_granted_scope(granted_scope) {
        DriveScope::AppFiles.scope_tag()
    } else {
        "limited"
    }
}

fn format_sync_timestamp(unix_secs: i64) -> String {
    if unix_secs <= 0 {
        return "just now".to_string();
    }
    let ts = UNIX_EPOCH + Duration::from_secs(unix_secs as u64);
    let dt: DateTime<Local> = ts.into();
    dt.format("%H:%M:%S").to_string()
}
