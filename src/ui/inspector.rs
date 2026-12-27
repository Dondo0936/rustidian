use gpui::{Context, FontWeight, SharedString, div, prelude::*, px, rgb};

use crate::assets::{
    ICON_BROKEN_LINK, ICON_CHECK, ICON_EXTERNAL, ICON_FILE, ICON_FILE_TEXT, ICON_FIT,
    ICON_FOLDER_OPEN, ICON_LINK, ICON_PLUS, ICON_TAG, ICON_TRASH,
};
use crate::colors::{ColorSource, PICKER_SWATCHES, ResolvedColor, format_hex};
use crate::theme::Theme;
use crate::ui::app::{CreateKind, RustidianApp, Selection};
use crate::ui::primitives::{ButtonVariant, action_button, icon, section_heading};

impl RustidianApp {
    /// Right square paper sheet (`0px` corners, pure `#ffffff` background).
    /// Supports File sheets (with individual color picker), Folder sheets (with cascading
    /// branch color picker), Unresolved ghost sheets, and Vault Summary.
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
        let abs_open = file.abs_path.clone();
        let abs_reveal = file.abs_path.clone();
        let outgoing = file.outgoing_links.clone();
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
        let preview_lines = file.preview_lines.clone();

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
                            .child(div().pt(px(2.)).child(icon(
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
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_size(px(15.))
                                            .text_color(Theme::ink())
                                            .child(file.title.clone()),
                                    )
                                    .child(
                                        div()
                                            .font_family(Theme::font_mono())
                                            .text_size(px(11.))
                                            .text_color(Theme::ink_muted())
                                            .child(file.rel_path.clone()),
                                    ),
                            ),
                    )
                    // Metadata strip
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(12.))
                            .font_family(Theme::font_mono())
                            .text_size(px(11.))
                            .text_color(Theme::ink_muted())
                            .child(file.formatted_size())
                            .when(file.word_count > 0, |this| {
                                this.child(format!("{} words", file.word_count))
                            })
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
                                    "insp-open",
                                    "Open",
                                    Some(ICON_EXTERNAL),
                                    ButtonVariant::Secondary,
                                )
                                .on_click(cx.listener(move |_, _, _, cx| {
                                    cx.open_with_system(&abs_open);
                                })),
                            )
                            .child(
                                action_button(
                                    "insp-reveal",
                                    "Reveal",
                                    Some(ICON_FOLDER_OPEN),
                                    ButtonVariant::Secondary,
                                )
                                .on_click(cx.listener(move |_, _, _, cx| {
                                    cx.reveal_path(&abs_reveal);
                                })),
                            )
                            .child(
                                action_button(
                                    "insp-focus",
                                    "Graph",
                                    Some(ICON_FIT),
                                    ButtonVariant::Secondary,
                                )
                                .on_click(cx.listener(move |this, _, _, cx| {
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
                                .on_click(cx.listener(move |this, _, _, cx| {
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
                                                .on_click(cx.listener(move |this, _, _, cx| {
                                                    if this.tag_filter.as_deref()
                                                        == Some(t_click.as_str())
                                                    {
                                                        this.tag_filter = None;
                                                    } else {
                                                        this.tag_filter = Some(t_click.clone());
                                                    }
                                                    this.rebuild_graph(cx);
                                                }))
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
                                .children(outgoing.into_iter().enumerate().map(|(idx, link)| {
                                    if let Some(tid) = link.target_file {
                                        let label = link.alias.unwrap_or(link.target);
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
                                            .on_click(cx.listener(move |this, _, _, cx| {
                                                this.select_file(tid, cx);
                                            }))
                                            .child(icon(ICON_LINK, 14.0, Theme::ballpoint_blue()))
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
                                        let target_name = link.target.clone();
                                        let target_create = link.target.clone();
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
                                                    .flex()
                                                    .items_center()
                                                    .gap(px(6.))
                                                    .min_w_0()
                                                    .child(icon(
                                                        ICON_BROKEN_LINK,
                                                        14.0,
                                                        Theme::stamp_red(),
                                                    ))
                                                    .child(
                                                        div()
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
                                                .on_click(cx.listener(move |this, _, _, cx| {
                                                    this.materialize_unresolved_link(
                                                        &target_create,
                                                        cx,
                                                    );
                                                })),
                                            )
                                            .into_any_element()
                                    }
                                })),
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
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.select_file(bid, cx);
                                    }))
                                    .child(
                                        div()
                                            .min_w_0()
                                            .overflow_hidden()
                                            .whitespace_nowrap()
                                            .text_ellipsis()
                                            .text_color(Theme::ink())
                                            .child(title),
                                    )
                                    .child(
                                        div()
                                            .font_family(Theme::font_mono())
                                            .text_size(px(11.))
                                            .text_color(Theme::ink_muted())
                                            .child(rel),
                                    )
                            })),
                    )
                    // Square Paper Preview Card (`0px` corners)
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(6.))
                            .child(section_heading("Preview", None))
                            .child(
                                div()
                                    .w_full()
                                    .p(px(12.))
                                    .bg(Theme::paper())
                                    .border_1()
                                    .border_color(Theme::hairline())
                                    .flex()
                                    .flex_col()
                                    .gap(px(4.))
                                    .when(file.is_binary, |this| {
                                        this.child(
                                            div()
                                                .text_size(px(Theme::TEXT_SM))
                                                .text_color(Theme::ink_muted())
                                                .child(format!(
                                                    "Binary file ({}) — click Open to view with system app.",
                                                    file.formatted_size()
                                                )),
                                        )
                                    })
                                    .when(!file.is_binary && preview_lines.is_empty(), |this| {
                                        this.child(
                                            div()
                                                .text_size(px(Theme::TEXT_SM))
                                                .text_color(Theme::ink_muted())
                                                .child("Empty file."),
                                        )
                                    })
                                    .children(preview_lines.into_iter().map(|line| {
                                        let trimmed = line.trim();
                                        let is_heading = trimmed.starts_with('#');
                                        let is_fence = trimmed.starts_with("```");
                                        div()
                                            .text_size(px(if is_heading {
                                                Theme::TEXT_BODY
                                            } else if is_fence || !file.is_markdown {
                                                Theme::TEXT_SM
                                            } else {
                                                Theme::TEXT_UI
                                            }))
                                            .line_height(px(20.))
                                            .font_weight(if is_heading {
                                                FontWeight::SEMIBOLD
                                            } else {
                                                FontWeight::NORMAL
                                            })
                                            .when(!file.is_markdown || is_fence, |el| {
                                                el.font_family(Theme::font_mono())
                                            })
                                            .text_color(if is_fence {
                                                Theme::ink_muted()
                                            } else {
                                                Theme::ink()
                                            })
                                            .child(if line.is_empty() {
                                                " ".to_string()
                                            } else {
                                                line
                                            })
                                    })),
                            ),
                    ),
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
        let is_scoped = self.folder_filter.as_deref() == Some(folder.rel_path.as_str());
        let direct_files: Vec<(usize, String)> = self
            .vault
            .files
            .iter()
            .filter(|f| f.folder == folder.rel_path)
            .take(30)
            .map(|f| (f.id, f.name.clone()))
            .collect();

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
                            .child(icon(ICON_FOLDER_OPEN, 16.0, color.accent))
                            .child(
                                div()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_size(px(15.))
                                    .text_color(Theme::ink())
                                    .child(folder.name.clone()),
                            ),
                    )
                    .child(
                        div()
                            .font_family(Theme::font_mono())
                            .text_size(px(11.))
                            .text_color(Theme::ink_muted())
                            .child(format!(
                                "{}/ · {} files · depth {}",
                                folder.rel_path, folder.total_file_count, folder.depth
                            )),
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
                                .on_click(cx.listener(move |this, _, _, cx| {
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
                                .on_click(cx.listener(move |_, _, _, cx| {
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
                                        .child("Contains subfolders only."),
                                )
                            })
                            .children(direct_files.into_iter().map(|(fid, name)| {
                                let fcolor = self.colors.resolve_file(
                                    &self.vault,
                                    &self.vault.files[fid].rel_path,
                                    &self.vault.files[fid].folder,
                                );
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
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.select_file(fid, cx);
                                    }))
                                    .child(
                                        div()
                                            .size(px(7.))
                                            .bg(fcolor.tint)
                                            .border_1()
                                            .border_color(fcolor.accent),
                                    )
                                    .child(name)
                            })),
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
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(6.))
                            .child(
                                div()
                                    .size(px(10.))
                                    .bg(resolved.tint)
                                    .border_1()
                                    .border_color(resolved.accent),
                            )
                            .child(
                                div()
                                    .text_size(px(Theme::TEXT_SM))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(Theme::ink())
                                    .child(if is_folder { "Branch Color" } else { "File Color" }),
                            )
                            .child(
                                div()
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
                                .text_size(px(11.))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(Theme::ink_muted())
                                .cursor_pointer()
                                .hover(|s| s.text_color(Theme::ink()))
                                .on_click(cx.listener(move |this, _, _, cx| {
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
                            .on_click(cx.listener(move |this, _, _, cx| {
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
                            .text_color(Theme::stamp_red())
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_size(px(15.))
                            .child(icon(ICON_BROKEN_LINK, 16.0, Theme::stamp_red()))
                            .child(unresolved.display.clone()),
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
                                format!("Create {}.md", unresolved.display),
                                Some(ICON_PLUS),
                                ButtonVariant::Ink,
                            )
                            .on_click(cx.listener(move |this, _, _, cx| {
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
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.select_file(fid, cx);
                            }))
                            .child(icon(ICON_FILE_TEXT, 14.0, Theme::ink_muted()))
                            .child(rel)
                    })),
            )
            .into_any_element()
    }

    fn render_vault_summary_sheet(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let unresolved = self.vault.unresolved.clone();
        div()
            .size_full()
            .p(px(16.))
            .flex()
            .flex_col()
            .gap(px(14.))
            .child(
                div()
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_size(px(15.))
                    .text_color(Theme::ink())
                    .child(self.vault.name.clone()),
            )
            .child(
                div()
                    .font_family(Theme::font_mono())
                    .text_size(px(11.))
                    .text_color(Theme::ink_muted())
                    .child(self.vault.root.display().to_string()),
            )
            .child(
                div()
                    .grid()
                    .grid_cols(2)
                    .gap(px(8.))
                    .child(metric_card(
                        "Files",
                        self.vault.files.len().to_string(),
                        false,
                    ))
                    .child(metric_card(
                        "Folders",
                        self.vault.folders.len().to_string(),
                        false,
                    ))
                    .child(metric_card(
                        "Links",
                        self.vault.total_wikilinks().to_string(),
                        false,
                    ))
                    .child(metric_card(
                        "Unresolved",
                        self.vault.total_broken_links().to_string(),
                        self.vault.total_broken_links() > 0,
                    )),
            )
            .when(!unresolved.is_empty(), |this| {
                this.child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(6.))
                        .child(section_heading("Unresolved Notes", Some(unresolved.len())))
                        .children(unresolved.into_iter().take(6).enumerate().map(|(i, u)| {
                            let target = u.display.clone();
                            div()
                                .flex()
                                .items_center()
                                .justify_between()
                                .px(px(8.))
                                .h(px(30.))
                                .border_1()
                                .border_dashed()
                                .border_color(Theme::stamp_red())
                                .child(
                                    div()
                                        .text_color(Theme::stamp_red())
                                        .child(u.display.clone()),
                                )
                                .child(
                                    action_button(
                                        SharedString::from(format!("sum-create-{i}")),
                                        "Create",
                                        Some(ICON_PLUS),
                                        ButtonVariant::Dashed,
                                    )
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.materialize_unresolved_link(&target, cx);
                                    })),
                                )
                        })),
                )
            })
    }
}

fn metric_card(label: &'static str, value: String, red: bool) -> impl IntoElement {
    div()
        .p(px(10.))
        .bg(Theme::surface())
        .border_1()
        .border_color(if red { Theme::stamp_red() } else { Theme::hairline() })
        .when(red, |el| el.border_dashed())
        .flex()
        .flex_col()
        .gap(px(2.))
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
