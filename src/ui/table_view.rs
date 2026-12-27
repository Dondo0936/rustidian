use std::ops::Range;

use gpui::{
    Context, FontWeight, MouseButton, SharedString, Window, div, prelude::*, px, uniform_list,
};

use crate::assets::{
    ICON_CHECK, ICON_CLOSE, ICON_EXTERNAL, ICON_FILE, ICON_FILE_TEXT, ICON_FOLDER_OPEN, ICON_TRASH,
};
use crate::theme::Theme;
use crate::ui::app::{QuickFilter, RustidianApp, Selection, SortColumn};
use crate::ui::primitives::{ButtonVariant, TooltipExt, action_button, filter_pill, icon};

const MAX_BATCH_OPEN: usize = 10;

impl RustidianApp {
    /// Dense virtualized file table inspired by Giấy UI `hang-hoa`:
    /// - Zero-jump 36px toolbar that swaps cleanly between Filter bar and Batch Action bar.
    /// - `28px` rows with Perplexity/Google hierarchy color swatches and Stamp Red unresolved counters.
    pub(crate) fn render_table_view(
        &mut self,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let filtered_ids = self.filtered_table_files();
        let total_rows = filtered_ids.len();
        let selected_count = self.table_selected.len();
        let visible_selected_count = filtered_ids
            .iter()
            .filter(|id| self.table_selected.contains(id))
            .count();
        let hidden_selected_count = selected_count.saturating_sub(visible_selected_count);
        let all_visible_selected =
            total_rows > 0 && visible_selected_count == total_rows;

        let filtered_for_list = filtered_ids.clone();
        let filtered_for_toggle_all = filtered_ids.clone();
        let filtered_for_reveal = filtered_ids.clone();
        let filtered_for_open = filtered_ids.clone();
        let selected_label = if hidden_selected_count > 0 {
            format!("{selected_count} selected ({hidden_selected_count} hidden)")
        } else {
            format!("{selected_count} selected")
        };

        // Zero-jump 36px bar
        let toolbar = if selected_count > 0 {
            div()
                .flex()
                .items_center()
                .justify_between()
                .h(px(Theme::SUBHEADER_H))
                .px(px(12.))
                .bg(Theme::surface())
                .border_b_1()
                .border_color(Theme::hairline())
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(10.))
                        .child(
                            div()
                                .id("batch-selected-summary")
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(Theme::ink())
                                .when(hidden_selected_count > 0, |el| {
                                    el.paper_tooltip(format!(
                                        "{visible_selected_count} visible and {hidden_selected_count} hidden by active filters"
                                    ))
                                })
                                .child(selected_label),
                        )
                        .child(
                            action_button("batch-clear", "Clear", None, ButtonVariant::Ghost)
                                .paper_tooltip_with_shortcut("Clear selected table rows", "Esc")
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.table_selected.clear();
                                    window.focus(&this.focus_handle, cx);
                                    cx.notify();
                                })),
                        ),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(6.))
                        .child(
                            action_button(
                                "batch-reveal",
                                "Reveal",
                                Some(ICON_FOLDER_OPEN),
                                ButtonVariant::Secondary,
                            )
                            .paper_tooltip(if cfg!(target_os = "macos") {
                                "Reveal first selected file in Finder"
                            } else {
                                "Reveal first selected file in File Explorer"
                            })
                            .on_click(cx.listener(move |this, _, window, cx| {
                                let target_id = filtered_for_reveal
                                    .iter()
                                    .copied()
                                    .find(|id| this.table_selected.contains(id))
                                    .or_else(|| this.table_selected.iter().min().copied());
                                if let Some(first_id) = target_id {
                                    if let Some(file) = this.vault.files.get(first_id) {
                                        cx.reveal_path(&file.abs_path);
                                    }
                                }
                                window.focus(&this.focus_handle, cx);
                            })),
                        )
                        .child(
                            action_button(
                                "batch-open",
                                "Open",
                                Some(ICON_EXTERNAL),
                                ButtonVariant::Secondary,
                            )
                            .paper_tooltip(if selected_count > MAX_BATCH_OPEN {
                                format!(
                                    "Open first {MAX_BATCH_OPEN} of {selected_count} selected files in default app"
                                )
                            } else {
                                format!(
                                    "Open {selected_count} selected {} in default app",
                                    if selected_count == 1 { "file" } else { "files" }
                                )
                            })
                            .on_click(cx.listener(move |this, _, window, cx| {
                                let mut ordered: Vec<usize> = filtered_for_open
                                    .iter()
                                    .copied()
                                    .filter(|id| this.table_selected.contains(id))
                                    .collect();
                                let mut hidden_ids: Vec<usize> = this
                                    .table_selected
                                    .iter()
                                    .copied()
                                    .filter(|id| !ordered.contains(id))
                                    .collect();
                                hidden_ids.sort_unstable();
                                ordered.extend(hidden_ids);

                                let total = ordered.len();
                                for fid in ordered.into_iter().take(MAX_BATCH_OPEN) {
                                    if let Some(file) = this.vault.files.get(fid) {
                                        cx.open_with_system(&file.abs_path);
                                    }
                                }
                                if total > MAX_BATCH_OPEN {
                                    this.show_toast(
                                        format!(
                                            "Opened first {MAX_BATCH_OPEN} of {total} selected files"
                                        ),
                                        false,
                                    );
                                    cx.notify();
                                }
                                window.focus(&this.focus_handle, cx);
                            })),
                        )
                        .child(
                            action_button(
                                "batch-trash",
                                "Move to Trash",
                                Some(ICON_TRASH),
                                ButtonVariant::Danger,
                            )
                            .paper_tooltip(format!(
                                "Move {selected_count} selected {} to system Trash",
                                if selected_count == 1 { "file" } else { "files" }
                            ))
                            .on_click(cx.listener(|this, _, window, cx| {
                                let mut ids: Vec<usize> =
                                    this.table_selected.iter().copied().collect();
                                ids.sort_unstable();
                                this.trash_file_ids(&ids, cx);
                                window.focus(&this.focus_handle, cx);
                            })),
                        ),
                )
        } else {
            div()
                .flex()
                .items_center()
                .justify_between()
                .gap(px(10.))
                .h(px(Theme::SUBHEADER_H))
                .px(px(12.))
                .bg(Theme::paper())
                .border_b_1()
                .border_color(Theme::hairline())
                .child(
                    div()
                        .flex_1()
                        .min_w(px(140.))
                        .max_w(px(260.))
                        .flex()
                        .items_center()
                        .gap(px(4.))
                        .child(div().flex_1().min_w_0().child(self.table_filter_input.clone()))
                        .when(!self.table_query.is_empty(), |this| {
                            this.child(
                                div()
                                    .id("tbl-clear-q")
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .size(px(24.))
                                    .rounded(px(Theme::RADIUS_SM))
                                    .cursor_pointer()
                                    .hover(|s| s.bg(Theme::hover()))
                                    .paper_tooltip("Clear table search filter")
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.table_query.clear();
                                        this.table_filter_input
                                            .update(cx, |inp, cx| inp.clear(window, cx));
                                        window.focus(&this.focus_handle, cx);
                                        cx.notify();
                                    }))
                                    .child(icon(ICON_CLOSE, 13.0, Theme::ink_muted())),
                            )
                        }),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .flex_shrink_0()
                        .gap(px(4.))
                        .child(
                            filter_pill(
                                "tbl-f-all",
                                "All",
                                self.quick_filter == QuickFilter::All,
                                false,
                            )
                            .paper_tooltip("Show all files in current scope")
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.quick_filter = QuickFilter::All;
                                window.focus(&this.focus_handle, cx);
                                cx.notify();
                            })),
                        )
                        .child(
                            filter_pill(
                                "tbl-f-md",
                                "Markdown",
                                self.quick_filter == QuickFilter::Markdown,
                                false,
                            )
                            .paper_tooltip(if self.quick_filter == QuickFilter::Markdown {
                                "Clear Markdown-only filter"
                            } else {
                                "Show only Markdown (.md) notes"
                            })
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.quick_filter =
                                    if this.quick_filter == QuickFilter::Markdown {
                                        QuickFilter::All
                                    } else {
                                        QuickFilter::Markdown
                                    };
                                window.focus(&this.focus_handle, cx);
                                cx.notify();
                            })),
                        )
                        .child(
                            filter_pill(
                                "tbl-f-broken",
                                "Unresolved",
                                self.quick_filter == QuickFilter::BrokenLinks,
                                true,
                            )
                            .paper_tooltip(if self.quick_filter == QuickFilter::BrokenLinks {
                                "Clear unresolved-link filter"
                            } else {
                                "Show only files with unresolved [[wikilinks]]"
                            })
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.quick_filter =
                                    if this.quick_filter == QuickFilter::BrokenLinks {
                                        QuickFilter::All
                                    } else {
                                        QuickFilter::BrokenLinks
                                    };
                                window.focus(&this.focus_handle, cx);
                                cx.notify();
                            })),
                        )
                        .child(
                            filter_pill(
                                "tbl-f-orphans",
                                "Orphans",
                                self.quick_filter == QuickFilter::Orphans,
                                false,
                            )
                            .paper_tooltip(if self.quick_filter == QuickFilter::Orphans {
                                "Clear orphan filter"
                            } else {
                                "Show only isolated files with no links or backlinks"
                            })
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.quick_filter = if this.quick_filter == QuickFilter::Orphans {
                                    QuickFilter::All
                                } else {
                                    QuickFilter::Orphans
                                };
                                window.focus(&this.focus_handle, cx);
                                cx.notify();
                            })),
                        )
                        .child(
                            div()
                                .pl(px(8.))
                                .font_family(Theme::font_mono())
                                .text_size(px(11.))
                                .text_color(Theme::ink_muted())
                                .child(format!("{total_rows} items")),
                        ),
                )
        };

        let header = div()
            .w_full()
            .flex()
            .items_center()
            .h(px(30.))
            .px(px(12.))
            .bg(Theme::surface())
            .border_b_1()
            .border_color(Theme::hairline())
            .overflow_hidden()
            .text_size(px(Theme::TEXT_SM))
            .font_weight(FontWeight::MEDIUM)
            .text_color(Theme::ink_muted())
            .child(
                div()
                    .w(px(26.))
                    .flex_shrink_0()
                    .flex()
                    .items_center()
                    .child(
                        checkbox_box("tbl-check-all", all_visible_selected)
                            .paper_tooltip(if all_visible_selected {
                                "Deselect all visible rows"
                            } else {
                                "Select all visible rows for batch actions"
                            })
                            .on_click(cx.listener(move |this, _, window, cx| {
                                if all_visible_selected {
                                    for id in &filtered_for_toggle_all {
                                        this.table_selected.remove(id);
                                    }
                                } else {
                                    for id in &filtered_for_toggle_all {
                                        this.table_selected.insert(*id);
                                    }
                                }
                                window.focus(&this.focus_handle, cx);
                                cx.notify();
                            })),
                    ),
            )
            .child(self.sort_header("Name", SortColumn::Name, None, false, cx))
            .child(self.sort_header("Folder", SortColumn::Folder, Some(94.0), false, cx))
            .child(self.sort_header("Links", SortColumn::Links, Some(54.0), true, cx))
            .child(self.sort_header("Back", SortColumn::Backlinks, Some(42.0), true, cx))
            .child(
                div()
                    .id("tbl-col-tags")
                    .w(px(86.))
                    .flex_shrink_0()
                    .pl(px(8.))
                    .whitespace_nowrap()
                    .overflow_hidden()
                    .paper_tooltip("Inline #tags extracted from each note")
                    .child("Tags"),
            )
            .child(self.sort_header("Size", SortColumn::Size, Some(58.0), true, cx))
            .child(self.sort_header("Modified", SortColumn::Modified, Some(118.0), true, cx));

        let body = if total_rows == 0 {
            let has_filters = self.has_active_filters();
            div()
                .flex_1()
                .flex()
                .flex_col()
                .items_center()
                .justify_center()
                .gap(px(10.))
                .text_color(Theme::ink_muted())
                .child(if has_filters {
                    "No files match the current filter."
                } else {
                    "This folder has no indexed files yet."
                })
                .when(has_filters, |this| {
                    this.child(
                        action_button(
                            "tbl-empty-clear",
                            "Clear Filters",
                            None,
                            ButtonVariant::Secondary,
                        )
                        .paper_tooltip("Reset all active folder, #tag, quick, and search filters")
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.clear_all_filters(window, cx);
                            window.focus(&this.focus_handle, cx);
                        })),
                    )
                })
        } else {
            div().flex_1().min_h_0().w_full().child(
                uniform_list(
                    "rustidian-file-table",
                    total_rows,
                    cx.processor(move |this, range: Range<usize>, _, cx| {
                        let mut items = Vec::with_capacity(range.len());
                        for row_idx in range {
                            let Some(&fid) = filtered_for_list.get(row_idx) else {
                                continue;
                            };
                            let Some(file) = this.vault.files.get(fid) else {
                                continue;
                            };

                            let is_active =
                                matches!(this.selection, Selection::File(id) if id == fid);
                            let is_checked = this.table_selected.contains(&fid);
                            let broken = file.broken_link_count();
                            let resolved = file.resolved_link_count();
                            let color = this
                                .colors
                                .resolve_file(&this.vault, &file.rel_path, &file.folder);
                            let folder_color = if file.folder.is_empty() {
                                None
                            } else {
                                Some(this.colors.resolve_folder(&this.vault, &file.folder))
                            };
                            let folder_label = if file.folder.is_empty() {
                                "/".to_string()
                            } else {
                                file.folder.clone()
                            };
                            let tags_str = file
                                .tags
                                .iter()
                                .take(2)
                                .map(|t| format!("#{t}"))
                                .collect::<Vec<_>>()
                                .join(" ");
                            let all_tags_tooltip = if file.tags.is_empty() {
                                None
                            } else {
                                Some(format!(
                                    "Tags: {}",
                                    file.tags
                                        .iter()
                                        .map(|t| format!("#{t}"))
                                        .collect::<Vec<_>>()
                                        .join(" ")
                                ))
                            };
                            let folder_tooltip = if file.folder.is_empty() {
                                "Vault root directory".to_string()
                            } else {
                                format!("Folder: {}/", file.folder)
                            };

                            let row_bg = if is_active || is_checked {
                                Theme::selected()
                            } else {
                                Theme::paper()
                            };

                            items.push(
                                div()
                                    .id(SharedString::from(format!("tbl-row-{fid}")))
                                    .w_full()
                                    .flex()
                                    .items_center()
                                    .h(px(Theme::ROW_H))
                                    .px(px(12.))
                                    .overflow_hidden()
                                    .bg(row_bg)
                                    .border_b_1()
                                    .border_color(Theme::hairline())
                                    .cursor_pointer()
                                    .hover(move |s| {
                                        if is_active || is_checked {
                                            s
                                        } else {
                                            s.bg(Theme::hover())
                                        }
                                    })
                                    .on_click(cx.listener(move |this, ev: &gpui::ClickEvent, window, cx| {
                                        this.select_file(fid, cx);
                                        window.focus(&this.focus_handle, cx);
                                        if let gpui::ClickEvent::Mouse(m) = ev {
                                            if m.down.click_count >= 2 {
                                                if let Some(f) = this.vault.files.get(fid) {
                                                    cx.open_with_system(&f.abs_path);
                                                }
                                            }
                                        }
                                    }))
                                    // Checkbox
                                    .child(
                                        div()
                                            .w(px(26.))
                                            .flex_shrink_0()
                                            .flex()
                                            .items_center()
                                            .child(
                                                checkbox_box(
                                                    SharedString::from(format!("tbl-chk-{fid}")),
                                                    is_checked,
                                                )
                                                .block_mouse_except_scroll()
                                                .paper_tooltip(if is_checked {
                                                    "Deselect row"
                                                } else {
                                                    "Select row for batch actions"
                                                })
                                                .on_mouse_down(MouseButton::Left, |_, _, cx| {
                                                    cx.stop_propagation()
                                                })
                                                .on_click(cx.listener(move |this, _, window, cx| {
                                                    cx.stop_propagation();
                                                    if !this.table_selected.remove(&fid) {
                                                        this.table_selected.insert(fid);
                                                    }
                                                    window.focus(&this.focus_handle, cx);
                                                    cx.notify();
                                                })),
                                            ),
                                    )
                                    // Name + square color swatch
                                    .child(
                                        div()
                                            .flex_1()
                                            .min_w(px(110.))
                                            .flex()
                                            .items_center()
                                            .gap(px(7.))
                                            .pr(px(6.))
                                            .overflow_hidden()
                                            .child(
                                                div()
                                                    .size(px(8.))
                                                    .flex_shrink_0()
                                                    .bg(color.tint)
                                                    .border_1()
                                                    .border_color(color.accent),
                                            )
                                            .child(icon(
                                                if file.is_markdown {
                                                    ICON_FILE_TEXT
                                                } else {
                                                    ICON_FILE
                                                },
                                                14.0,
                                                Theme::ink_muted(),
                                            ))
                                            .child(
                                                div()
                                                    .min_w_0()
                                                    .overflow_hidden()
                                                    .whitespace_nowrap()
                                                    .text_ellipsis()
                                                    .font_weight(if is_active {
                                                        FontWeight::MEDIUM
                                                    } else {
                                                        FontWeight::NORMAL
                                                    })
                                                    .text_color(Theme::ink())
                                                    .child(file.name.clone()),
                                            ),
                                    )
                                    // Folder badge tinted by branch color
                                    .child(
                                        div()
                                            .w(px(94.))
                                            .flex_shrink_0()
                                            .flex()
                                            .items_center()
                                            .overflow_hidden()
                                            .child(
                                                div()
                                                    .id(SharedString::from(format!(
                                                        "tbl-folder-{fid}"
                                                    )))
                                                    .max_w_full()
                                                    .overflow_hidden()
                                                    .whitespace_nowrap()
                                                    .text_ellipsis()
                                                    .px(px(6.))
                                                    .py(px(1.))
                                                    .rounded(px(4.))
                                                    .bg(folder_color
                                                        .map(|c| c.tint)
                                                        .unwrap_or_else(Theme::track))
                                                    .text_color(folder_color
                                                        .map(|c| c.accent)
                                                        .unwrap_or_else(Theme::ink_muted))
                                                    .font_family(Theme::font_mono())
                                                    .text_size(px(11.))
                                                    .paper_tooltip(folder_tooltip)
                                                    .child(folder_label),
                                            ),
                                    )
                                    // Outgoing links
                                    .child(
                                        div()
                                            .w(px(54.))
                                            .flex_shrink_0()
                                            .flex()
                                            .justify_end()
                                            .gap(px(3.))
                                            .whitespace_nowrap()
                                            .overflow_hidden()
                                            .font_family(Theme::font_mono())
                                            .text_size(px(Theme::TEXT_SM))
                                            .child(
                                                div()
                                                    .text_color(if resolved > 0 {
                                                        Theme::ink()
                                                    } else {
                                                        Theme::ink_subtle()
                                                    })
                                                    .child(resolved.to_string()),
                                            )
                                            .when(broken > 0, |this| {
                                                this.child(
                                                    div()
                                                        .id(SharedString::from(format!(
                                                            "tbl-broken-{fid}"
                                                        )))
                                                        .text_color(Theme::stamp_red())
                                                        .font_weight(FontWeight::SEMIBOLD)
                                                        .paper_tooltip(format!(
                                                            "{broken} unresolved {} — select row to create",
                                                            if broken == 1 { "link" } else { "links" }
                                                        ))
                                                        .child(format!("+{broken}!")),
                                                )
                                            }),
                                    )
                                    // Backlinks
                                    .child(
                                        div()
                                            .w(px(42.))
                                            .flex_shrink_0()
                                            .whitespace_nowrap()
                                            .overflow_hidden()
                                            .text_right()
                                            .font_family(Theme::font_mono())
                                            .text_size(px(Theme::TEXT_SM))
                                            .text_color(if file.backlinks.is_empty() {
                                                Theme::ink_subtle()
                                            } else {
                                                Theme::ink()
                                            })
                                            .child(file.backlinks.len().to_string()),
                                    )
                                    // Tags
                                    .child(
                                        div()
                                            .id(SharedString::from(format!("tbl-tags-{fid}")))
                                            .w(px(86.))
                                            .flex_shrink_0()
                                            .pl(px(8.))
                                            .overflow_hidden()
                                            .whitespace_nowrap()
                                            .text_ellipsis()
                                            .text_size(px(Theme::TEXT_SM))
                                            .text_color(Theme::ink_muted())
                                            .when_some(all_tags_tooltip, |el, tip| {
                                                el.paper_tooltip(tip)
                                            })
                                            .child(tags_str),
                                    )
                                    // Size
                                    .child(
                                        div()
                                            .w(px(58.))
                                            .flex_shrink_0()
                                            .whitespace_nowrap()
                                            .overflow_hidden()
                                            .text_right()
                                            .font_family(Theme::font_mono())
                                            .text_size(px(11.))
                                            .text_color(Theme::ink_muted())
                                            .child(file.formatted_size()),
                                    )
                                    // Modified
                                    .child(
                                        div()
                                            .w(px(118.))
                                            .flex_shrink_0()
                                            .pl(px(6.))
                                            .whitespace_nowrap()
                                            .overflow_hidden()
                                            .text_ellipsis()
                                            .text_right()
                                            .font_family(Theme::font_mono())
                                            .text_size(px(11.))
                                            .text_color(Theme::ink_muted())
                                            .child(file.formatted_modified()),
                                    ),
                            );
                        }
                        items
                    }),
                )
                .size_full()
                .track_scroll(&self.table_scroll),
            )
        };

        div()
            .flex_1()
            .size_full()
            .flex()
            .flex_col()
            .bg(Theme::paper())
            .child(toolbar)
            .child(header)
            .child(body)
    }

    fn sort_header(
        &self,
        label: &'static str,
        col: SortColumn,
        width: Option<f32>,
        align_right: bool,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let searching = !self.table_query.trim().is_empty();
        let active = !searching && self.table_sort == col;
        let arrow = if active {
            if self.table_sort_asc { "↑" } else { "↓" }
        } else {
            ""
        };
        let text = if arrow.is_empty() {
            label.to_string()
        } else if align_right {
            format!("{arrow} {label}")
        } else {
            format!("{label} {arrow}")
        };

        let sort_tooltip = match col {
            SortColumn::Name => "Sort files alphabetically by name",
            SortColumn::Folder => "Sort files by folder path",
            SortColumn::Links => "Sort files by outgoing [[wikilink]] count",
            SortColumn::Backlinks => "Sort files by incoming backlink count",
            SortColumn::Size => "Sort files by file size on disk",
            SortColumn::Modified => "Sort files by last modified date",
        };

        let mut el = div()
            .id(SharedString::from(format!("sort-{label}")))
            .flex()
            .items_center()
            .whitespace_nowrap()
            .overflow_hidden()
            .cursor_pointer()
            .text_color(if active { Theme::ink() } else { Theme::ink_muted() })
            .hover(|s| s.text_color(Theme::ink()))
            .paper_tooltip(sort_tooltip)
            .on_click(cx.listener(move |this, _, window, cx| {
                if this.table_sort == col {
                    this.table_sort_asc = !this.table_sort_asc;
                } else {
                    this.table_sort = col;
                    this.table_sort_asc = true;
                }
                window.focus(&this.focus_handle, cx);
                cx.notify();
            }));

        if let Some(w) = width {
            el = el.w(px(w)).flex_shrink_0();
        } else {
            el = el.flex_1().min_w(px(110.));
        }
        if align_right {
            el = el.justify_end();
        }
        el.child(text)
    }
}

fn checkbox_box(id: impl Into<gpui::ElementId>, checked: bool) -> gpui::Stateful<gpui::Div> {
    div()
        .id(id)
        .size(px(15.))
        .rounded(px(4.))
        .border_1()
        .border_color(if checked { Theme::ink() } else { Theme::rule() })
        .bg(if checked { Theme::ink() } else { Theme::paper() })
        .flex()
        .items_center()
        .justify_center()
        .cursor_pointer()
        .when(checked, |this| {
            this.child(icon(ICON_CHECK, 11.0, Theme::paper()))
        })
}
