use gpui::{Context, FontWeight, SharedString, div, prelude::*, px};

use crate::assets::{
    ICON_ALERT, ICON_BROKEN_LINK, ICON_CHEVRON_DOWN, ICON_CHEVRON_RIGHT, ICON_FILE,
    ICON_FILE_TEXT, ICON_FOLDER, ICON_FOLDER_OPEN, ICON_TAG,
};
use crate::theme::Theme;
use crate::ui::app::{QuickFilter, RustidianApp, Selection, ViewMode};
use crate::ui::primitives::{icon, section_heading, status_dot};

impl RustidianApp {
    pub(crate) fn render_sidebar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let broken_total = self.vault.total_broken_links();
        let orphan_total = self.vault.orphan_count();

        // Build visible folders respecting collapsed parent folders
        let visible_folders: Vec<_> = self
            .vault
            .folders
            .iter()
            .filter(|folder| {
                if folder.parent.is_empty() {
                    return true;
                }
                // Hide if any ancestor is collapsed
                let mut cur = folder.parent.as_str();
                while !cur.is_empty() {
                    if self.collapsed_folders.contains(cur) {
                        return false;
                    }
                    cur = match cur.rfind('/') {
                        Some(idx) => &cur[..idx],
                        None => "",
                    };
                }
                true
            })
            .cloned()
            .collect();

        // Files in active folder (or vault root / all filtered)
        let scoped_files: Vec<_> = self
            .vault
            .files
            .iter()
            .filter(|f| {
                if let Some(folder) = &self.folder_filter {
                    let prefix = format!("{folder}/");
                    f.folder == *folder || f.folder.starts_with(&prefix)
                } else {
                    true
                }
            })
            .take(60)
            .cloned()
            .collect();

        let tags: Vec<(String, usize)> = self
            .vault
            .tags
            .iter()
            .map(|(t, files)| (t.clone(), files.len()))
            .collect();

        let all_active = self.folder_filter.is_none()
            && self.tag_filter.is_none()
            && self.quick_filter == QuickFilter::All;

        div()
            .w(px(self.sidebar_width))
            .h_full()
            .flex_shrink_0()
            .flex()
            .flex_col()
            .bg(Theme::surface())
            // Scrollable sidebar body
            .child(
                div()
                    .id("sidebar-scroll")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .px(px(8.))
                    .py(px(8.))
                    .flex()
                    .flex_col()
                    .gap(px(12.))
                    // 1. Quick Smart Views
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(2.))
                            .child(section_heading("Vault", None))
                            .child(
                                sidebar_row(
                                    "nav-all-files",
                                    ICON_FOLDER_OPEN,
                                    "All Files",
                                    Some(self.vault.files.len().to_string()),
                                    all_active,
                                    false,
                                    false,
                                )
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.folder_filter = None;
                                    this.tag_filter = None;
                                    this.quick_filter = QuickFilter::All;
                                    this.rebuild_graph(cx);
                                })),
                            )
                            .child(
                                sidebar_row(
                                    "nav-broken",
                                    ICON_BROKEN_LINK,
                                    "Unresolved Links",
                                    Some(broken_total.to_string()),
                                    self.quick_filter == QuickFilter::BrokenLinks,
                                    broken_total > 0,
                                    broken_total > 0,
                                )
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.quick_filter = if this.quick_filter == QuickFilter::BrokenLinks {
                                        QuickFilter::All
                                    } else {
                                        QuickFilter::BrokenLinks
                                    };
                                    if this.quick_filter == QuickFilter::BrokenLinks
                                        && this.view_mode == ViewMode::Graph
                                    {
                                        this.view_mode = ViewMode::Split;
                                    }
                                    cx.notify();
                                })),
                            )
                            .child(
                                sidebar_row(
                                    "nav-orphans",
                                    ICON_ALERT,
                                    "Orphan Files",
                                    Some(orphan_total.to_string()),
                                    self.quick_filter == QuickFilter::Orphans,
                                    false,
                                    false,
                                )
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.quick_filter = if this.quick_filter == QuickFilter::Orphans {
                                        QuickFilter::All
                                    } else {
                                        QuickFilter::Orphans
                                    };
                                    cx.notify();
                                })),
                            ),
                    )
                    // 2. Real Directory Tree
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(1.))
                            .child(section_heading("Folders", Some(self.vault.folders.len())))
                            .children(visible_folders.into_iter().map(|folder| {
                                let is_active = self.folder_filter.as_deref() == Some(folder.rel_path.as_str());
                                let is_collapsed = self.collapsed_folders.contains(&folder.rel_path);
                                let has_children = self
                                    .vault
                                    .folders
                                    .iter()
                                    .any(|f| f.parent == folder.rel_path);
                                let indent = (folder.depth as f32) * 14.0;
                                let rel_for_toggle = folder.rel_path.clone();
                                let rel_for_select = folder.rel_path.clone();

                                div()
                                    .id(SharedString::from(format!("folder-row-{}", folder.rel_path)))
                                    .flex()
                                    .items_center()
                                    .gap(px(4.))
                                    .h(px(Theme::ROW_H))
                                    .pl(px(6. + indent))
                                    .pr(px(8.))
                                    .rounded(px(Theme::RADIUS_SM))
                                    .cursor_pointer()
                                    .bg(if is_active { Theme::selected() } else { gpui::rgba(0) })
                                    .hover(|s| {
                                        if is_active {
                                            s
                                        } else {
                                            s.bg(Theme::hover())
                                        }
                                    })
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        if this.folder_filter.as_deref() == Some(rel_for_select.as_str()) {
                                            this.folder_filter = None;
                                        } else {
                                            this.folder_filter = Some(rel_for_select.clone());
                                        }
                                        this.rebuild_graph(cx);
                                    }))
                                    .child(
                                        div()
                                            .id(SharedString::from(format!(
                                                "folder-chev-{}",
                                                folder.rel_path
                                            )))
                                            .w(px(14.))
                                            .h(px(14.))
                                            .flex()
                                            .items_center()
                                            .justify_center()
                                            .when(has_children, |this| {
                                                this.on_click(cx.listener(move |this, _, _, cx| {
                                                    cx.stop_propagation();
                                                    if !this.collapsed_folders.remove(&rel_for_toggle) {
                                                        this.collapsed_folders.insert(rel_for_toggle.clone());
                                                    }
                                                    cx.notify();
                                                }))
                                                .child(icon(
                                                    if is_collapsed {
                                                        ICON_CHEVRON_RIGHT
                                                    } else {
                                                        ICON_CHEVRON_DOWN
                                                    },
                                                    12.0,
                                                    Theme::ink_muted(),
                                                ))
                                            }),
                                    )
                                    .child(icon(
                                        if is_active { ICON_FOLDER_OPEN } else { ICON_FOLDER },
                                        15.0,
                                        if is_active { Theme::ink() } else { Theme::ink_muted() },
                                    ))
                                    .child(
                                        div()
                                            .flex_1()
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
                                            .child(folder.name),
                                    )
                                    .when(folder.broken_link_count > 0, |this| {
                                        this.child(status_dot(Theme::stamp_red()))
                                    })
                                    .child(
                                        div()
                                            .font_family(Theme::font_mono())
                                            .text_size(px(11.))
                                            .text_color(Theme::ink_muted())
                                            .child(folder.total_file_count.to_string()),
                                    )
                            })),
                    )
                    // 3. Files in Active Scope
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(1.))
                            .child(section_heading(
                                if self.folder_filter.is_some() {
                                    "Files in Folder"
                                } else {
                                    "Files"
                                },
                                Some(scoped_files.len()),
                            ))
                            .children(scoped_files.into_iter().map(|file| {
                                let selected = matches!(self.selection, Selection::File(id) if id == file.id);
                                let has_broken = file.broken_link_count() > 0;
                                let fid = file.id;
                                sidebar_row(
                                    SharedString::from(format!("side-file-{}", file.id)),
                                    if file.is_markdown { ICON_FILE_TEXT } else { ICON_FILE },
                                    file.name.clone(),
                                    if file.backlinks.is_empty() {
                                        None
                                    } else {
                                        Some(file.backlinks.len().to_string())
                                    },
                                    selected,
                                    has_broken,
                                    false,
                                )
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.select_file(fid, cx);
                                }))
                            })),
                    )
                    // 4. Tags
                    .when(!tags.is_empty(), |this| {
                        this.child(
                            div()
                                .flex()
                                .flex_col()
                                .gap(px(1.))
                                .child(section_heading("Tags", Some(tags.len())))
                                .children(tags.into_iter().map(|(tag, count)| {
                                    let active = self.tag_filter.as_deref() == Some(tag.as_str());
                                    let tag_click = tag.clone();
                                    sidebar_row(
                                        SharedString::from(format!("side-tag-{tag}")),
                                        ICON_TAG,
                                        tag,
                                        Some(count.to_string()),
                                        active,
                                        false,
                                        false,
                                    )
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        if this.tag_filter.as_deref() == Some(tag_click.as_str()) {
                                            this.tag_filter = None;
                                        } else {
                                            this.tag_filter = Some(tag_click.clone());
                                        }
                                        this.rebuild_graph(cx);
                                    }))
                                })),
                        )
                    }),
            )
            // Quiet footer summary (1px top hairline)
            .child(
                div()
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
                    .child(format!("{} links", self.vault.total_wikilinks()))
                    .child(crate::vault::format_bytes(self.vault.total_bytes)),
            )
    }
}

fn sidebar_row(
    id: impl Into<gpui::ElementId>,
    icon_path: &'static str,
    label: impl Into<SharedString>,
    trailing: Option<String>,
    active: bool,
    red_dot: bool,
    red_text: bool,
) -> gpui::Stateful<gpui::Div> {
    let icon_color = if red_text {
        Theme::stamp_red()
    } else if active {
        Theme::ink()
    } else {
        Theme::ink_muted()
    };

    div()
        .id(id)
        .flex()
        .items_center()
        .gap(px(8.))
        .h(px(Theme::ROW_H))
        .px(px(8.))
        .rounded(px(Theme::RADIUS_SM))
        .cursor_pointer()
        .bg(if active { Theme::selected() } else { gpui::rgba(0) })
        .hover(move |s| if active { s } else { s.bg(Theme::hover()) })
        .child(icon(icon_path, 15.0, icon_color))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .overflow_hidden()
                .whitespace_nowrap()
                .text_ellipsis()
                .text_color(if red_text { Theme::stamp_red() } else { Theme::ink() })
                .font_weight(if active {
                    FontWeight::MEDIUM
                } else {
                    FontWeight::NORMAL
                })
                .child(label.into()),
        )
        .when(red_dot, |this| this.child(status_dot(Theme::stamp_red())))
        .when_some(trailing, |this, count| {
            this.child(
                div()
                    .font_family(Theme::font_mono())
                    .text_size(px(11.))
                    .text_color(if red_text {
                        Theme::stamp_red()
                    } else {
                        Theme::ink_muted()
                    })
                    .child(count),
            )
        })
}
