use std::collections::{HashMap, HashSet};

use gpui::{AnyElement, Context, FontWeight, MouseButton, SharedString, div, prelude::*, px};

use crate::assets::{
    ICON_CHEVRON_DOWN, ICON_CHEVRON_RIGHT, ICON_CLOSE, ICON_FILE, ICON_FILE_TEXT, ICON_FIT,
    ICON_FOLDER, ICON_FOLDER_OPEN, ICON_TAG,
};
use crate::theme::Theme;
use crate::ui::app::{QuickFilter, RustidianApp, SIDEBAR_FOLDER_PAGE_STEP, Selection, ViewMode};
use crate::ui::primitives::{TooltipExt, filter_pill, icon, status_dot};
use crate::vault::search::fuzzy_score;

/// Max visual indent depth so deeply nested folders (`a/b/c/d/e/f/file.rs`) never clip names.
const MAX_INDENT_DEPTH: usize = 5;

impl RustidianApp {
    /// Bounded, hierarchical Explorer left rail inspired by `giay-ui`'s `hang-hoa` edge-case handling:
    /// - Sticky quick-filter input + one-click `Clear` when any filter is active.
    /// - Unified collapsible Folder + File tree (no duplicate flat file dump).
    /// - Large vaults default subfolders collapsed; crowded folders paginate at 20 files with `Show more`.
    /// - Clamped visual indentation for deeply nested directories.
    /// - Per-folder & per-file hierarchy color dots matching the Force Graph and Inspector.
    pub(crate) fn render_sidebar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let query = self.sidebar_query.trim();
        let filtering = !query.is_empty();
        let broken_total = self.vault.total_broken_links();
        let orphan_total = self.vault.orphan_count();

        // Group child folders and direct files by parent folder path
        let mut child_folders: HashMap<&str, Vec<usize>> = HashMap::new();
        for (idx, folder) in self.vault.folders.iter().enumerate() {
            child_folders
                .entry(folder.parent.as_str())
                .or_default()
                .push(idx);
        }

        let mut direct_files: HashMap<&str, Vec<usize>> = HashMap::new();
        let mut matching_folders: HashSet<String> = HashSet::new();

        for file in &self.vault.files {
            if let Some(tag) = &self.tag_filter {
                if !file.tags.iter().any(|t| t == tag) {
                    continue;
                }
            }
            match self.quick_filter {
                QuickFilter::All => {}
                QuickFilter::Markdown => {
                    if !file.is_markdown {
                        continue;
                    }
                }
                QuickFilter::BrokenLinks => {
                    if file.broken_link_count() == 0 {
                        continue;
                    }
                }
                QuickFilter::Orphans => {
                    if !file.is_orphan() {
                        continue;
                    }
                }
            }
            if filtering {
                let hay = format!("{} {} {}", file.name, file.title, file.rel_path);
                if fuzzy_score(&hay, query).is_none() {
                    continue;
                }
                // Auto-reveal every ancestor folder of matching files
                let mut cur = file.folder.as_str();
                while !cur.is_empty() {
                    matching_folders.insert(cur.to_string());
                    cur = match cur.rfind('/') {
                        Some(idx) => &cur[..idx],
                        None => "",
                    };
                }
            }
            direct_files
                .entry(file.folder.as_str())
                .or_default()
                .push(file.id);
        }

        if filtering {
            for folder in &self.vault.folders {
                if fuzzy_score(&folder.rel_path, query).is_some() {
                    let mut cur = folder.rel_path.as_str();
                    while !cur.is_empty() {
                        matching_folders.insert(cur.to_string());
                        cur = match cur.rfind('/') {
                            Some(idx) => &cur[..idx],
                            None => "",
                        };
                    }
                }
            }
        }

        // Build unified tree rows recursively (bounded by expanded state + per-folder page limits)
        let mut tree_rows: Vec<AnyElement> = Vec::new();
        self.push_folder_children(
            "",
            0,
            filtering,
            &child_folders,
            &direct_files,
            &matching_folders,
            &mut tree_rows,
            cx,
        );

        let has_folders = !self.vault.folders.is_empty();
        let any_expanded =
            !self.expanded_folders.is_empty() || (has_folders && self.root_files_expanded);
        let active_filter = self.has_active_filters();
        let tags: Vec<(String, usize)> = self
            .vault
            .tags
            .iter()
            .map(|(t, ids)| (t.clone(), ids.len()))
            .collect();

        div()
            .w(px(self.sidebar_width))
            .h_full()
            .flex_shrink_0()
            .flex()
            .flex_col()
            .bg(Theme::surface())
            // 1. Sticky filter input + smart filter pills (never scrolls away!)
            .child(
                div()
                    .flex_shrink_0()
                    .p(px(8.))
                    .border_b_1()
                    .border_color(Theme::hairline())
                    .flex()
                    .flex_col()
                    .gap(px(6.))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(4.))
                            .child(div().flex_1().min_w_0().child(self.sidebar_filter_input.clone()))
                            .when(!self.sidebar_query.is_empty(), |this| {
                                this.child(
                                    div()
                                        .id("sidebar-clear-q")
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .size(px(24.))
                                        .rounded(px(Theme::RADIUS_SM))
                                        .cursor_pointer()
                                        .hover(|s| s.bg(Theme::hover()))
                                        .paper_tooltip("Clear explorer filter text")
                                        .on_click(cx.listener(|this, _, window, cx| {
                                            this.sidebar_query.clear();
                                            this.sidebar_filter_input
                                                .update(cx, |inp, cx| inp.clear(window, cx));
                                            cx.notify();
                                        }))
                                        .child(icon(ICON_CLOSE, 13.0, Theme::ink_muted())),
                                )
                            }),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_wrap()
                            .items_center()
                            .gap(px(4.))
                            .child(
                                filter_pill(
                                    "side-qf-all",
                                    "All",
                                    self.quick_filter == QuickFilter::All,
                                    false,
                                )
                                .paper_tooltip("Show all files in explorer and table")
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.quick_filter = QuickFilter::All;
                                    window.focus(&this.focus_handle, cx);
                                    cx.notify();
                                })),
                            )
                            .when(broken_total > 0, |this| {
                                this.child(
                                    filter_pill(
                                        "side-qf-broken",
                                        format!("Broken ({broken_total})"),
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
                                        if this.quick_filter == QuickFilter::BrokenLinks
                                            && this.view_mode == ViewMode::Graph
                                        {
                                            this.view_mode = ViewMode::Split;
                                        }
                                        window.focus(&this.focus_handle, cx);
                                        cx.notify();
                                    })),
                                )
                            })
                            .child(
                                filter_pill(
                                    "side-qf-orphans",
                                    format!("Orphans ({orphan_total})"),
                                    self.quick_filter == QuickFilter::Orphans,
                                    false,
                                )
                                .paper_tooltip(if self.quick_filter == QuickFilter::Orphans {
                                    "Clear orphan filter"
                                } else {
                                    "Show only isolated files with no links or backlinks"
                                })
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.quick_filter =
                                        if this.quick_filter == QuickFilter::Orphans {
                                            QuickFilter::All
                                        } else {
                                            QuickFilter::Orphans
                                        };
                                    window.focus(&this.focus_handle, cx);
                                    cx.notify();
                                })),
                            ),
                    )
                    // Active filter summary strip with 1-click Clear (inspired by `hang-hoa` `Bỏ lọc`)
                    .when(active_filter, |this| {
                        this.child(
                            div()
                                .flex()
                                .items_center()
                                .justify_between()
                                .px(px(4.))
                                .pt(px(2.))
                                .text_size(px(11.))
                                .text_color(Theme::ink_muted())
                                .child(
                                    div()
                                        .min_w_0()
                                        .overflow_hidden()
                                        .whitespace_nowrap()
                                        .text_ellipsis()
                                        .child(self.active_filter_summary()),
                                )
                                .child(
                                    div()
                                        .id("sidebar-reset-filters")
                                        .flex_shrink_0()
                                        .pl(px(8.))
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_color(Theme::ink())
                                        .cursor_pointer()
                                        .hover(|s| s.text_color(Theme::ballpoint_blue()))
                                        .paper_tooltip(
                                            "Reset all active folder, #tag, quick, and search filters",
                                        )
                                        .on_click(cx.listener(|this, _, window, cx| {
                                            this.clear_all_filters(window, cx);
                                            window.focus(&this.focus_handle, cx);
                                        }))
                                        .child("Clear"),
                                ),
                        )
                    }),
            )
            // 2. Explorer Header with Collapse / Expand All
            .child(
                div()
                    .flex_shrink_0()
                    .flex()
                    .items_center()
                    .justify_between()
                    .h(px(28.))
                    .px(px(12.))
                    .text_size(px(11.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(Theme::ink_muted())
                    .child("EXPLORER")
                    .when(has_folders, |this| {
                        this.child(
                            div()
                                .id("sidebar-toggle-expand-all")
                                .cursor_pointer()
                                .font_weight(FontWeight::MEDIUM)
                                .hover(|s| s.text_color(Theme::ink()))
                                .paper_tooltip(if any_expanded {
                                    "Collapse all folders in explorer"
                                } else {
                                    "Expand top folder levels in explorer"
                                })
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    if any_expanded {
                                        this.expanded_folders.clear();
                                        this.root_files_expanded = false;
                                    } else {
                                        for f in &this.vault.folders {
                                            if f.depth <= 1 {
                                                this.expanded_folders.insert(f.rel_path.clone());
                                            }
                                        }
                                        this.root_files_expanded = true;
                                    }
                                    window.focus(&this.focus_handle, cx);
                                    cx.notify();
                                }))
                                .child(if any_expanded { "Collapse" } else { "Expand" }),
                        )
                    }),
            )
            // 3. Scrollable Unified Hierarchy Tree + Compact Collapsible Tags
            .child(
                div()
                    .id("sidebar-tree-scroll")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .px(px(6.))
                    .pb(px(12.))
                    .flex()
                    .flex_col()
                    .gap(px(1.))
                    .when(tree_rows.is_empty(), |this| {
                        this.child(
                            div()
                                .p(px(14.))
                                .text_size(px(Theme::TEXT_SM))
                                .text_color(Theme::ink_muted())
                                .child("No matching files or folders."),
                        )
                    })
                    .children(tree_rows)
                    // Compact collapsible Tags section at bottom of scroll
                    .when(!tags.is_empty(), |this| {
                        let expanded = self.tags_expanded;
                        this.child(
                            div()
                                .mt(px(10.))
                                .pt(px(8.))
                                .border_t_1()
                                .border_color(Theme::hairline())
                                .flex()
                                .flex_col()
                                .gap(px(6.))
                                .child(
                                    div()
                                        .id("sidebar-tags-toggle")
                                        .flex()
                                        .items_center()
                                        .justify_between()
                                        .h(px(26.))
                                        .px(px(6.))
                                        .rounded(px(Theme::RADIUS_SM))
                                        .cursor_pointer()
                                        .hover(|s| s.bg(Theme::hover()))
                                        .paper_tooltip(if expanded {
                                            "Collapse vault #tags"
                                        } else {
                                            "Expand vault #tags"
                                        })
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.tags_expanded = !this.tags_expanded;
                                            cx.notify();
                                        }))
                                        .child(
                                            div()
                                                .flex()
                                                .items_center()
                                                .gap(px(6.))
                                                .text_size(px(11.))
                                                .font_weight(FontWeight::SEMIBOLD)
                                                .text_color(Theme::ink_muted())
                                                .child(icon(
                                                    if expanded {
                                                        ICON_CHEVRON_DOWN
                                                    } else {
                                                        ICON_CHEVRON_RIGHT
                                                    },
                                                    12.0,
                                                    Theme::ink_muted(),
                                                ))
                                                .child("TAGS"),
                                        )
                                        .child(
                                            div()
                                                .font_family(Theme::font_mono())
                                                .text_size(px(11.))
                                                .text_color(Theme::ink_subtle())
                                                .child(tags.len().to_string()),
                                        ),
                                )
                                .when(expanded, |section| {
                                    section.child(
                                        div()
                                            .flex()
                                            .flex_wrap()
                                            .gap(px(4.))
                                            .px(px(6.))
                                            .children(tags.into_iter().map(|(tag, count)| {
                                                let active = self.tag_filter.as_deref()
                                                    == Some(tag.as_str());
                                                let tag_click = tag.clone();
                                                div()
                                                    .id(SharedString::from(format!(
                                                        "side-tag-{tag}"
                                                    )))
                                                    .flex()
                                                    .items_center()
                                                    .gap(px(4.))
                                                    .h(px(22.))
                                                    .px(px(7.))
                                                    .rounded(px(5.))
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
                                                    .text_size(px(11.))
                                                    .cursor_pointer()
                                                    .hover(move |s| {
                                                        if active {
                                                            s
                                                        } else {
                                                            s.bg(Theme::hover())
                                                        }
                                                    })
                                                    .paper_tooltip(if active {
                                                        format!("Clear #{tag} filter ({count} files)")
                                                    } else {
                                                        format!(
                                                            "Filter graph, table & explorer by #{tag} ({count})"
                                                        )
                                                    })
                                                    .on_click(cx.listener(move |this, _, window, cx| {
                                                        if this.tag_filter.as_deref()
                                                            == Some(tag_click.as_str())
                                                        {
                                                            this.tag_filter = None;
                                                        } else {
                                                            this.tag_filter =
                                                                Some(tag_click.clone());
                                                        }
                                                        window.focus(&this.focus_handle, cx);
                                                        this.rebuild_graph(cx);
                                                    }))
                                                    .child(icon(
                                                        ICON_TAG,
                                                        11.0,
                                                        if active {
                                                            Theme::paper()
                                                        } else {
                                                            Theme::ink_muted()
                                                        },
                                                    ))
                                                    .child(format!("{tag} {count}"))
                                            })),
                                    )
                                }),
                        )
                    }),
            )
            // 4. Quiet footer summary
            .child(
                div()
                    .flex_shrink_0()
                    .flex()
                    .items_center()
                    .justify_between()
                    .h(px(30.))
                    .px(px(12.))
                    .border_t_1()
                    .border_color(Theme::hairline())
                    .font_family(Theme::font_mono())
                    .text_size(px(11.))
                    .text_color(Theme::ink_muted())
                    .child(format!(
                        "{} folders · {} files",
                        self.vault.folders.len(),
                        self.vault.files.len()
                    ))
                    .child(crate::vault::format_bytes(self.vault.total_bytes)),
            )
    }

    #[allow(clippy::too_many_arguments)]
    fn push_folder_children(
        &self,
        parent: &str,
        depth: usize,
        filtering: bool,
        child_folders: &HashMap<&str, Vec<usize>>,
        direct_files: &HashMap<&str, Vec<usize>>,
        matching_folders: &HashSet<String>,
        out: &mut Vec<AnyElement>,
        cx: &mut Context<Self>,
    ) {
        let indent = (depth.min(MAX_INDENT_DEPTH) as f32) * 12.0;

        // 1. Subfolders first (alphabetical, bounded by expansion)
        if let Some(folder_indices) = child_folders.get(parent) {
            for &fidx in folder_indices {
                let folder = &self.vault.folders[fidx];
                if filtering && !matching_folders.contains(&folder.rel_path) {
                    continue;
                }
                if self.tag_filter.is_some() || self.quick_filter != QuickFilter::All {
                    if !self.folder_has_any_visible_file(
                        &folder.rel_path,
                        child_folders,
                        direct_files,
                    ) {
                        continue;
                    }
                }

                let is_expanded = filtering || self.expanded_folders.contains(&folder.rel_path);
                let is_scoped = self.folder_filter.as_deref() == Some(folder.rel_path.as_str());
                let is_selected = matches!(
                    &self.selection,
                    Selection::Folder(sel) if sel == &folder.rel_path
                );
                let color = self.colors.resolve_folder(&self.vault, &folder.rel_path);

                let rel_toggle = folder.rel_path.clone();
                let rel_scope = folder.rel_path.clone();
                let rel_select = folder.rel_path.clone();
                let tree_filtered =
                    filtering || self.tag_filter.is_some() || self.quick_filter != QuickFilter::All;
                let visible_count = if tree_filtered {
                    self.count_visible_files_in_folder(&folder.rel_path, child_folders, direct_files)
                } else {
                    folder.total_file_count
                };
                let broken_suffix = if folder.broken_link_count > 0 {
                    format!(
                        " · {} unresolved",
                        folder.broken_link_count
                    )
                } else {
                    String::new()
                };
                let folder_tooltip = if tree_filtered {
                    format!(
                        "{}/ ({visible_count} matching of {} total{broken_suffix}) — click to inspect",
                        folder.rel_path, folder.total_file_count
                    )
                } else {
                    format!(
                        "{}/ ({} {}{broken_suffix}) — click to toggle & inspect",
                        folder.rel_path,
                        folder.total_file_count,
                        if folder.total_file_count == 1 {
                            "file"
                        } else {
                            "files"
                        }
                    )
                };
                let scope_tooltip = if is_scoped {
                    format!("Clear graph & table scope for {}/", folder.rel_path)
                } else {
                    format!("Scope graph & table to {}/", folder.rel_path)
                };

                out.push(
                    div()
                        .id(SharedString::from(format!("tree-dir-{}", folder.rel_path)))
                        .flex()
                        .items_center()
                        .gap(px(5.))
                        .h(px(Theme::ROW_H))
                        .pl(px(4. + indent))
                        .pr(px(6.))
                        .rounded(px(Theme::RADIUS_SM))
                        .cursor_pointer()
                        .bg(if is_selected {
                            Theme::selected()
                        } else if is_scoped {
                            color.tint
                        } else {
                            gpui::rgba(0)
                        })
                        .hover(move |s| {
                            if is_selected || is_scoped {
                                s
                            } else {
                                s.bg(Theme::hover())
                            }
                        })
                        .paper_tooltip(folder_tooltip)
                        .on_click(cx.listener(move |this, _, window, cx| {
                            if !filtering && !this.expanded_folders.remove(&rel_toggle) {
                                this.expanded_folders.insert(rel_toggle.clone());
                            }
                            this.select_folder(rel_select.clone(), cx);
                            window.focus(&this.focus_handle, cx);
                        }))
                        // Chevron
                        .child(icon(
                            if is_expanded {
                                ICON_CHEVRON_DOWN
                            } else {
                                ICON_CHEVRON_RIGHT
                            },
                            12.0,
                            Theme::ink_muted(),
                        ))
                        // Hierarchy color bar (3px vertical pill matching Perplexity/Google branch hue)
                        .child(
                            div()
                                .w(px(3.))
                                .h(px(14.))
                                .rounded(px(1.5))
                                .flex_shrink_0()
                                .bg(color.accent),
                        )
                        // Folder icon tinted subtly by branch
                        .child(icon(
                            if is_expanded {
                                ICON_FOLDER_OPEN
                            } else {
                                ICON_FOLDER
                            },
                            15.0,
                            color.accent,
                        ))
                        // Folder name
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .overflow_hidden()
                                .whitespace_nowrap()
                                .text_ellipsis()
                                .font_weight(if is_selected || is_scoped {
                                    FontWeight::SEMIBOLD
                                } else {
                                    FontWeight::MEDIUM
                                })
                                .text_color(Theme::ink())
                                .child(folder.name.clone()),
                        )
                        .when(folder.broken_link_count > 0, |this| {
                            this.child(status_dot(Theme::stamp_red()))
                        })
                        // Quick scope-graph button on folder row
                        .child(
                            div()
                                .id(SharedString::from(format!(
                                    "tree-scope-{}",
                                    folder.rel_path
                                )))
                                .flex()
                                .items_center()
                                .justify_center()
                                .size(px(20.))
                                .rounded(px(4.))
                                .bg(if is_scoped {
                                    Theme::paper()
                                } else {
                                    gpui::rgba(0)
                                })
                                .hover(|s| s.bg(Theme::track()))
                                .block_mouse_except_scroll()
                                .paper_tooltip(scope_tooltip)
                                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    cx.stop_propagation();
                                    if this.folder_filter.as_deref() == Some(rel_scope.as_str()) {
                                        this.folder_filter = None;
                                    } else {
                                        this.folder_filter = Some(rel_scope.clone());
                                    }
                                    window.focus(&this.focus_handle, cx);
                                    this.rebuild_graph(cx);
                                }))
                                .child(icon(
                                    ICON_FIT,
                                    12.0,
                                    if is_scoped {
                                        color.accent
                                    } else {
                                        Theme::ink_subtle()
                                    },
                                )),
                        )
                        .child(
                            div()
                                .font_family(Theme::font_mono())
                                .text_size(px(11.))
                                .text_color(Theme::ink_muted())
                                .child(visible_count.to_string()),
                        )
                        .into_any_element(),
                );

                if is_expanded {
                    self.push_folder_children(
                        &folder.rel_path,
                        depth + 1,
                        filtering,
                        child_folders,
                        direct_files,
                        matching_folders,
                        out,
                        cx,
                    );
                }
            }
        }

        // 2. Direct files inside this folder (with STEP = 20 pagination so huge folders stay tidy!)
        if let Some(file_ids) = direct_files.get(parent) {
            // For vault root (`parent == ""`), when there are subfolders, make root files collapsible too
            let has_folders_at_root = parent.is_empty() && !self.vault.folders.is_empty();
            if has_folders_at_root && !filtering {
                let expanded = self.root_files_expanded;
                out.push(
                    div()
                        .id("tree-root-files-hdr")
                        .flex()
                        .items_center()
                        .justify_between()
                        .h(px(26.))
                        .mt(px(4.))
                        .px(px(6.))
                        .rounded(px(Theme::RADIUS_SM))
                        .cursor_pointer()
                        .hover(|s| s.bg(Theme::hover()))
                        .paper_tooltip(if expanded {
                            "Collapse vault root files"
                        } else {
                            "Expand vault root files"
                        })
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.root_files_expanded = !this.root_files_expanded;
                            cx.notify();
                        }))
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(5.))
                                .text_size(px(11.))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(Theme::ink_muted())
                                .child(icon(
                                    if expanded {
                                        ICON_CHEVRON_DOWN
                                    } else {
                                        ICON_CHEVRON_RIGHT
                                    },
                                    12.0,
                                    Theme::ink_muted(),
                                ))
                                .child("ROOT FILES"),
                        )
                        .child(
                            div()
                                .font_family(Theme::font_mono())
                                .text_size(px(11.))
                                .text_color(Theme::ink_subtle())
                                .child(file_ids.len().to_string()),
                        )
                        .into_any_element(),
                );
                if !expanded {
                    return;
                }
            }

            let limit = self
                .folder_file_limits
                .get(parent)
                .copied()
                .unwrap_or(SIDEBAR_FOLDER_PAGE_STEP);
            let shown_count = file_ids.len().min(limit);
            let file_indent = if has_folders_at_root { 12.0 } else { indent + 12.0 };

            for &fid in &file_ids[..shown_count] {
                let file = &self.vault.files[fid];
                let selected = matches!(self.selection, Selection::File(id) if id == fid);
                let broken = file.broken_link_count();
                let has_broken = broken > 0;
                let backlink_count = file.backlinks.len();
                let color = self
                    .colors
                    .resolve_file(&self.vault, &file.rel_path, &file.folder);
                let mut meta_parts = vec![file.formatted_size()];
                if has_broken {
                    meta_parts.push(format!("{broken} unresolved"));
                }
                if backlink_count > 0 {
                    meta_parts.push(format!(
                        "{backlink_count} {}",
                        if backlink_count == 1 {
                            "backlink"
                        } else {
                            "backlinks"
                        }
                    ));
                }
                let file_tooltip = format!("{} ({})", file.rel_path, meta_parts.join(" · "));

                out.push(
                    div()
                        .id(SharedString::from(format!("tree-file-{fid}")))
                        .flex()
                        .items_center()
                        .gap(px(6.))
                        .h(px(Theme::ROW_H))
                        .pl(px(4. + file_indent))
                        .pr(px(8.))
                        .rounded(px(Theme::RADIUS_SM))
                        .cursor_pointer()
                        .bg(if selected {
                            Theme::selected()
                        } else {
                            gpui::rgba(0)
                        })
                        .hover(move |s| if selected { s } else { s.bg(Theme::hover()) })
                        .paper_tooltip(file_tooltip)
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.select_file(fid, cx);
                            window.focus(&this.focus_handle, cx);
                        }))
                        // Crisp square paper color dot matching the node color in the graph
                        .child(
                            div()
                                .size(px(7.))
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
                            if selected {
                                Theme::ink()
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
                                .text_color(Theme::ink())
                                .font_weight(if selected {
                                    FontWeight::MEDIUM
                                } else {
                                    FontWeight::NORMAL
                                })
                                .child(file.name.clone()),
                        )
                        .when(has_broken, |this| {
                            this.child(status_dot(Theme::stamp_red()))
                        })
                        .when(backlink_count > 0, |this| {
                            this.child(
                                div()
                                    .font_family(Theme::font_mono())
                                    .text_size(px(11.))
                                    .text_color(Theme::ink_subtle())
                                    .child(backlink_count.to_string()),
                            )
                        })
                        .into_any_element(),
                );
            }

            // Progressive disclosure button (like `giay-ui` `hang-hoa`: `Xem thêm 20 món`)
            let remaining = file_ids.len().saturating_sub(shown_count);
            if remaining > 0 {
                let next_step = remaining.min(SIDEBAR_FOLDER_PAGE_STEP);
                let parent_key = parent.to_string();
                let next_limit = limit + SIDEBAR_FOLDER_PAGE_STEP;
                out.push(
                    div()
                        .id(SharedString::from(format!("tree-more-{parent}")))
                        .flex()
                        .items_center()
                        .h(px(26.))
                        .pl(px(16. + file_indent))
                        .pr(px(8.))
                        .rounded(px(Theme::RADIUS_SM))
                        .cursor_pointer()
                        .text_size(px(12.))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(Theme::ink_muted())
                        .hover(|s| s.bg(Theme::hover()).text_color(Theme::ink()))
                        .paper_tooltip(format!(
                            "Reveal {next_step} more files in this folder ({remaining} hidden)"
                        ))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.folder_file_limits.insert(parent_key.clone(), next_limit);
                            cx.notify();
                        }))
                        .child(format!("Show {next_step} more ({remaining} left)"))
                        .into_any_element(),
                );
            }
        }
    }

    fn folder_has_any_visible_file(
        &self,
        folder_rel: &str,
        child_folders: &HashMap<&str, Vec<usize>>,
        direct_files: &HashMap<&str, Vec<usize>>,
    ) -> bool {
        self.count_visible_files_in_folder(folder_rel, child_folders, direct_files) > 0
    }

    fn count_visible_files_in_folder(
        &self,
        folder_rel: &str,
        child_folders: &HashMap<&str, Vec<usize>>,
        direct_files: &HashMap<&str, Vec<usize>>,
    ) -> usize {
        let mut count = direct_files.get(folder_rel).map_or(0, Vec::len);
        if let Some(children) = child_folders.get(folder_rel) {
            for &cidx in children {
                let sub = &self.vault.folders[cidx].rel_path;
                count += self.count_visible_files_in_folder(sub, child_folders, direct_files);
            }
        }
        count
    }

    fn active_filter_summary(&self) -> String {
        let mut parts = Vec::new();
        if let Some(f) = &self.folder_filter {
            parts.push(format!("scope:{f}"));
        }
        if let Some(t) = &self.tag_filter {
            parts.push(format!("#{t}"));
        }
        match self.quick_filter {
            QuickFilter::All => {}
            QuickFilter::Markdown => parts.push("md".into()),
            QuickFilter::BrokenLinks => parts.push("broken".into()),
            QuickFilter::Orphans => parts.push("orphans".into()),
        }
        if !self.sidebar_query.trim().is_empty() {
            parts.push(format!("\"{}\"", self.sidebar_query.trim()));
        }
        if !self.table_query.trim().is_empty() {
            parts.push(format!("table:\"{}\"", self.table_query.trim()));
        }
        parts.join(" · ")
    }
}
