use gpui::{Context, FontWeight, SharedString, div, prelude::*, px, rgb};

use crate::assets::{
    ICON_BROKEN_LINK, ICON_CHECK, ICON_EXTERNAL, ICON_EYE, ICON_FILE, ICON_FILE_TEXT, ICON_FIT,
    ICON_FOLDER_OPEN, ICON_LINK, ICON_PLUS, ICON_TAG, ICON_TRASH,
};
use crate::colors::{ColorSource, PICKER_SWATCHES, ResolvedColor, format_hex};
use crate::theme::Theme;
use crate::ui::app::{CreateKind, QuickFilter, RustidianApp, Selection, ViewMode};
use crate::ui::preview::{
    PreviewKind, classify_preview_kind, native_preview_label, native_preview_tooltip,
    trigger_native_preview,
};
use crate::ui::primitives::{ButtonVariant, action_button, icon, section_heading};
use crate::ui::tooltip::{TooltipExt, mod_shortcut};

const MAX_FOLDER_DIRECT_FILES: usize = 30;
const MAX_SUMMARY_UNRESOLVED: usize = 20;

impl RustidianApp {
    /// Right square paper sheet (`0px` corners, pure `#ffffff` background).
    /// Supports File sheets (with rich inline native previews + individual color picker),
    /// Folder sheets (with cascading branch color picker), Unresolved ghost sheets,
    /// and Vault Summary.
    pub(crate) fn render_inspector(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let content = match &self.selection {
            Selection::File(fid) => {
                if self.vault.files.get(*fid).is_some() {
                    self.render_file_sheet(*fid, cx).into_any_element()
                } else {
                    self.render_vault_summary_sheet(cx).into_any_element()
                }
            }
            Selection::Folder(folder_rel) => {
                self.render_folder_sheet(folder_rel, cx).into_any_element()
            }
            Selection::Unresolved(key) => self.render_unresolved_sheet(key, cx).into_any_element(),
            Selection::None => self.render_vault_summary_sheet(cx).into_any_element(),
        };

        div()
            .w(px(self.inspector_width))
            .h_full()
            .flex_shrink_0()
            .flex()
            .flex_col()
            .bg(Theme::paper())
            .child(content)
    }

    fn render_file_sheet(&self, file_id: usize, cx: &mut Context<Self>) -> impl IntoElement {
        let file = &self.vault.files[file_id];
        let color = self
            .colors
            .resolve_file(&self.vault, &file.rel_path, &file.folder);
        let rel_path = file.rel_path.clone();
        let rel_path_tooltip = file.rel_path.clone();
        let title_display = file.title.clone();
        let title_tooltip = file.title.clone();
        let abs_preview = file.abs_path.clone();
        let abs_open = file.abs_path.clone();
        let abs_reveal = file.abs_path.clone();
        let reveal_tip = if cfg!(target_os = "macos") {
            "Reveal file in Finder"
        } else {
            "Show file in system file explorer"
        };
        let trash_tip = if cfg!(target_os = "macos") {
            "Move file to Trash"
        } else {
            "Move file to Recycle Bin"
        };
        let words_label = if file.word_count == 1 {
            "1 word".to_string()
        } else {
            format!("{} words", file.word_count)
        };
        let outgoing: Vec<(Option<usize>, Option<String>, String, String, String)> = file
            .outgoing_links
            .iter()
            .map(|l| {
                let target_rel = l
                    .target_file
                    .and_then(|tid| self.vault.files.get(tid))
                    .map(|f| f.rel_path.clone())
                    .unwrap_or_else(|| l.target.clone());
                let label = l.alias.clone().unwrap_or_else(|| l.target.clone());
                (
                    l.target_file,
                    l.unresolved_key.clone(),
                    l.target.clone(),
                    label,
                    target_rel,
                )
            })
            .collect();
        let backlinks: Vec<(usize, String, String)> = file
            .backlinks
            .iter()
            .filter_map(|&bid| {
                self.vault
                    .files
                    .get(bid)
                    .map(|f| (bid, f.title.clone(), f.rel_path.clone()))
            })
            .collect();
        let tags = file.tags.clone();
        let preview_on_top = matches!(
            classify_preview_kind(file),
            PreviewKind::Image
                | PreviewKind::Svg
                | PreviewKind::GoogleWorkspace
                | PreviewKind::MediaOrDocument(_)
        );
        let mut preview_top = if preview_on_top {
            Some(self.render_file_preview(file, cx))
        } else {
            None
        };
        let mut preview_bottom = if !preview_on_top {
            Some(self.render_file_preview(file, cx))
        } else {
            None
        };

        div()
            .size_full()
            .flex()
            .flex_col()
            // Subtle 3px paper top accent rule in the file's color
            .child(div().h(px(3.)).w_full().flex_shrink_0().bg(color.accent))
            // Paper sheet header
            .child(
                div()
                    .flex_shrink_0()
                    .p(px(14.))
                    .border_b_1()
                    .border_color(Theme::hairline())
                    .flex()
                    .flex_col()
                    .gap(px(8.))
                    .child(
                        div()
                            .flex()
                            .items_start()
                            .gap(px(8.))
                            .min_w_0()
                            .child(div().pt(px(2.)).flex_shrink_0().child(icon(
                                if file.is_markdown {
                                    ICON_FILE_TEXT
                                } else {
                                    ICON_FILE
                                },
                                16.0,
                                color.accent,
                            )))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .flex()
                                    .flex_col()
                                    .gap(px(2.))
                                    .child(
                                        div()
                                            .id("insp-file-title")
                                            .w_full()
                                            .min_w_0()
                                            .overflow_hidden()
                                            .whitespace_nowrap()
                                            .text_ellipsis()
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_size(px(15.))
                                            .text_color(Theme::ink())
                                            .paper_tooltip(title_tooltip)
                                            .child(title_display),
                                    )
                                    .child(
                                        div()
                                            .id("insp-file-path")
                                            .w_full()
                                            .min_w_0()
                                            .overflow_hidden()
                                            .whitespace_nowrap()
                                            .text_ellipsis()
                                            .font_family(Theme::font_mono())
                                            .text_size(px(11.))
                                            .text_color(Theme::ink_muted())
                                            .paper_tooltip(rel_path_tooltip)
                                            .child(file.rel_path.clone()),
                                    ),
                            ),
                    )
                    // Metadata strip
                    .child(
                        div()
                            .flex()
                            .flex_wrap()
                            .items_center()
                            .gap(px(10.))
                            .font_family(Theme::font_mono())
                            .text_size(px(11.))
                            .text_color(Theme::ink_muted())
                            .child(file.formatted_size())
                            .when(file.word_count > 0, |this| this.child(words_label))
                            .child(file.formatted_modified()),
                    )
                    // Action buttons
                    .child(
                        div()
                            .flex()
                            .flex_wrap()
                            .items_center()
                            .gap(px(6.))
                            .pt(px(2.))
                            .child(
                                action_button(
                                    "insp-preview",
                                    native_preview_label(),
                                    Some(ICON_EYE),
                                    ButtonVariant::Secondary,
                                )
                                .paper_tooltip_with_shortcut(native_preview_tooltip(), "Space")
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    window.focus(&this.focus_handle, cx);
                                    if abs_preview.exists() {
                                        trigger_native_preview(&abs_preview, window, cx);
                                    } else {
                                        this.show_toast("File no longer exists on disk", true);
                                        cx.notify();
                                    }
                                })),
                            )
                            .child(
                                action_button(
                                    "insp-open",
                                    "Open",
                                    Some(ICON_EXTERNAL),
                                    ButtonVariant::Secondary,
                                )
                                .paper_tooltip("Open file with default system application")
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    window.focus(&this.focus_handle, cx);
                                    if abs_open.exists() {
                                        cx.open_with_system(&abs_open);
                                    } else {
                                        this.show_toast("File no longer exists on disk", true);
                                        cx.notify();
                                    }
                                })),
                            )
                            .child(
                                action_button(
                                    "insp-reveal",
                                    "Reveal",
                                    Some(ICON_FOLDER_OPEN),
                                    ButtonVariant::Secondary,
                                )
                                .paper_tooltip(reveal_tip)
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    window.focus(&this.focus_handle, cx);
                                    if abs_reveal.exists() {
                                        cx.reveal_path(&abs_reveal);
                                    } else {
                                        this.show_toast("File no longer exists on disk", true);
                                        cx.notify();
                                    }
                                })),
                            )
                            .child(
                                action_button(
                                    "insp-focus",
                                    "Graph",
                                    Some(ICON_FIT),
                                    ButtonVariant::Secondary,
                                )
                                .paper_tooltip("Center and highlight this file in the Force Graph")
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    window.focus(&this.focus_handle, cx);
                                    this.focus_file_in_graph(file_id, cx);
                                })),
                            )
                            .child(
                                action_button(
                                    "insp-trash",
                                    "Trash",
                                    Some(ICON_TRASH),
                                    ButtonVariant::Danger,
                                )
                                .paper_tooltip(trash_tip)
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    window.focus(&this.focus_handle, cx);
                                    this.trash_file_ids(&[file_id], cx);
                                })),
                            ),
                    ),
            )
                    // Scrollable inspector body
            .child(
                div()
                    .id("inspector-scroll")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .p(px(14.))
                    .flex()
                    .flex_col()
                    .gap(px(16.))
                    // Compact visual/media previews lead right under the header
                    .when_some(preview_top.take(), |this, preview_el| {
                        this.child(
                            div()
                                .flex()
                                .flex_col()
                                .gap(px(6.))
                                .child(section_heading("Preview", None))
                                .child(preview_el),
                        )
                    })
                    // Individual editable color section
                    .child(self.render_color_editor(rel_path, false, color, cx))
                    // Tags
                    .when(!tags.is_empty(), |this| {
                        this.child(
                            div()
                                .flex()
                                .flex_col()
                                .gap(px(6.))
                                .child(section_heading("Tags", Some(tags.len())))
                                .child(
                                    div()
                                        .flex()
                                        .flex_wrap()
                                        .gap(px(6.))
                                        .px(px(4.))
                                        .children(tags.into_iter().map(|tag| {
                                            let active =
                                                self.tag_filter.as_deref() == Some(tag.as_str());
                                            let t_click = tag.clone();
                                            let tag_tip = if active {
                                                format!("Clear #{tag} tag filter")
                                            } else {
                                                format!("Filter graph and table by #{tag}")
                                            };
                                            div()
                                                .id(SharedString::from(format!("insp-tag-{tag}")))
                                                .flex()
                                                .items_center()
                                                .gap(px(4.))
                                                .h(px(24.))
                                                .px(px(8.))
                                                .rounded(px(Theme::RADIUS_SM))
                                                .bg(if active {
                                                    Theme::ink()
                                                } else {
                                                    Theme::track()
                                                })
                                                .text_color(if active {
                                                    Theme::paper()
                                                } else {
                                                    Theme::ink()
                                                })
                                                .text_size(px(Theme::TEXT_SM))
                                                .cursor_pointer()
                                                .hover(move |s| {
                                                    if active {
                                                        s
                                                    } else {
                                                        s.bg(Theme::hover())
                                                    }
                                                })
                                                .paper_tooltip(tag_tip)
                                                .on_click(cx.listener(
                                                    move |this, _, window, cx| {
                                                        window.focus(&this.focus_handle, cx);
                                                        if this.tag_filter.as_deref()
                                                            == Some(t_click.as_str())
                                                        {
                                                            this.tag_filter = None;
                                                        } else {
                                                            this.tag_filter = Some(t_click.clone());
                                                        }
                                                        this.rebuild_graph(cx);
                                                    },
                                                ))
                                                .child(icon(
                                                    ICON_TAG,
                                                    12.0,
                                                    if active {
                                                        Theme::paper()
                                                    } else {
                                                        Theme::ink_muted()
                                                    },
                                                ))
                                                .child(tag)
                                        })),
                                ),
                        )
                    })
                    // Outgoing [[wikilinks]]
                    .when(!outgoing.is_empty(), |this| {
                        this.child(
                            div()
                                .flex()
                                .flex_col()
                                .gap(px(4.))
                                .child(section_heading("Outgoing Links", Some(outgoing.len())))
                                .children(outgoing.into_iter().enumerate().map(
                                    |(idx, (target_file, unresolved_key, raw_target, label, target_rel))| {
                                        if let Some(tid) = target_file {
                                            let link_tip = format!("Inspect linked note: {target_rel}");
                                            div()
                                                .id(SharedString::from(format!("out-link-{idx}")))
                                                .flex()
                                                .items_center()
                                                .gap(px(8.))
                                                .h(px(Theme::ROW_H))
                                                .px(px(8.))
                                                .rounded(px(Theme::RADIUS_SM))
                                                .cursor_pointer()
                                                .hover(|s| s.bg(Theme::hover()))
                                                .paper_tooltip(link_tip)
                                                .on_click(cx.listener(
                                                    move |this, _, window, cx| {
                                                        window.focus(&this.focus_handle, cx);
                                                        this.select_file(tid, cx);
                                                    },
                                                ))
                                                .child(icon(
                                                    ICON_LINK,
                                                    14.0,
                                                    Theme::ballpoint_blue(),
                                                ))
                                                .child(
                                                    div()
                                                        .flex_1()
                                                        .min_w_0()
                                                        .overflow_hidden()
                                                        .whitespace_nowrap()
                                                        .text_ellipsis()
                                                        .text_color(Theme::ink())
                                                        .child(label),
                                                )
                                                .into_any_element()
                                        } else {
                                            let target_name = raw_target.clone();
                                            let target_create = raw_target.clone();
                                            let create_tip = format!(
                                                "Create {} on disk and resolve link",
                                                format_note_filename(&raw_target)
                                            );
                                            let inspect_tip = format!(
                                                "Inspect unresolved link [[{raw_target}]]"
                                            );
                                            div()
                                                .flex()
                                                .items_center()
                                                .justify_between()
                                                .gap(px(8.))
                                                .min_h(px(32.))
                                                .px(px(8.))
                                                .py(px(3.))
                                                .border_1()
                                                .border_dashed()
                                                .border_color(Theme::stamp_red())
                                                .bg(Theme::paper())
                                                .child(
                                                    div()
                                                        .id(SharedString::from(format!(
                                                            "out-ghost-{idx}"
                                                        )))
                                                        .flex()
                                                        .flex_1()
                                                        .items_center()
                                                        .gap(px(6.))
                                                        .min_w_0()
                                                        .cursor_pointer()
                                                        .paper_tooltip(inspect_tip)
                                                        .on_click(cx.listener(
                                                            move |this, _, window, cx| {
                                                                window
                                                                    .focus(&this.focus_handle, cx);
                                                                if let Some(key) =
                                                                    unresolved_key.clone()
                                                                {
                                                                    this.selection =
                                                                        Selection::Unresolved(key);
                                                                    this.show_inspector = true;
                                                                    cx.notify();
                                                                }
                                                            },
                                                        ))
                                                        .child(icon(
                                                            ICON_BROKEN_LINK,
                                                            14.0,
                                                            Theme::stamp_red(),
                                                        ))
                                                        .child(
                                                            div()
                                                                .flex_1()
                                                                .min_w_0()
                                                                .overflow_hidden()
                                                                .whitespace_nowrap()
                                                                .text_ellipsis()
                                                                .text_color(Theme::stamp_red())
                                                                .child(target_name),
                                                        ),
                                                )
                                                .child(
                                                    action_button(
                                                        SharedString::from(format!(
                                                            "create-ghost-{idx}"
                                                        )),
                                                        "Create",
                                                        Some(ICON_PLUS),
                                                        ButtonVariant::Dashed,
                                                    )
                                                    .paper_tooltip(create_tip)
                                                    .on_click(cx.listener(
                                                        move |this, _, window, cx| {
                                                            window.focus(&this.focus_handle, cx);
                                                            this.materialize_unresolved_link(
                                                                &target_create,
                                                                cx,
                                                            );
                                                        },
                                                    )),
                                                )
                                                .into_any_element()
                                        }
                                    },
                                )),
                        )
                    })
                    // Incoming Backlinks
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(2.))
                            .child(section_heading("Backlinks", Some(backlinks.len())))
                            .when(backlinks.is_empty(), |this| {
                                this.child(
                                    div()
                                        .px(px(8.))
                                        .text_size(px(Theme::TEXT_SM))
                                        .text_color(Theme::ink_muted())
                                        .child("No incoming references yet."),
                                )
                            })
                            .children(backlinks.into_iter().map(|(bid, title, rel)| {
                                let tip = format!("Inspect backlink: {rel}");
                                div()
                                    .id(SharedString::from(format!("backlink-{bid}")))
                                    .flex()
                                    .items_center()
                                    .justify_between()
                                    .gap(px(8.))
                                    .h(px(Theme::ROW_H))
                                    .px(px(8.))
                                    .rounded(px(Theme::RADIUS_SM))
                                    .cursor_pointer()
                                    .hover(|s| s.bg(Theme::hover()))
                                    .paper_tooltip(tip)
                                    .on_click(cx.listener(move |this, _, window, cx| {
                                        window.focus(&this.focus_handle, cx);
                                        this.select_file(bid, cx);
                                    }))
                                    .child(
                                        div()
                                            .flex_1()
                                            .min_w_0()
                                            .overflow_hidden()
                                            .whitespace_nowrap()
                                            .text_ellipsis()
                                            .text_color(Theme::ink())
                                            .child(title),
                                    )
                                    .child(
                                        div()
                                            .max_w(px(124.))
                                            .min_w_0()
                                            .flex_shrink_1()
                                            .overflow_hidden()
                                            .whitespace_nowrap()
                                            .text_ellipsis()
                                            .font_family(Theme::font_mono())
                                            .text_size(px(11.))
                                            .text_color(Theme::ink_muted())
                                            .child(rel),
                                    )
                            })),
                    )
                    // Full Markdown & line-numbered code paper preview
                    .when_some(preview_bottom.take(), |this, preview_el| {
                        this.child(
                            div()
                                .flex()
                                .flex_col()
                                .gap(px(6.))
                                .child(section_heading("Preview", None))
                                .child(preview_el),
                        )
                    }),
            )
    }

    fn render_folder_sheet(&self, folder_rel: &str, cx: &mut Context<Self>) -> impl IntoElement {
        let Some(folder) = self
            .vault
            .folders
            .iter()
            .find(|f| f.rel_path == folder_rel)
            .cloned()
        else {
            return self.render_vault_summary_sheet(cx).into_any_element();
        };

        let color = self.colors.resolve_folder(&self.vault, &folder.rel_path);
        let abs_dir = self.vault.root.join(&folder.rel_path);
        let rel_scope = folder.rel_path.clone();
        let rel_for_table = folder.rel_path.clone();
        let is_scoped = self.folder_filter.as_deref() == Some(folder.rel_path.as_str());
        let has_subfolders = self
            .vault
            .folders
            .iter()
            .any(|f| f.parent == folder.rel_path);
        let direct_files: Vec<(usize, String, String)> = self
            .vault
            .files
            .iter()
            .filter(|f| f.folder == folder.rel_path)
            .take(MAX_FOLDER_DIRECT_FILES)
            .map(|f| (f.id, f.name.clone(), f.rel_path.clone()))
            .collect();
        let hidden_direct_count = folder.direct_file_count.saturating_sub(direct_files.len());
        let files_noun = if folder.total_file_count == 1 {
            "file"
        } else {
            "files"
        };
        let folder_meta = format!(
            "{}/ · {} {} · depth {}",
            folder.rel_path, folder.total_file_count, files_noun, folder.depth
        );
        let folder_meta_tip = folder_meta.clone();
        let folder_name_tip = folder.name.clone();
        let scope_tip = if is_scoped {
            "Clear folder scope and show all files in the vault"
        } else {
            "Filter Force Graph and Table to this folder branch"
        };
        let new_note_tip = format!("Create a new Markdown note inside {}/", folder.rel_path);
        let reveal_tip = if cfg!(target_os = "macos") {
            "Reveal folder in Finder"
        } else {
            "Show folder in system file explorer"
        };

        div()
            .size_full()
            .flex()
            .flex_col()
            .child(div().h(px(3.)).w_full().flex_shrink_0().bg(color.accent))
            .child(
                div()
                    .flex_shrink_0()
                    .p(px(14.))
                    .border_b_1()
                    .border_color(Theme::hairline())
                    .flex()
                    .flex_col()
                    .gap(px(8.))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(8.))
                            .min_w_0()
                            .child(div().flex_shrink_0().child(icon(
                                ICON_FOLDER_OPEN,
                                16.0,
                                color.accent,
                            )))
                            .child(
                                div()
                                    .id("insp-folder-name")
                                    .flex_1()
                                    .min_w_0()
                                    .overflow_hidden()
                                    .whitespace_nowrap()
                                    .text_ellipsis()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_size(px(15.))
                                    .text_color(Theme::ink())
                                    .paper_tooltip(folder_name_tip)
                                    .child(folder.name.clone()),
                            ),
                    )
                    .child(
                        div()
                            .id("insp-folder-meta")
                            .w_full()
                            .min_w_0()
                            .overflow_hidden()
                            .whitespace_nowrap()
                            .text_ellipsis()
                            .font_family(Theme::font_mono())
                            .text_size(px(11.))
                            .text_color(Theme::ink_muted())
                            .paper_tooltip(folder_meta_tip)
                            .child(folder_meta),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_wrap()
                            .gap(px(6.))
                            .pt(px(2.))
                            .child(
                                action_button(
                                    "folder-scope-btn",
                                    if is_scoped { "Show All" } else { "Scope Graph" },
                                    Some(ICON_FIT),
                                    if is_scoped {
                                        ButtonVariant::Ink
                                    } else {
                                        ButtonVariant::Secondary
                                    },
                                )
                                .paper_tooltip(scope_tip)
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    window.focus(&this.focus_handle, cx);
                                    if this.folder_filter.as_deref() == Some(rel_scope.as_str()) {
                                        this.folder_filter = None;
                                    } else {
                                        this.folder_filter = Some(rel_scope.clone());
                                    }
                                    this.rebuild_graph(cx);
                                })),
                            )
                            .child(
                                action_button(
                                    "folder-new-note",
                                    "New Note",
                                    Some(ICON_PLUS),
                                    ButtonVariant::Secondary,
                                )
                                .paper_tooltip_with_shortcut(new_note_tip, mod_shortcut("N"))
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.open_create_modal(CreateKind::Note, window, cx);
                                })),
                            )
                            .child(
                                action_button(
                                    "folder-reveal",
                                    "Reveal",
                                    Some(ICON_FOLDER_OPEN),
                                    ButtonVariant::Secondary,
                                )
                                .paper_tooltip(reveal_tip)
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    window.focus(&this.focus_handle, cx);
                                    cx.reveal_path(&abs_dir);
                                })),
                            ),
                    ),
            )
            .child(
                div()
                    .id("folder-inspector-scroll")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .p(px(14.))
                    .flex()
                    .flex_col()
                    .gap(px(16.))
                    // Cascading Folder Color Picker
                    .child(self.render_color_editor(folder.rel_path.clone(), true, color, cx))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(2.))
                            .child(section_heading(
                                "Direct Files",
                                Some(folder.direct_file_count),
                            ))
                            .when(direct_files.is_empty(), |this| {
                                this.child(
                                    div()
                                        .px(px(8.))
                                        .text_size(px(Theme::TEXT_SM))
                                        .text_color(Theme::ink_muted())
                                        .child(if has_subfolders {
                                            "Contains subfolders only."
                                        } else {
                                            "Empty folder."
                                        }),
                                )
                            })
                            .children(direct_files.into_iter().map(|(fid, name, rel)| {
                                let fcolor = self.colors.resolve_file(
                                    &self.vault,
                                    &self.vault.files[fid].rel_path,
                                    &self.vault.files[fid].folder,
                                );
                                let tip = format!("Inspect {rel}");
                                div()
                                    .id(SharedString::from(format!("dir-insp-file-{fid}")))
                                    .flex()
                                    .items_center()
                                    .gap(px(8.))
                                    .h(px(Theme::ROW_H))
                                    .px(px(8.))
                                    .rounded(px(Theme::RADIUS_SM))
                                    .cursor_pointer()
                                    .hover(|s| s.bg(Theme::hover()))
                                    .paper_tooltip(tip)
                                    .on_click(cx.listener(move |this, _, window, cx| {
                                        window.focus(&this.focus_handle, cx);
                                        this.select_file(fid, cx);
                                    }))
                                    .child(
                                        div()
                                            .size(px(7.))
                                            .flex_shrink_0()
                                            .bg(fcolor.tint)
                                            .border_1()
                                            .border_color(fcolor.accent),
                                    )
                                    .child(
                                        div()
                                            .flex_1()
                                            .min_w_0()
                                            .overflow_hidden()
                                            .whitespace_nowrap()
                                            .text_ellipsis()
                                            .text_color(Theme::ink())
                                            .child(name),
                                    )
                            }))
                            .when(hidden_direct_count > 0, |this| {
                                let more_label = if hidden_direct_count == 1 {
                                    "+ 1 more file — view all in Table".to_string()
                                } else {
                                    format!(
                                        "+ {hidden_direct_count} more files — view all in Table"
                                    )
                                };
                                this.child(
                                    div()
                                        .id("dir-insp-more-files")
                                        .flex()
                                        .items_center()
                                        .h(px(Theme::ROW_H))
                                        .px(px(8.))
                                        .rounded(px(Theme::RADIUS_SM))
                                        .font_family(Theme::font_mono())
                                        .text_size(px(11.))
                                        .text_color(Theme::ink_muted())
                                        .cursor_pointer()
                                        .hover(|s| s.bg(Theme::hover()).text_color(Theme::ink()))
                                        .paper_tooltip(
                                            "Scope Table view to this folder to browse all files",
                                        )
                                        .on_click(cx.listener(move |this, _, window, cx| {
                                            window.focus(&this.focus_handle, cx);
                                            this.folder_filter = Some(rel_for_table.clone());
                                            this.view_mode = ViewMode::Table;
                                            this.rebuild_graph(cx);
                                        }))
                                        .child(more_label),
                                )
                            }),
                    ),
            )
            .into_any_element()
    }

    /// Reusable Perplexity / Google Tonal Color Picker for both individual files and folders.
    fn render_color_editor(
        &self,
        target_rel: String,
        is_folder: bool,
        resolved: ResolvedColor,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let source_label = match resolved.source {
            ColorSource::CustomOverride => "Custom",
            ColorSource::InheritedFolder => "Inherited",
            ColorSource::HierarchyDefault => "Hierarchy",
        };
        let reset_target = target_rel.clone();
        let reset_tip = if is_folder {
            "Reset folder branch to automatic hierarchy color"
        } else {
            "Reset file to inherited folder or hierarchy color"
        };

        div()
            .flex()
            .flex_col()
            .gap(px(8.))
            .p(px(10.))
            .bg(Theme::surface())
            .border_1()
            .border_color(Theme::hairline())
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(6.))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(6.))
                            .min_w_0()
                            .child(
                                div()
                                    .size(px(10.))
                                    .flex_shrink_0()
                                    .bg(resolved.tint)
                                    .border_1()
                                    .border_color(resolved.accent),
                            )
                            .child(
                                div()
                                    .flex_shrink_0()
                                    .text_size(px(Theme::TEXT_SM))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(Theme::ink())
                                    .child(if is_folder { "Branch Color" } else { "File Color" }),
                            )
                            .child(
                                div()
                                    .min_w_0()
                                    .overflow_hidden()
                                    .whitespace_nowrap()
                                    .text_ellipsis()
                                    .font_family(Theme::font_mono())
                                    .text_size(px(11.))
                                    .text_color(Theme::ink_muted())
                                    .child(format!("{} · {source_label}", format_hex(resolved.hex))),
                            ),
                    )
                    .when(resolved.is_custom, |this| {
                        this.child(
                            div()
                                .id("color-reset-btn")
                                .flex_shrink_0()
                                .px(px(6.))
                                .py(px(2.))
                                .rounded(px(Theme::RADIUS_SM))
                                .text_size(px(11.))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(Theme::ink_muted())
                                .cursor_pointer()
                                .hover(|s| s.bg(Theme::hover()).text_color(Theme::ink()))
                                .paper_tooltip(reset_tip)
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    window.focus(&this.focus_handle, cx);
                                    if is_folder {
                                        this.reset_folder_color_override(&reset_target, cx);
                                    } else {
                                        this.reset_file_color_override(&reset_target, cx);
                                    }
                                }))
                                .child("Reset"),
                        )
                    }),
            )
            // 9 curated Perplexity + Google Material 3 light-mode swatches
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .gap(px(6.))
                    .children(PICKER_SWATCHES.iter().map(|swatch| {
                        let active = resolved.hex == swatch.accent_hex;
                        let target = target_rel.clone();
                        let hex = swatch.accent_hex;
                        let swatch_tip = format!(
                            "Set {} color to {} ({})",
                            if is_folder { "branch" } else { "file" },
                            swatch.name,
                            format_hex(swatch.accent_hex)
                        );
                        div()
                            .id(SharedString::from(format!("swatch-{}", swatch.id)))
                            .size(px(24.))
                            .rounded(px(6.))
                            .bg(rgb(swatch.accent_hex))
                            .border_1()
                            .border_color(if active { Theme::ink() } else { Theme::hairline() })
                            .flex()
                            .items_center()
                            .justify_center()
                            .cursor_pointer()
                            .hover(|s| s.opacity(0.88))
                            .paper_tooltip(swatch_tip)
                            .on_click(cx.listener(move |this, _, window, cx| {
                                window.focus(&this.focus_handle, cx);
                                if is_folder {
                                    this.set_folder_color_override(&target, hex, cx);
                                } else {
                                    this.set_file_color_override(&target, hex, cx);
                                }
                            }))
                            .when(active, |el| el.child(icon(ICON_CHECK, 12.0, Theme::paper())))
                    })),
            )
            // Custom hex input row (`#RRGGBB`)
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .child(div().flex_1().min_w_0().child(self.color_hex_input.clone()))
                    .child(
                        action_button("color-apply-hex", "Apply", None, ButtonVariant::Secondary)
                            .paper_tooltip("Apply custom #RRGGBB hex color to selection")
                            .on_click(cx.listener(|this, _, window, cx| {
                                let raw = this.color_hex_input.read(cx).text().to_string();
                                this.apply_custom_hex_to_selection(&raw, window, cx);
                            })),
                    ),
            )
            .when(is_folder, |this| {
                this.child(
                    div()
                        .text_size(px(11.))
                        .text_color(Theme::ink_muted())
                        .child("Subfolders & files step softly down this color unless overridden individually."),
                )
            })
    }

    fn render_unresolved_sheet(&self, key: &str, cx: &mut Context<Self>) -> impl IntoElement {
        let found = self.vault.unresolved.iter().find(|u| u.key == key).cloned();
        let Some(unresolved) = found else {
            return self.render_vault_summary_sheet(cx).into_any_element();
        };

        let create_target = unresolved.display.clone();
        let note_filename = format_note_filename(&unresolved.display);
        let create_btn_label = format!("Create {note_filename}");
        let display_tip = unresolved.display.clone();
        let refs: Vec<(usize, String)> = unresolved
            .referenced_by
            .iter()
            .filter_map(|&fid| {
                self.vault
                    .files
                    .get(fid)
                    .map(|f| (fid, f.rel_path.clone()))
            })
            .collect();

        div()
            .size_full()
            .flex()
            .flex_col()
            .child(
                div()
                    .id("unresolved-inspector-scroll")
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .overflow_y_scroll()
                    .p(px(16.))
                    .flex()
                    .flex_col()
                    .gap(px(14.))
                    .child(
                        div()
                            .p(px(14.))
                            .border_1()
                            .border_dashed()
                            .border_color(Theme::stamp_red())
                            .bg(Theme::paper())
                            .flex()
                            .flex_col()
                            .gap(px(8.))
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(8.))
                                    .min_w_0()
                                    .text_color(Theme::stamp_red())
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_size(px(15.))
                                    .child(div().flex_shrink_0().child(icon(
                                        ICON_BROKEN_LINK,
                                        16.0,
                                        Theme::stamp_red(),
                                    )))
                                    .child(
                                        div()
                                            .id("insp-unresolved-title")
                                            .flex_1()
                                            .min_w_0()
                                            .overflow_hidden()
                                            .whitespace_nowrap()
                                            .text_ellipsis()
                                            .paper_tooltip(display_tip)
                                            .child(unresolved.display.clone()),
                                    ),
                            )
                            .child(
                                div()
                                    .text_size(px(Theme::TEXT_UI))
                                    .text_color(Theme::ink_muted())
                                    .child("Unresolved wikilink — this note does not exist on disk yet."),
                            )
                            .child(
                                div().pt(px(4.)).child(
                                    action_button(
                                        "sheet-create-ghost",
                                        create_btn_label,
                                        Some(ICON_PLUS),
                                        ButtonVariant::Ink,
                                    )
                                    .paper_tooltip(
                                        "Create this Markdown note on disk and turn dashed links solid",
                                    )
                                    .on_click(cx.listener(move |this, _, window, cx| {
                                        window.focus(&this.focus_handle, cx);
                                        this.materialize_unresolved_link(&create_target, cx);
                                    })),
                                ),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(2.))
                            .child(section_heading("Referenced By", Some(refs.len())))
                            .children(refs.into_iter().map(|(fid, rel)| {
                                let tip = format!("Inspect referencing file: {rel}");
                                div()
                                    .id(SharedString::from(format!("ghost-ref-{fid}")))
                                    .flex()
                                    .items_center()
                                    .gap(px(8.))
                                    .h(px(Theme::ROW_H))
                                    .px(px(8.))
                                    .rounded(px(Theme::RADIUS_SM))
                                    .cursor_pointer()
                                    .hover(|s| s.bg(Theme::hover()))
                                    .paper_tooltip(tip)
                                    .on_click(cx.listener(move |this, _, window, cx| {
                                        window.focus(&this.focus_handle, cx);
                                        this.select_file(fid, cx);
                                    }))
                                    .child(div().flex_shrink_0().child(icon(
                                        ICON_FILE_TEXT,
                                        14.0,
                                        Theme::ink_muted(),
                                    )))
                                    .child(
                                        div()
                                            .flex_1()
                                            .min_w_0()
                                            .overflow_hidden()
                                            .whitespace_nowrap()
                                            .text_ellipsis()
                                            .text_color(Theme::ink())
                                            .child(rel),
                                    )
                            })),
                    ),
            )
            .into_any_element()
    }

    fn render_vault_summary_sheet(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let unresolved = self.vault.unresolved.clone();
        let total_unresolved = unresolved.len();
        let hidden_unresolved = total_unresolved.saturating_sub(MAX_SUMMARY_UNRESOLVED);
        let broken_count = self.vault.total_broken_links();
        let vault_name = self.vault.name.clone();
        let vault_name_tip = vault_name.clone();
        let vault_root_str = self.vault.root.display().to_string();
        let vault_root_tip = vault_root_str.clone();

        div()
            .size_full()
            .flex()
            .flex_col()
            .child(
                div()
                    .id("summary-inspector-scroll")
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .overflow_y_scroll()
                    .p(px(16.))
                    .flex()
                    .flex_col()
                    .gap(px(14.))
                    .child(
                        div()
                            .id("sum-vault-name")
                            .w_full()
                            .min_w_0()
                            .overflow_hidden()
                            .whitespace_nowrap()
                            .text_ellipsis()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_size(px(15.))
                            .text_color(Theme::ink())
                            .paper_tooltip(vault_name_tip)
                            .child(vault_name),
                    )
                    .child(
                        div()
                            .id("sum-vault-path")
                            .w_full()
                            .min_w_0()
                            .overflow_hidden()
                            .whitespace_nowrap()
                            .text_ellipsis()
                            .font_family(Theme::font_mono())
                            .text_size(px(11.))
                            .text_color(Theme::ink_muted())
                            .paper_tooltip(vault_root_tip)
                            .child(vault_root_str),
                    )
                    .child(
                        div()
                            .grid()
                            .grid_cols(2)
                            .gap(px(8.))
                            .child(
                                metric_card(
                                    "sum-metric-files",
                                    "Files",
                                    self.vault.files.len().to_string(),
                                    false,
                                    "Total files indexed in this vault — click to open Table view",
                                )
                                .cursor_pointer()
                                .hover(|s| s.bg(Theme::hover()))
                                .on_click(cx.listener(|this, _, window, cx| {
                                    window.focus(&this.focus_handle, cx);
                                    this.quick_filter = QuickFilter::All;
                                    this.view_mode = ViewMode::Table;
                                    cx.notify();
                                })),
                            )
                            .child(metric_card(
                                "sum-metric-folders",
                                "Folders",
                                self.vault.folders.len().to_string(),
                                false,
                                "Total folders indexed in this vault",
                            ))
                            .child(metric_card(
                                "sum-metric-links",
                                "Links",
                                self.vault.total_wikilinks().to_string(),
                                false,
                                "Total resolved [[wikilinks]] across Markdown notes",
                            ))
                            .child(
                                metric_card(
                                    "sum-metric-unresolved",
                                    "Unresolved",
                                    broken_count.to_string(),
                                    broken_count > 0,
                                    if broken_count > 0 {
                                        "Unresolved [[wikilinks]] — click to filter broken notes in Table view"
                                    } else {
                                        "All [[wikilinks]] in this vault resolve to real files"
                                    },
                                )
                                .when(broken_count > 0, |el| {
                                    el.cursor_pointer()
                                        .hover(|s| s.bg(Theme::stamp_red_bg()))
                                        .on_click(cx.listener(|this, _, window, cx| {
                                            window.focus(&this.focus_handle, cx);
                                            this.quick_filter = QuickFilter::BrokenLinks;
                                            this.view_mode = ViewMode::Table;
                                            cx.notify();
                                        }))
                                }),
                            ),
                    )
                    .when(!unresolved.is_empty(), |this| {
                        this.child(
                            div()
                                .flex()
                                .flex_col()
                                .gap(px(6.))
                                .child(section_heading("Unresolved Notes", Some(total_unresolved)))
                                .children(
                                    unresolved
                                        .into_iter()
                                        .take(MAX_SUMMARY_UNRESOLVED)
                                        .enumerate()
                                        .map(|(i, u)| {
                                            let target = u.display.clone();
                                            let ghost_key = u.key.clone();
                                            let inspect_tip = format!(
                                                "Inspect references for unresolved link [[{}]]",
                                                u.display
                                            );
                                            let create_tip = format!(
                                                "Create {} on disk",
                                                format_note_filename(&u.display)
                                            );
                                            div()
                                                .flex()
                                                .items_center()
                                                .justify_between()
                                                .gap(px(8.))
                                                .px(px(8.))
                                                .min_h(px(30.))
                                                .py(px(3.))
                                                .border_1()
                                                .border_dashed()
                                                .border_color(Theme::stamp_red())
                                                .child(
                                                    div()
                                                        .id(SharedString::from(format!(
                                                            "sum-ghost-{i}"
                                                        )))
                                                        .flex_1()
                                                        .min_w_0()
                                                        .overflow_hidden()
                                                        .whitespace_nowrap()
                                                        .text_ellipsis()
                                                        .text_color(Theme::stamp_red())
                                                        .cursor_pointer()
                                                        .paper_tooltip(inspect_tip)
                                                        .on_click(cx.listener(
                                                            move |this, _, window, cx| {
                                                                window
                                                                    .focus(&this.focus_handle, cx);
                                                                this.selection =
                                                                    Selection::Unresolved(
                                                                        ghost_key.clone(),
                                                                    );
                                                                this.show_inspector = true;
                                                                cx.notify();
                                                            },
                                                        ))
                                                        .child(u.display.clone()),
                                                )
                                                .child(
                                                    action_button(
                                                        SharedString::from(format!(
                                                            "sum-create-{i}"
                                                        )),
                                                        "Create",
                                                        Some(ICON_PLUS),
                                                        ButtonVariant::Dashed,
                                                    )
                                                    .paper_tooltip(create_tip)
                                                    .on_click(cx.listener(
                                                        move |this, _, window, cx| {
                                                            window.focus(&this.focus_handle, cx);
                                                            this.materialize_unresolved_link(
                                                                &target, cx,
                                                            );
                                                        },
                                                    )),
                                                )
                                        }),
                                )
                                .when(hidden_unresolved > 0, |el| {
                                    el.child(
                                        div()
                                            .px(px(8.))
                                            .font_family(Theme::font_mono())
                                            .text_size(px(11.))
                                            .text_color(Theme::ink_muted())
                                            .child(format!(
                                                "+ {hidden_unresolved} more unresolved notes — open Table (Unresolved)"
                                            )),
                                    )
                                }),
                        )
                    }),
            )
    }
}

fn format_note_filename(display: &str) -> String {
    if display.to_ascii_lowercase().ends_with(".md") {
        display.to_string()
    } else {
        format!("{display}.md")
    }
}

fn metric_card(
    id: &'static str,
    label: &'static str,
    value: String,
    red: bool,
    tooltip: &'static str,
) -> gpui::Stateful<gpui::Div> {
    div()
        .id(id)
        .p(px(10.))
        .bg(Theme::surface())
        .border_1()
        .border_color(if red { Theme::stamp_red() } else { Theme::hairline() })
        .when(red, |el| el.border_dashed())
        .flex()
        .flex_col()
        .gap(px(2.))
        .paper_tooltip(tooltip)
        .child(
            div()
                .text_size(px(11.))
                .text_color(if red {
                    Theme::stamp_red()
                } else {
                    Theme::ink_muted()
                })
                .child(label),
        )
        .child(
            div()
                .font_family(Theme::font_mono())
                .text_size(px(18.))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(if red { Theme::stamp_red() } else { Theme::ink() })
                .child(value),
        )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats_note_filename_without_double_md_extension() {
        assert_eq!(format_note_filename("Unwritten Spec"), "Unwritten Spec.md");
        assert_eq!(format_note_filename("Notes/Draft.md"), "Notes/Draft.md");
        assert_eq!(format_note_filename("README.MD"), "README.MD");
    }
}
