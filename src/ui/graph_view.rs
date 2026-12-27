use gpui::{
    BorderStyle, Bounds, Context, CursorStyle, MouseButton, MouseDownEvent, MouseMoveEvent,
    PathBuilder, PinchEvent, Pixels, ScrollDelta, ScrollEvent, TextAlign, TextRun, canvas, div,
    point, prelude::*, px, quad, rgb, rgba, size,
};

use crate::assets::{ICON_FIT, ICON_REFRESH};
use crate::colors::{ResolvedColor, with_alpha};
use crate::graph::{EdgeKind, NodeKind};
use crate::theme::Theme;
use crate::ui::app::{DragMode, RustidianApp, Selection};
use crate::ui::primitives::{filter_pill, tool_button};

impl RustidianApp {
    pub(crate) fn render_graph_view(&mut self, cx: &mut Context<Self>) -> impl IntoElement {
        let bounds_cell = self.graph_bounds.clone();
        let graph_snapshot = self.graph.clone();
        let hovered = self.hovered_node;

        let selected_node = match &self.selection {
            Selection::File(fid) => self.graph.node_for_file(*fid),
            Selection::Folder(folder_rel) => self.graph.nodes.iter().position(|n| {
                matches!(&n.kind, NodeKind::Folder { rel_path, .. } if rel_path == folder_rel)
            }),
            Selection::Unresolved(key) => self.graph.nodes.iter().position(|n| {
                matches!(&n.kind, NodeKind::Unresolved { key: k } if k == key)
            }),
            Selection::None => None,
        };

        // Pre-resolve every node's hierarchy/custom color once per frame
        let node_colors: Vec<Option<ResolvedColor>> = graph_snapshot
            .nodes
            .iter()
            .map(|node| match &node.kind {
                NodeKind::File { file_id, .. } => self
                    .vault
                    .files
                    .get(*file_id)
                    .map(|f| self.colors.resolve_file(&self.vault, &f.rel_path, &f.folder)),
                NodeKind::Folder { rel_path, .. } => {
                    Some(self.colors.resolve_folder(&self.vault, rel_path))
                }
                NodeKind::Tag { .. } | NodeKind::Unresolved { .. } => None,
            })
            .collect();

        let spotlight = hovered.or(selected_node);
        let options = self.graph.options;
        let zoom_pct = (self.graph.zoom * 100.0).round() as i32;
        let node_count = self.graph.nodes.len();
        let edge_count = self.graph.edges.len();
        let is_settling = !self.graph.is_settled();

        // Trigger auto-fit on the first frame once viewport bounds are known
        if self.needs_initial_fit {
            let b = self.graph_bounds.get();
            let w = f32::from(b.size.width);
            let h = f32::from(b.size.height);
            if w > 60.0 && h > 60.0 {
                self.graph.fit_to_viewport(w, h);
                self.needs_initial_fit = false;
            }
        }

        let cursor_style = match self.drag_mode {
            DragMode::PanGraph { .. } | DragMode::DragNode { .. } => CursorStyle::ClosedHand,
            _ if hovered.is_some() => CursorStyle::PointingHand,
            _ => CursorStyle::OpenHand,
        };

        // Square paper desk (`0px` radius — Giấy UI Rule #1)
        div()
            .id("force-graph-desk")
            .relative()
            .flex_1()
            .size_full()
            .overflow_hidden()
            .bg(Theme::paper())
            .cursor(cursor_style)
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, ev: &MouseDownEvent, window, cx| {
                    window.focus(&this.focus_handle, cx);
                    let bounds = this.graph_bounds.get();
                    let sx = f32::from(ev.position.x - bounds.origin.x);
                    let sy = f32::from(ev.position.y - bounds.origin.y);
                    let w = f32::from(bounds.size.width).max(1.0);
                    let h = f32::from(bounds.size.height).max(1.0);

                    if let Some(hit) = this.graph.hit_test(sx, sy, w, h) {
                        if ev.click_count >= 2 {
                            if let Some(node) = this.graph.nodes.get(hit).cloned() {
                                this.activate_graph_node(&node, true, cx);
                            }
                        } else {
                            this.drag_mode = DragMode::DragNode {
                                node_id: hit,
                                moved: false,
                            };
                        }
                    } else {
                        this.drag_mode = DragMode::PanGraph {
                            last_pos: ev.position,
                        };
                    }
                    cx.notify();
                }),
            )
            .on_mouse_move(cx.listener(|this, ev: &MouseMoveEvent, _, cx| {
                if !matches!(this.drag_mode, DragMode::None) {
                    return;
                }
                let bounds = this.graph_bounds.get();
                let sx = f32::from(ev.position.x - bounds.origin.x);
                let sy = f32::from(ev.position.y - bounds.origin.y);
                let w = f32::from(bounds.size.width).max(1.0);
                let h = f32::from(bounds.size.height).max(1.0);
                let hit = this.graph.hit_test(sx, sy, w, h);
                if hit != this.hovered_node {
                    this.hovered_node = hit;
                    cx.notify();
                }
            }))
            .on_scroll(cx.listener(|this, ev: &ScrollEvent, _, cx| {
                let bounds = this.graph_bounds.get();
                let sx = f32::from(ev.position.x - bounds.origin.x);
                let sy = f32::from(ev.position.y - bounds.origin.y);
                let w = f32::from(bounds.size.width).max(1.0);
                let h = f32::from(bounds.size.height).max(1.0);

                let dy = match ev.delta {
                    ScrollDelta::Lines(delta) => delta.y * 24.0,
                    ScrollDelta::Pixels(delta) => f32::from(delta.y),
                };
                let factor = (1.0 + dy * 0.0028).clamp(0.82, 1.22);
                this.graph.zoom_at(factor, sx, sy, w, h);
                cx.notify();
            }))
            .on_pinch(cx.listener(|this, ev: &PinchEvent, _, cx| {
                let bounds = this.graph_bounds.get();
                let sx = f32::from(ev.position.x - bounds.origin.x);
                let sy = f32::from(ev.position.y - bounds.origin.y);
                let w = f32::from(bounds.size.width).max(1.0);
                let h = f32::from(bounds.size.height).max(1.0);
                let factor = (1.0 + ev.delta).clamp(0.75, 1.35);
                this.graph.zoom_at(factor, sx, sy, w, h);
                cx.notify();
            }))
            .child(
                canvas(
                    move |bounds, _, _| {
                        bounds_cell.set(bounds);
                        bounds
                    },
                    move |bounds, _, window, cx| {
                        let w = f32::from(bounds.size.width);
                        let h = f32::from(bounds.size.height);
                        if w < 10.0 || h < 10.0 {
                            return;
                        }

                        // 1. Quiet architect dot grid in world space
                        let step_world = if graph_snapshot.zoom < 0.5 { 80.0 } else { 40.0 };
                        let (w_left, w_top) = graph_snapshot.screen_to_world(0.0, 0.0, w, h);
                        let (w_right, w_bottom) = graph_snapshot.screen_to_world(w, h, w, h);
                        let start_x = (w_left / step_world).floor() * step_world;
                        let start_y = (w_top / step_world).floor() * step_world;

                        let dot_color = rgba(0x00000014);
                        let mut gx = start_x;
                        let mut grid_dots = 0usize;
                        while gx <= w_right && grid_dots < 2200 {
                            let mut gy = start_y;
                            while gy <= w_bottom && grid_dots < 2200 {
                                let (sx, sy) = graph_snapshot.world_to_screen(gx, gy, w, h);
                                window.paint_quad(quad(
                                    Bounds::new(
                                        point(bounds.origin.x + px(sx), bounds.origin.y + px(sy)),
                                        size(px(1.5), px(1.5)),
                                    ),
                                    px(0.),
                                    dot_color,
                                    px(0.),
                                    gpui::transparent_black(),
                                    BorderStyle::Solid,
                                ));
                                gy += step_world;
                                grid_dots += 1;
                            }
                            gx += step_world;
                        }

                        // Precompute screen coordinates for all nodes
                        let screen_pts: Vec<(f32, f32)> = graph_snapshot
                            .nodes
                            .iter()
                            .map(|n| graph_snapshot.world_to_screen(n.x, n.y, w, h))
                            .collect();

                        // 2. Paint edges (tinted softly by hierarchy branch, solid vs dashed)
                        for edge in &graph_snapshot.edges {
                            let (sx1, sy1) = screen_pts[edge.source];
                            let (sx2, sy2) = screen_pts[edge.target];

                            if (sx1 < -60.0 && sx2 < -60.0)
                                || (sx1 > w + 60.0 && sx2 > w + 60.0)
                                || (sy1 < -60.0 && sy2 < -60.0)
                                || (sy1 > h + 60.0 && sy2 > h + 60.0)
                            {
                                continue;
                            }

                            let touches_spotlight = spotlight.is_some_and(|sp| {
                                edge.source == sp || edge.target == sp
                            });
                            let dimmed = spotlight.is_some() && !touches_spotlight;
                            let branch_color = node_colors[edge.target].or(node_colors[edge.source]);

                            let (stroke_w, color, dashed) = match edge.kind {
                                EdgeKind::FolderContains => {
                                    let c = if let Some(bc) = branch_color {
                                        if touches_spotlight {
                                            bc.accent
                                        } else if dimmed {
                                            with_alpha(bc.hex, 0x22)
                                        } else {
                                            bc.edge
                                        }
                                    } else if dimmed {
                                        rgb(0xeeeff2)
                                    } else {
                                        rgb(0xdde0e5)
                                    };
                                    (if touches_spotlight { 1.5 } else { 1.0 }, c, false)
                                }
                                EdgeKind::WikiLink => {
                                    let c = if touches_spotlight {
                                        branch_color
                                            .map(|bc| bc.accent)
                                            .unwrap_or_else(Theme::ballpoint_blue)
                                    } else if dimmed {
                                        rgb(0xe5e7eb)
                                    } else {
                                        rgb(0x6c7178)
                                    };
                                    (if touches_spotlight { 1.9 } else { 1.2 }, c, false)
                                }
                                EdgeKind::BrokenLink => (
                                    if touches_spotlight { 1.8 } else { 1.25 },
                                    if dimmed {
                                        rgba(0xb3122a40)
                                    } else {
                                        Theme::stamp_red()
                                    },
                                    true,
                                ),
                                EdgeKind::TagLink => (
                                    1.0,
                                    if touches_spotlight {
                                        Theme::ink_muted()
                                    } else if dimmed {
                                        rgb(0xeeeff2)
                                    } else {
                                        Theme::rule()
                                    },
                                    true,
                                ),
                            };

                            let p1 = point(bounds.origin.x + px(sx1), bounds.origin.y + px(sy1));
                            let p2 = point(bounds.origin.x + px(sx2), bounds.origin.y + px(sy2));

                            let mut builder = PathBuilder::stroke(px(stroke_w));
                            if dashed {
                                builder = builder.dash_array(&[px(5.0), px(3.0)]);
                            }
                            builder.move_to(p1);
                            builder.line_to(p2);
                            if let Ok(path) = builder.build() {
                                window.paint_path(path, color);
                            }
                        }

                        // 3. Paint nodes with Perplexity/Google tonal hierarchy colors
                        let font = window.text_style().font();
                        for (idx, node) in graph_snapshot.nodes.iter().enumerate() {
                            let (sx, sy) = screen_pts[idx];
                            if sx < -80.0 || sx > w + 80.0 || sy < -80.0 || sy > h + 80.0 {
                                continue;
                            }

                            let is_selected = selected_node == Some(idx);
                            let is_hovered = hovered == Some(idx);
                            let is_neighbor = spotlight
                                .is_some_and(|sp| graph_snapshot.are_neighbors(sp, idx));
                            let dimmed = spotlight.is_some() && !is_neighbor;
                            let resolved_color = node_colors[idx];

                            let r = (node.radius * graph_snapshot.zoom.clamp(0.6, 1.45)).max(4.5);
                            let cx_pt = bounds.origin.x + px(sx);
                            let cy_pt = bounds.origin.y + px(sy);

                            let node_bounds = Bounds::new(
                                point(cx_pt - px(r), cy_pt - px(r)),
                                size(px(r * 2.0), px(r * 2.0)),
                            );

                            // Soft branch aura for folder hubs & active selection ring
                            if is_selected || is_hovered {
                                let ring_pad = 4.0;
                                let ring_color = match node.kind {
                                    NodeKind::Unresolved { .. } => rgba(0xb3122a2a),
                                    _ => resolved_color
                                        .map(|c| with_alpha(c.hex, 0x30))
                                        .unwrap_or_else(|| rgba(0x2438c426)),
                                };
                                let ring_radius = match node.kind {
                                    NodeKind::Tag { .. } => px(r + ring_pad),
                                    NodeKind::Folder { .. } => px(5.0),
                                    _ => px(0.0), // Square paper stays square!
                                };
                                window.paint_quad(quad(
                                    Bounds::new(
                                        point(cx_pt - px(r + ring_pad), cy_pt - px(r + ring_pad)),
                                        size(px((r + ring_pad) * 2.0), px((r + ring_pad) * 2.0)),
                                    ),
                                    ring_radius,
                                    ring_color,
                                    px(0.),
                                    gpui::transparent_black(),
                                    BorderStyle::Solid,
                                ));
                            } else if matches!(node.kind, NodeKind::Folder { .. }) && !dimmed {
                                // Subtle ambient tonal halo on folder hubs
                                if let Some(c) = resolved_color {
                                    let halo_r = r + 5.5;
                                    window.paint_quad(quad(
                                        Bounds::new(
                                            point(cx_pt - px(halo_r), cy_pt - px(halo_r)),
                                            size(px(halo_r * 2.0), px(halo_r * 2.0)),
                                        ),
                                        px(6.0),
                                        c.halo,
                                        px(0.),
                                        gpui::transparent_black(),
                                        BorderStyle::Solid,
                                    ));
                                }
                            }

                            match &node.kind {
                                NodeKind::File { is_markdown, .. } => {
                                    let accent = resolved_color
                                        .map(|c| c.accent)
                                        .unwrap_or_else(Theme::ink);
                                    let tint = resolved_color
                                        .map(|c| c.tint)
                                        .unwrap_or_else(Theme::paper);

                                    // Crisp paper drop shadow offset
                                    if !dimmed {
                                        window.paint_quad(quad(
                                            Bounds::new(
                                                point(
                                                    cx_pt - px(r) + px(1.5),
                                                    cy_pt - px(r) + px(2.0),
                                                ),
                                                size(px(r * 2.0), px(r * 2.0)),
                                            ),
                                            px(0.),
                                            rgba(0x00000016),
                                            px(0.),
                                            gpui::transparent_black(),
                                            BorderStyle::Solid,
                                        ));
                                    }

                                    let fill_color = if dimmed {
                                        Theme::paper()
                                    } else if *is_markdown {
                                        tint
                                    } else {
                                        Theme::paper()
                                    };
                                    let border_color = if dimmed {
                                        resolved_color
                                            .map(|c| with_alpha(c.hex, 0x45))
                                            .unwrap_or_else(Theme::rule)
                                    } else {
                                        accent
                                    };
                                    let border_w = if is_selected || is_hovered { 2.2 } else { 1.6 };

                                    window.paint_quad(quad(
                                        node_bounds,
                                        px(0.), // Square paper (Giấy UI Rule #1)
                                        fill_color,
                                        px(border_w),
                                        border_color,
                                        BorderStyle::Solid,
                                    ));

                                    // Tiny inner corner dot on non-markdown files to distinguish from notes
                                    if !*is_markdown && !dimmed {
                                        let dot = (r * 0.36).max(2.0);
                                        window.paint_quad(quad(
                                            Bounds::new(
                                                point(cx_pt - px(dot), cy_pt - px(dot)),
                                                size(px(dot * 2.0), px(dot * 2.0)),
                                            ),
                                            px(0.),
                                            accent,
                                            px(0.),
                                            gpui::transparent_black(),
                                            BorderStyle::Solid,
                                        ));
                                    }

                                    // Stamp red dot on top-right corner when note has broken links
                                    if node.broken_count > 0 && !dimmed {
                                        window.paint_quad(quad(
                                            Bounds::new(
                                                point(cx_pt + px(r - 2.5), cy_pt - px(r + 2.5)),
                                                size(px(5.5), px(5.5)),
                                            ),
                                            px(3.0),
                                            Theme::stamp_red(),
                                            px(0.),
                                            gpui::transparent_black(),
                                            BorderStyle::Solid,
                                        ));
                                    }
                                }
                                NodeKind::Folder { .. } => {
                                    let accent = resolved_color
                                        .map(|c| c.accent)
                                        .unwrap_or_else(Theme::ink);
                                    let tint = resolved_color
                                        .map(|c| c.tint)
                                        .unwrap_or_else(Theme::track);
                                    window.paint_quad(quad(
                                        node_bounds,
                                        px(3.5),
                                        if dimmed { Theme::surface() } else { tint },
                                        px(if is_selected || is_hovered { 2.0 } else { 1.4 }),
                                        if dimmed {
                                            resolved_color
                                                .map(|c| with_alpha(c.hex, 0x45))
                                                .unwrap_or_else(Theme::rule)
                                        } else {
                                            accent
                                        },
                                        BorderStyle::Solid,
                                    ));
                                    // Inner solid square core tinted with branch accent
                                    let core = (r * 0.42).max(2.5);
                                    window.paint_quad(quad(
                                        Bounds::new(
                                            point(cx_pt - px(core), cy_pt - px(core)),
                                            size(px(core * 2.0), px(core * 2.0)),
                                        ),
                                        px(1.0),
                                        if dimmed { Theme::rule() } else { accent },
                                        px(0.),
                                        gpui::transparent_black(),
                                        BorderStyle::Solid,
                                    ));
                                }
                                NodeKind::Tag { .. } => {
                                    window.paint_quad(quad(
                                        node_bounds,
                                        px(r),
                                        if dimmed { Theme::surface() } else { Theme::track() },
                                        px(1.1),
                                        if is_selected || is_hovered {
                                            Theme::ballpoint_blue()
                                        } else if dimmed {
                                            rgb(0xe1e4e8)
                                        } else {
                                            Theme::ink_muted()
                                        },
                                        BorderStyle::Solid,
                                    ));
                                }
                                NodeKind::Unresolved { .. } => {
                                    window.paint_quad(quad(
                                        node_bounds,
                                        px(0.),
                                        if is_hovered || is_selected {
                                            Theme::stamp_red_bg()
                                        } else {
                                            Theme::paper()
                                        },
                                        px(1.5),
                                        if dimmed {
                                            rgba(0xb3122a55)
                                        } else {
                                            Theme::stamp_red()
                                        },
                                        BorderStyle::Dashed,
                                    ));
                                }
                            }

                            // 4. Crisp node labels (folders always legible; files shown on zoom/focus/small vaults)
                            let dense_graph = graph_snapshot.nodes.len() > 80;
                            let show_label = graph_snapshot.options.show_labels
                                && (is_selected
                                    || is_hovered
                                    || (spotlight.is_some() && is_neighbor)
                                    || matches!(node.kind, NodeKind::Folder { .. })
                                    || (!dense_graph && graph_snapshot.zoom >= 0.5)
                                    || (dense_graph && graph_snapshot.zoom >= 0.85)
                                    || node.degree >= 6);

                            if show_label {
                                let label_size: Pixels = px(if is_selected || is_hovered {
                                    12.0
                                } else if matches!(node.kind, NodeKind::Folder { .. }) {
                                    11.5
                                } else {
                                    11.0
                                });
                                let label_color = if is_selected {
                                    match node.kind {
                                        NodeKind::Unresolved { .. } => Theme::stamp_red(),
                                        _ => resolved_color
                                            .map(|c| c.accent)
                                            .unwrap_or_else(Theme::ballpoint_blue),
                                    }
                                } else if dimmed {
                                    rgb(0xb4b8bf)
                                } else {
                                    match node.kind {
                                        NodeKind::Unresolved { .. } => Theme::stamp_red(),
                                        NodeKind::Folder { .. } => resolved_color
                                            .map(|c| c.accent)
                                            .unwrap_or_else(Theme::ink),
                                        NodeKind::Tag { .. } => Theme::ink_muted(),
                                        NodeKind::File { .. } => Theme::ink(),
                                    }
                                };

                                let label_text: gpui::SharedString = node.label.clone().into();
                                let run = TextRun {
                                    len: label_text.len(),
                                    font: font.clone(),
                                    color: label_color.into(),
                                    background_color: None,
                                    underline: None,
                                    strikethrough: None,
                                };
                                let shaped = window
                                    .text_system()
                                    .shape_line(label_text, label_size, &[run], None);
                                let text_x = cx_pt - shaped.width * 0.5;
                                let text_y = cy_pt + px(r + 4.0);

                                if !dimmed {
                                    window.paint_quad(quad(
                                        Bounds::new(
                                            point(text_x - px(3.), text_y - px(1.)),
                                            size(shaped.width + px(6.), px(15.)),
                                        ),
                                        px(0.),
                                        rgba(0xffffffe4),
                                        px(0.),
                                        gpui::transparent_black(),
                                        BorderStyle::Solid,
                                    ));
                                }

                                let _ = shaped.paint(
                                    point(text_x, text_y),
                                    px(15.0),
                                    TextAlign::Left,
                                    None,
                                    window,
                                    cx,
                                );
                            }
                        }
                    },
                )
                .size_full(),
            )
            // Top-left floating filter pills
            .child(
                div()
                    .absolute()
                    .top(px(12.))
                    .left(px(12.))
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .p(px(4.))
                    .rounded(px(Theme::RADIUS_MENU))
                    .bg(Theme::paper())
                    .shadow(Theme::overlay_shadow())
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .child(
                        filter_pill("graph-opt-folders", "Folders", options.show_folders, false)
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.graph.options.show_folders = !this.graph.options.show_folders;
                                this.rebuild_graph(cx);
                            })),
                    )
                    .child(
                        filter_pill("graph-opt-tags", "#Tags", options.show_tags, false).on_click(
                            cx.listener(|this, _, _, cx| {
                                this.graph.options.show_tags = !this.graph.options.show_tags;
                                this.rebuild_graph(cx);
                            }),
                        ),
                    )
                    .child(
                        filter_pill(
                            "graph-opt-broken",
                            "Unresolved",
                            options.show_unresolved,
                            true,
                        )
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.graph.options.show_unresolved =
                                !this.graph.options.show_unresolved;
                            this.rebuild_graph(cx);
                        })),
                    )
                    .child(
                        filter_pill("graph-opt-orphans", "Orphans", options.show_orphans, false)
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.graph.options.show_orphans = !this.graph.options.show_orphans;
                                this.rebuild_graph(cx);
                            })),
                    )
                    .child(
                        filter_pill("graph-opt-labels", "Labels", options.show_labels, false)
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.graph.options.show_labels = !this.graph.options.show_labels;
                                cx.notify();
                            })),
                    ),
            )
            // Active scope chip
            .when(
                self.folder_filter.is_some() || self.tag_filter.is_some(),
                |this| {
                    let mut parts = Vec::new();
                    if let Some(f) = &self.folder_filter {
                        parts.push(format!("folder:{f}"));
                    }
                    if let Some(t) = &self.tag_filter {
                        parts.push(format!("#{t}"));
                    }
                    let text = parts.join("  ");
                    this.child(
                        div()
                            .id("graph-clear-scope")
                            .absolute()
                            .top(px(12.))
                            .right(px(12.))
                            .flex()
                            .items_center()
                            .gap(px(8.))
                            .h(px(30.))
                            .px(px(10.))
                            .rounded(px(Theme::RADIUS_CONTROL))
                            .bg(Theme::ink())
                            .text_color(Theme::paper())
                            .text_size(px(Theme::TEXT_SM))
                            .cursor_pointer()
                            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.folder_filter = None;
                                this.tag_filter = None;
                                this.rebuild_graph(cx);
                            }))
                            .child(text)
                            .child("×"),
                    )
                },
            )
            // Bottom-left quiet legend & graph stats
            .child(
                div()
                    .absolute()
                    .bottom(px(12.))
                    .left(px(12.))
                    .flex()
                    .items_center()
                    .gap(px(12.))
                    .h(px(28.))
                    .px(px(10.))
                    .rounded(px(Theme::RADIUS_CONTROL))
                    .bg(Theme::paper())
                    .border_1()
                    .border_color(Theme::hairline())
                    .text_size(px(11.))
                    .text_color(Theme::ink_muted())
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(5.))
                            .child(
                                div()
                                    .size(px(8.))
                                    .bg(rgb(0xe6f4f1))
                                    .border_1()
                                    .border_color(rgb(0x0f766e)),
                            )
                            .child("Hierarchy Color"),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(5.))
                            .child(
                                div()
                                    .size(px(8.))
                                    .bg(Theme::paper())
                                    .border_1()
                                    .border_dashed()
                                    .border_color(Theme::stamp_red()),
                            )
                            .text_color(Theme::stamp_red())
                            .child("Unresolved"),
                    )
                    .child(
                        div()
                            .font_family(Theme::font_mono())
                            .child(format!(
                                "{node_count} nodes · {edge_count} edges{}",
                                if is_settling { " · settling" } else { "" }
                            )),
                    ),
            )
            // Bottom-right physics & zoom controls
            .child(
                div()
                    .absolute()
                    .bottom(px(12.))
                    .right(px(12.))
                    .flex()
                    .items_center()
                    .gap(px(2.))
                    .p(px(3.))
                    .rounded(px(Theme::RADIUS_MENU))
                    .bg(Theme::paper())
                    .shadow(Theme::overlay_shadow())
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .child(
                        tool_button("graph-reheat", ICON_REFRESH, false).on_click(cx.listener(
                            |this, _, _, cx| {
                                for n in &mut this.graph.nodes {
                                    n.pinned = false;
                                }
                                this.graph.reheat(0.85);
                                cx.notify();
                            },
                        )),
                    )
                    .child(
                        tool_button("graph-fit", ICON_FIT, false).on_click(cx.listener(
                            |this, _, _, cx| {
                                this.fit_graph_now(cx);
                            },
                        )),
                    )
                    .child(div().w(px(1.)).h(px(16.)).mx(px(2.)).bg(Theme::hairline()))
                    .child(
                        div()
                            .id("graph-zoom-out")
                            .flex()
                            .items_center()
                            .justify_center()
                            .size(px(Theme::ROW_H))
                            .rounded(px(Theme::RADIUS_TOOL))
                            .cursor_pointer()
                            .text_color(Theme::ink_muted())
                            .hover(|s| s.bg(Theme::hover()).text_color(Theme::ink()))
                            .on_click(cx.listener(|this, _, _, cx| {
                                let b = this.graph_bounds.get();
                                this.graph.zoom_at(
                                    0.82,
                                    f32::from(b.size.width) * 0.5,
                                    f32::from(b.size.height) * 0.5,
                                    f32::from(b.size.width).max(1.0),
                                    f32::from(b.size.height).max(1.0),
                                );
                                cx.notify();
                            }))
                            .child("−"),
                    )
                    .child(
                        div()
                            .id("graph-zoom-reset")
                            .px(px(6.))
                            .font_family(Theme::font_mono())
                            .text_size(px(11.))
                            .text_color(Theme::ink_muted())
                            .cursor_pointer()
                            .hover(|s| s.text_color(Theme::ink()))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.graph.zoom = 1.0;
                                cx.notify();
                            }))
                            .child(format!("{zoom_pct}%")),
                    )
                    .child(
                        div()
                            .id("graph-zoom-in")
                            .flex()
                            .items_center()
                            .justify_center()
                            .size(px(Theme::ROW_H))
                            .rounded(px(Theme::RADIUS_TOOL))
                            .cursor_pointer()
                            .text_color(Theme::ink_muted())
                            .hover(|s| s.bg(Theme::hover()).text_color(Theme::ink()))
                            .on_click(cx.listener(|this, _, _, cx| {
                                let b = this.graph_bounds.get();
                                this.graph.zoom_at(
                                    1.22,
                                    f32::from(b.size.width) * 0.5,
                                    f32::from(b.size.height) * 0.5,
                                    f32::from(b.size.width).max(1.0),
                                    f32::from(b.size.height).max(1.0),
                                );
                                cx.notify();
                            }))
                            .child("+"),
                    ),
            )
    }
}
