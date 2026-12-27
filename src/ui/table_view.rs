use std::ops::Range;

use gpui::{Context, FontWeight, SharedString, Window, div, prelude::*, px, uniform_list};

use crate::assets::{
    ICON_CHECK, ICON_EXTERNAL, ICON_FILE, ICON_FILE_TEXT, ICON_FOLDER_OPEN, ICON_TRASH,
};
use crate::theme::Theme;
use crate::ui::app::{QuickFilter, RustidianApp, Selection, SortColumn};
use crate::ui::primitives::{ButtonVariant, action_button, filter_pill, icon};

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
        let all_visible_selected =
            total_rows > 0 && filtered_ids.iter().all(|id| self.table_selected.contains(id));

        let filtered_for_list = filtered_ids.clone();
        let filtered_for_toggle_all = filtered_ids.clone();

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
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(Theme::ink())
                                .child(format!("{selected_count} selected")),
                        )
                        .child(
                            action_button("batch-clear", "Clear", None, ButtonVariant::Ghost)
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.table_selected.clear();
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
                            .on_click(cx.listener(|this, _, _, cx| {
                                if let Some(&first_id) = this.table_selected.iter().next() {
                                    if let Some(file) = this.vault.files.get(first_id) {
                                        cx.reveal_path(&file.abs_path);
                                    }
                                }
                            })),
                        )
                        .child(
                            action_button(
                                "batch-open",
                                "Open",
                                Some(ICON_EXTERNAL),
                                ButtonVariant::Secondary,
                            )
                            .on_click(cx.listener(|this, _, _, cx| {
                                for &fid in &this.table_selected {
                                    if let Some(file) = this.vault.files.get(fid) {
                                        cx.open_with_system(&file.abs_path);
                                    }
                                }
                            })),
                        )
                        .child(
                            action_button(
                                "batch-trash",
                                "Move to Trash",
                                Some(ICON_TRASH),
                                ButtonVariant::Danger,
                            )
                            .on_click(cx.listener(|this, _, _, cx| {
                                let ids: Vec<usize> = this.table_selected.iter().copied().collect();
                                this.trash_file_ids(&ids, cx);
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
                        .w(px(260.))
                        .flex_shrink_0()
                        .child(self.table_filter_input.clone()),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(4.))
                        .child(
                            filter_pill(
                                "tbl-f-all",
                                "All",
                                self.quick_filter == QuickFilter::All,
                                false,
                            )
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.quick_filter = QuickFilter::All;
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
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.quick_filter = QuickFilter::Markdown;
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
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.quick_filter = QuickFilter::BrokenLinks;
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
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.quick_filter = QuickFilter::Orphans;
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
            .flex()
            .items_center()
            .h(px(30.))
            .px(px(12.))
            .bg(Theme::surface())
            .border_b_1()
            .border_color(Theme::hairline())
            .text_size(px(Theme::TEXT_SM))
            .font_weight(FontWeight::MEDIUM)
            .text_color(Theme::ink_muted())
            .child(
                div()
                    .w(px(28.))
                    .flex_shrink_0()
                    .flex()
                    .items_center()
                    .child(
                        checkbox_box("tbl-check-all", all_visible_selected).on_click(cx.listener(
                            move |this, _, _, cx| {
                                if all_visible_selected {
                                    for id in &filtered_for_toggle_all {
                                        this.table_selected.remove(id);
                                    }
                                } else {
                                    for id in &filtered_for_toggle_all {
                                        this.table_selected.insert(*id);
                                    }
                                }
                                cx.notify();
                            },
                        )),
                    ),
            )
            .child(self.sort_header("Name", SortColumn::Name, None, false, cx))
            .child(self.sort_header("Folder", SortColumn::Folder, Some(150.0), false, cx))
            .child(self.sort_header("Links", SortColumn::Links, Some(72.0), true, cx))
            .child(self.sort_header("Back", SortColumn::Backlinks, Some(64.0), true, cx))
            .child(
                div()
                    .w(px(130.))
                    .flex_shrink_0()
                    .pl(px(12.))
                    .child("Tags"),
            )
            .child(self.sort_header("Size", SortColumn::Size, Some(76.0), true, cx))
            .child(self.sort_header("Modified", SortColumn::Modified, Some(128.0), true, cx));

        let body = if total_rows == 0 {
            div()
                .flex_1()
                .flex()
                .items_center()
                .justify_center()
                .text_color(Theme::ink_muted())
                .child("No files match the current filter.")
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

                            let row_bg = if is_active || is_checked {
                                Theme::selected()
                            } else {
                                Theme::paper()
                            };

                            items.push(
                                div()
                                    .id(SharedString::from(format!("tbl-row-{fid}")))
                                    .flex()
                                    .items_center()
                                    .h(px(Theme::ROW_H))
                                    .px(px(12.))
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
                                    .on_click(cx.listener(move |this, ev: &gpui::ClickEvent, _, cx| {
                                        this.select_file(fid, cx);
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
                                            .w(px(28.))
                                            .flex_shrink_0()
                                            .flex()
                                            .items_center()
                                            .child(
                                                checkbox_box(
                                                    SharedString::from(format!("tbl-chk-{fid}")),
                                                    is_checked,
                                                )
                                                .on_click(cx.listener(move |this, _, _, cx| {
                                                    cx.stop_propagation();
                                                    if !this.table_selected.remove(&fid) {
                                                        this.table_selected.insert(fid);
                                                    }
                                                    cx.notify();
                                                })),
                                            ),
                                    )
                                    // Name + square color swatch
                                    .child(
                                        div()
                                            .flex_1()
                                            .min_w(px(140.))
                                            .flex()
                                            .items_center()
                                            .gap(px(7.))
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
                                            .w(px(150.))
                                            .flex_shrink_0()
                                            .flex()
                                            .items_center()
                                            .overflow_hidden()
                                            .child(
                                                div()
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
                                                    .child(folder_label),
                                            ),
                                    )
                                    // Outgoing links
                                    .child(
                                        div()
                                            .w(px(72.))
                                            .flex_shrink_0()
                                            .flex()
                                            .justify_end()
                                            .gap(px(4.))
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
                                                        .text_color(Theme::stamp_red())
                                                        .font_weight(FontWeight::SEMIBOLD)
                                                        .child(format!("+{broken}!")),
                                                )
                                            }),
                                    )
                                    // Backlinks
                                    .child(
                                        div()
                                            .w(px(64.))
                                            .flex_shrink_0()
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
                                            .w(px(130.))
                                            .flex_shrink_0()
                                            .pl(px(12.))
                                            .overflow_hidden()
                                            .whitespace_nowrap()
                                            .text_ellipsis()
                                            .text_size(px(Theme::TEXT_SM))
                                            .text_color(Theme::ink_muted())
                                            .child(tags_str),
                                    )
                                    // Size
                                    .child(
                                        div()
                                            .w(px(76.))
                                            .flex_shrink_0()
                                            .text_right()
                                            .font_family(Theme::font_mono())
                                            .text_size(px(Theme::TEXT_SM))
                                            .text_color(Theme::ink_muted())
                                            .child(file.formatted_size()),
                                    )
                                    // Modified
                                    .child(
                                        div()
                                            .w(px(128.))
                                            .flex_shrink_0()
                                            .text_right()
                                            .font_family(Theme::font_mono())
                                            .text_size(px(Theme::TEXT_SM))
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
        let active = self.table_sort == col;
        let arrow = if active {
            if self.table_sort_asc { " ↑" } else { " ↓" }
        } else {
            ""
        };
        let text = if align_right && !arrow.is_empty() {
            format!("{arrow} {label}")
        } else {
            format!("{label}{arrow}")
        };

        let mut el = div()
            .id(SharedString::from(format!("sort-{label}")))
            .flex()
            .items_center()
            .cursor_pointer()
            .text_color(if active { Theme::ink() } else { Theme::ink_muted() })
            .hover(|s| s.text_color(Theme::ink()))
            .on_click(cx.listener(move |this, _, _, cx| {
                if this.table_sort == col {
                    this.table_sort_asc = !this.table_sort_asc;
                } else {
                    this.table_sort = col;
                    this.table_sort_asc = true;
                }
                cx.notify();
            }));

        if let Some(w) = width {
            el = el.w(px(w)).flex_shrink_0();
        } else {
            el = el.flex_1().min_w(px(140.));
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
