use gpui::{Context, FontWeight, MouseButton, SharedString, Window, div, prelude::*, px};

use crate::assets::{
    ICON_BROKEN_LINK, ICON_CLOUD, ICON_EYE, ICON_FILE, ICON_FILE_TEXT, ICON_FIT, ICON_FOLDER,
    ICON_FOLDER_OPEN, ICON_GRAPH, ICON_PLUS, ICON_REFRESH, ICON_SPLIT, ICON_TABLE, ICON_TAG,
};
use crate::theme::Theme;
use crate::ui::app::{CreateKind, RustidianApp, ViewMode};
use crate::ui::preview::native_preview_label;
use crate::ui::primitives::icon;
use crate::ui::tooltip::mod_shortcut;
use crate::vault::search::fuzzy_score;

#[derive(Clone, Debug)]
pub(crate) enum PaletteAction {
    OpenFile(usize),
    CreateUnresolved(String),
    FilterFolder(String),
    FilterTag(String),
    Command(PaletteCommand),
}

#[derive(Clone, Copy, Debug)]
pub(crate) enum PaletteCommand {
    QuickLook,
    OpenDriveModal,
    SyncDrive,
    NewNote,
    NewFolder,
    OpenFolder,
    ViewGraph,
    ViewTable,
    ViewSplit,
    ReheatGraph,
    FitGraph,
    RefreshVault,
}

#[derive(Clone, Debug)]
pub(crate) struct PaletteEntry {
    pub group: &'static str,
    pub icon: &'static str,
    pub label: String,
    pub note: String,
    pub is_red: bool,
    pub action: PaletteAction,
}

impl RustidianApp {
    pub(crate) fn compute_palette_entries(&self) -> Vec<PaletteEntry> {
        let q = self.palette_query.trim();
        let mut scored: Vec<(i32, PaletteEntry)> = Vec::new();

        // 1. Files
        for file in &self.vault.files {
            let hay = format!("{} {}", file.title, file.rel_path);
            if let Some(score) = fuzzy_score(&hay, q) {
                scored.push((
                    score + 200,
                    PaletteEntry {
                        group: "Files",
                        icon: if file.is_markdown { ICON_FILE_TEXT } else { ICON_FILE },
                        label: file.title.clone(),
                        note: file.rel_path.clone(),
                        is_red: false,
                        action: PaletteAction::OpenFile(file.id),
                    },
                ));
            }
        }

        // 2. Unresolved ghost links (create immediately!)
        for u in &self.vault.unresolved {
            if let Some(score) = fuzzy_score(&u.display, q) {
                let create_label = format_create_note_label(&u.display);
                scored.push((
                    score + 160,
                    PaletteEntry {
                        group: "Unresolved Links",
                        icon: ICON_BROKEN_LINK,
                        label: create_label,
                        note: format!("referenced by {}", u.referenced_by.len()),
                        is_red: true,
                        action: PaletteAction::CreateUnresolved(u.display.clone()),
                    },
                ));
            }
        }

        // 3. Folders
        for folder in &self.vault.folders {
            if let Some(score) = fuzzy_score(&folder.rel_path, q) {
                scored.push((
                    score + 100,
                    PaletteEntry {
                        group: "Folders",
                        icon: ICON_FOLDER,
                        label: folder.rel_path.clone(),
                        note: format!("{} files", folder.total_file_count),
                        is_red: false,
                        action: PaletteAction::FilterFolder(folder.rel_path.clone()),
                    },
                ));
            }
        }

        // 4. Tags
        for (tag, ids) in &self.vault.tags {
            let hay = format!("#{tag}");
            if let Some(score) = fuzzy_score(&hay, q) {
                scored.push((
                    score + 80,
                    PaletteEntry {
                        group: "Tags",
                        icon: ICON_TAG,
                        label: hay,
                        note: format!("{} notes", ids.len()),
                        is_red: false,
                        action: PaletteAction::FilterTag(tag.clone()),
                    },
                ));
            }
        }

        // 5. Commands
        let shift_new_folder: String = if cfg!(target_os = "macos") {
            "⇧⌘N".to_string()
        } else {
            "Ctrl+Shift+N".to_string()
        };
        let shift_drive: String = if cfg!(target_os = "macos") {
            "⇧⌘D".to_string()
        } else {
            "Ctrl+Shift+D".to_string()
        };
        let quick_look_label = format!("{} / Native Preview", native_preview_label());
        let commands: [(String, String, &'static str, PaletteCommand); 12] = [
            (
                quick_look_label,
                "Space".to_string(),
                ICON_EYE,
                PaletteCommand::QuickLook,
            ),
            (
                "Connect Google Drive".to_string(),
                shift_drive,
                ICON_CLOUD,
                PaletteCommand::OpenDriveModal,
            ),
            (
                "Sync Google Drive Now".to_string(),
                String::new(),
                ICON_REFRESH,
                PaletteCommand::SyncDrive,
            ),
            (
                "New Markdown Note".to_string(),
                mod_shortcut("N").to_string(),
                ICON_PLUS,
                PaletteCommand::NewNote,
            ),
            (
                "New Folder".to_string(),
                shift_new_folder,
                ICON_FOLDER,
                PaletteCommand::NewFolder,
            ),
            (
                "Open Folder as Vault...".to_string(),
                mod_shortcut("O").to_string(),
                ICON_FOLDER_OPEN,
                PaletteCommand::OpenFolder,
            ),
            (
                "Switch to Graph View".to_string(),
                mod_shortcut("1").to_string(),
                ICON_GRAPH,
                PaletteCommand::ViewGraph,
            ),
            (
                "Switch to Table View".to_string(),
                mod_shortcut("2").to_string(),
                ICON_TABLE,
                PaletteCommand::ViewTable,
            ),
            (
                "Switch to Split View".to_string(),
                mod_shortcut("3").to_string(),
                ICON_SPLIT,
                PaletteCommand::ViewSplit,
            ),
            (
                "Reheat Force-Directed Graph".to_string(),
                "R".to_string(),
                ICON_REFRESH,
                PaletteCommand::ReheatGraph,
            ),
            (
                "Fit Graph to Viewport".to_string(),
                "F".to_string(),
                ICON_FIT,
                PaletteCommand::FitGraph,
            ),
            (
                "Re-index Vault Files".to_string(),
                mod_shortcut("R").to_string(),
                ICON_REFRESH,
                PaletteCommand::RefreshVault,
            ),
        ];

        for (label, hint, ic, cmd) in commands {
            if let Some(score) = fuzzy_score(&label, q) {
                scored.push((
                    score + if q.is_empty() { 300 } else { 120 },
                    PaletteEntry {
                        group: "Commands",
                        icon: ic,
                        label,
                        note: hint,
                        is_red: false,
                        action: PaletteAction::Command(cmd),
                    },
                ));
            }
        }

        scored.sort_by(|a, b| b.0.cmp(&a.0));
        scored.into_iter().take(12).map(|(_, e)| e).collect()
    }

    pub(crate) fn move_palette_selection(&mut self, delta: isize, cx: &mut Context<Self>) {
        let len = self.compute_palette_entries().len();
        if len == 0 {
            self.palette_selected = 0;
            return;
        }
        let current = self.palette_selected.min(len - 1) as isize;
        let next = (current + delta).rem_euclid(len as isize);
        self.palette_selected = next as usize;
        cx.notify();
    }

    pub(crate) fn execute_palette_selected(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let entries = self.compute_palette_entries();
        if entries.is_empty() {
            return;
        }
        let idx = self.palette_selected.min(entries.len() - 1);
        if let Some(entry) = entries.get(idx).cloned() {
            self.run_palette_action(entry.action, window, cx);
        }
    }

    pub(crate) fn run_palette_action(
        &mut self,
        action: PaletteAction,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.close_palette(window, cx);
        match action {
            PaletteAction::OpenFile(fid) => {
                self.focus_file_in_graph(fid, cx);
                self.show_inspector = true;
            }
            PaletteAction::CreateUnresolved(target) => {
                self.materialize_unresolved_link(&target, cx);
            }
            PaletteAction::FilterFolder(folder) => {
                self.folder_filter = Some(folder);
                self.rebuild_graph(cx);
            }
            PaletteAction::FilterTag(tag) => {
                self.tag_filter = Some(tag);
                self.rebuild_graph(cx);
            }
            PaletteAction::Command(cmd) => match cmd {
                PaletteCommand::QuickLook => self.preview_selected_file(true, window, cx),
                PaletteCommand::OpenDriveModal => self.open_drive_modal(window, cx),
                PaletteCommand::SyncDrive => self.sync_google_drive_now(cx),
                PaletteCommand::NewNote => self.open_create_modal(CreateKind::Note, window, cx),
                PaletteCommand::NewFolder => self.open_create_modal(CreateKind::Folder, window, cx),
                PaletteCommand::OpenFolder => self.prompt_open_folder(cx),
                PaletteCommand::ViewGraph => {
                    self.view_mode = ViewMode::Graph;
                    cx.notify();
                }
                PaletteCommand::ViewTable => {
                    self.view_mode = ViewMode::Table;
                    cx.notify();
                }
                PaletteCommand::ViewSplit => {
                    self.view_mode = ViewMode::Split;
                    cx.notify();
                }
                PaletteCommand::ReheatGraph => {
                    if self.view_mode == ViewMode::Table {
                        self.view_mode = ViewMode::Graph;
                    }
                    self.reheat_graph_now(cx);
                }
                PaletteCommand::FitGraph => {
                    if self.view_mode == ViewMode::Table {
                        self.view_mode = ViewMode::Graph;
                    }
                    self.fit_graph_now(cx);
                }
                PaletteCommand::RefreshVault => self.reload_vault_internal(true, cx),
            },
        }
    }

    pub(crate) fn render_palette_overlay(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let entries = self.compute_palette_entries();
        let active_idx = self.palette_selected.min(entries.len().saturating_sub(1));

        div()
            .id("palette-scrim")
            .absolute()
            .inset_0()
            .bg(Theme::scrim())
            .flex()
            .items_start()
            .justify_center()
            .pt(px(72.))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, window, cx| {
                    this.close_palette(window, cx);
                }),
            )
            .child(
                div()
                    .id("palette-card")
                    .w(px(560.))
                    .max_h(px(476.))
                    .bg(Theme::paper())
                    .rounded(px(Theme::RADIUS_DIALOG))
                    .shadow(Theme::overlay_shadow())
                    .overflow_hidden()
                    .flex()
                    .flex_col()
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    // Search header (`44px`, bottom 1px hairline)
                    .child(
                        div()
                            .border_b_1()
                            .border_color(Theme::hairline())
                            .child(self.palette_input.clone()),
                    )
                    // Results list
                    .child(
                        div()
                            .id("palette-list")
                            .flex_1()
                            .overflow_y_scroll()
                            .p(px(6.))
                            .flex()
                            .flex_col()
                            .gap(px(2.))
                            .when(entries.is_empty(), |this| {
                                this.child(
                                    div()
                                        .p(px(16.))
                                        .text_center()
                                        .text_size(px(Theme::TEXT_UI))
                                        .text_color(Theme::ink_muted())
                                        .child(format!(
                                            "No results matching \"{}\".",
                                            self.palette_query
                                        )),
                                )
                            })
                            .children(entries.into_iter().enumerate().map(|(idx, entry)| {
                                let selected = idx == active_idx;
                                let action = entry.action.clone();
                                div()
                                    .id(SharedString::from(format!("pal-item-{idx}")))
                                    .flex()
                                    .items_center()
                                    .gap(px(10.))
                                    .h(px(32.))
                                    .px(px(10.))
                                    .rounded(px(Theme::RADIUS_TOOL))
                                    .cursor_pointer()
                                    .bg(if selected {
                                        Theme::selected()
                                    } else {
                                        gpui::rgba(0)
                                    })
                                    .hover(|s| s.bg(Theme::hover()))
                                    .on_click(cx.listener(move |this, _, window, cx| {
                                        this.run_palette_action(action.clone(), window, cx);
                                    }))
                                    .child(icon(
                                        entry.icon,
                                        15.0,
                                        if entry.is_red {
                                            Theme::stamp_red()
                                        } else {
                                            Theme::ink_muted()
                                        },
                                    ))
                                    .child(
                                        div()
                                            .flex_1()
                                            .min_w_0()
                                            .overflow_hidden()
                                            .whitespace_nowrap()
                                            .text_ellipsis()
                                            .text_color(if entry.is_red {
                                                Theme::stamp_red()
                                            } else {
                                                Theme::ink()
                                            })
                                            .font_weight(if selected {
                                                FontWeight::MEDIUM
                                            } else {
                                                FontWeight::NORMAL
                                            })
                                            .child(entry.label),
                                    )
                                    .child(
                                        div()
                                            .text_size(px(11.))
                                            .font_family(Theme::font_mono())
                                            .text_color(Theme::ink_muted())
                                            .child(entry.note),
                                    )
                                    .child(
                                        div()
                                            .text_size(px(11.))
                                            .text_color(Theme::ink_subtle())
                                            .child(entry.group),
                                    )
                            })),
                    ),
            )
    }
}

pub(crate) fn format_create_note_label(target: &str) -> String {
    let trimmed = target.trim();
    if trimmed.to_ascii_lowercase().ends_with(".md") {
        format!("Create {trimmed}")
    } else {
        format!("Create {trimmed}.md")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn avoids_double_md_extension_in_create_label() {
        assert_eq!(format_create_note_label("Unwritten Spec"), "Create Unwritten Spec.md");
        assert_eq!(format_create_note_label("Unwritten Spec.md"), "Create Unwritten Spec.md");
        assert_eq!(format_create_note_label("Notes/Spec.MD"), "Create Notes/Spec.MD");
    }
}
