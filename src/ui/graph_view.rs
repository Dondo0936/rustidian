use std::collections::HashSet;

use gpui::{
    BorderStyle, Bounds, Context, CursorStyle, FontWeight, MouseButton, MouseDownEvent,
    MouseMoveEvent, PathBuilder, PinchEvent, Pixels, Point, Rgba, ScrollDelta, ScrollEvent,
    SharedString, TextAlign, TextRun, canvas, div, point, prelude::*, px, quad, rgb, rgba, size,
};

use crate::assets::{ICON_FIT, ICON_REFRESH};
use crate::colors::{ResolvedColor, with_alpha};
use crate::graph::{EdgeKind, GraphOptions, NodeKind};
use crate::theme::Theme;
use crate::ui::app::{DragMode, RustidianApp, Selection};
use crate::ui::primitives::{ButtonVariant, TooltipExt, action_button, filter_pill, tool_button};

const MAX_UNFOCUSED_LABEL_CHARS: usize = 28;
const MAX_BREADCRUMB_SEGMENTS: usize = 5;
const MAX_CRUMB_FOLDER_CHARS: usize = 18;
const MAX_CRUMB_LEAF_CHARS: usize = 24;

fn truncate_graph_label(label: &str, max_chars: usize) -> String {
    if label.chars().count() <= max_chars {
        return label.to_string();
    }
    let keep = max_chars.saturating_sub(1);
    let mut out: String = label.chars().take(keep).collect();
    out.push('…');
    out
}

fn compact_count_label(count: usize) -> String {
    if count >= 10_000 {
        format!("{}k", count / 1000)
    } else if count >= 1_000 {
        format!("{:.1}k", count as f32 / 1000.0)
    } else {
        count.to_string()
    }
}

fn plural_unit(count: usize, singular: &str, plural: &str) -> String {
    if count == 1 {
        format!("1 {singular}")
    } else {
        format!("{count} {plural}")
    }
}

fn format_folder_count_badge(
    direct_folders: usize,
    direct_files: usize,
    subtree_files: usize,
) -> String {
    match (direct_folders, direct_files) {
        (0, 0) => "empty".to_string(),
        (f, 0) => {
            if subtree_files > 0 {
                format!(
                    "{} · {} total",
                    plural_unit(f, "folder", "folders"),
                    subtree_files
                )
            } else {
                plural_unit(f, "folder", "folders")
            }
        }
        (0, n) => plural_unit(n, "file", "files"),
        (f, n) => format!(
            "{} · {}",
            plural_unit(f, "folder", "folders"),
            plural_unit(n, "file", "files")
        ),
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum BreadcrumbToken {
    Node(usize),
    Ellipsis { skipped: usize },
}

/// Ensures an ancestor chain runs top-down (`[depth_0, ..., target]`) and contains no cycles/duplicates.
fn normalize_chain_top_down(chain: &[usize], target: usize) -> Vec<usize> {
    let reverse =
        chain.len() >= 2 && chain.first() == Some(&target) && chain.last() != Some(&target);
    let mut out = Vec::with_capacity(chain.len());
    let mut seen = HashSet::with_capacity(chain.len());
    if reverse {
        for &id in chain.iter().rev() {
            if seen.insert(id) {
                out.push(id);
            }
        }
    } else {
        for &id in chain {
            if seen.insert(id) {
                out.push(id);
            }
        }
    }
    if out.is_empty() {
        out.push(target);
    }
    out
}

/// Compacts deep ancestor chains (`> max_visible`) so 6+ level folder hierarchies never overflow
/// the floating breadcrumb bar:
/// - `max_visible >= 4`: `[root, Ellipsis, ..., parent, current]`
/// - `max_visible == 3`: `[Ellipsis, parent, current]`
/// - `max_visible <= 2`: `[Ellipsis, current]`
fn compact_breadcrumb_chain(chain: &[usize], max_visible: usize) -> Vec<BreadcrumbToken> {
    let cap = max_visible.max(2);
    if chain.len() <= cap {
        return chain.iter().copied().map(BreadcrumbToken::Node).collect();
    }
    if cap <= 3 {
        let tail_keep = cap - 1; // ellipsis + tail_keep == cap
        let tail_start = chain.len() - tail_keep;
        let mut tokens = Vec::with_capacity(cap);
        tokens.push(BreadcrumbToken::Ellipsis {
            skipped: tail_start,
        });
        for &id in &chain[tail_start..] {
            tokens.push(BreadcrumbToken::Node(id));
        }
        return tokens;
    }
    let tail_keep = cap - 2; // root + ellipsis + tail_keep == cap
    let tail_start = chain.len() - tail_keep;
    let skipped = tail_start - 1;
    let mut tokens = Vec::with_capacity(cap);
    tokens.push(BreadcrumbToken::Node(chain[0]));
    tokens.push(BreadcrumbToken::Ellipsis { skipped });
    for &id in &chain[tail_start..] {
        tokens.push(BreadcrumbToken::Node(id));
    }
    tokens
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct BreadcrumbLayout {
    top_y: f32,
    left_clear: f32,
    right_clear: f32,
    max_bar_w: f32,
}

const LEFT_PILLS_CLEAR_PX: f32 = 440.0;
const SCOPE_CHIP_MAX_W_PX: f32 = 200.0;
const RIGHT_SCOPE_CLEAR_PX: f32 = SCOPE_CHIP_MAX_W_PX + 24.0;

/// Computes non-overlapping placement for the top-center floating breadcrumb bar.
/// Drops cleanly to row 2 (`top = 52px`) when the canvas is narrower than the single-row budget
/// (e.g., standard 1440px window with sidebar + inspector open, or Split view).
fn compute_breadcrumb_layout(canvas_w: f32, has_scope_chip: bool) -> BreadcrumbLayout {
    let min_single_row_w = if has_scope_chip { 1180.0_f32 } else { 980.0_f32 };
    let compact_narrow = canvas_w > 10.0 && canvas_w < min_single_row_w;

    let (top_y, left_clear, right_clear) = if compact_narrow {
        (52.0_f32, 12.0_f32, 12.0_f32)
    } else if !has_scope_chip && canvas_w >= 1400.0 {
        (12.0_f32, LEFT_PILLS_CLEAR_PX, LEFT_PILLS_CLEAR_PX)
    } else if has_scope_chip {
        (12.0_f32, LEFT_PILLS_CLEAR_PX, RIGHT_SCOPE_CLEAR_PX)
    } else {
        (12.0_f32, LEFT_PILLS_CLEAR_PX, 12.0_f32)
    };

    let max_bar_w = if canvas_w > 10.0 {
        (canvas_w - left_clear - right_clear).clamp(220.0, 640.0)
    } else {
        560.0
    };

    BreadcrumbLayout {
        top_y,
        left_clear,
        right_clear,
        max_bar_w,
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum FittedBreadcrumbToken {
    Node {
        node_id: usize,
        display_label: String,
    },
    Ellipsis {
        skipped: usize,
    },
}

/// Conservative rendered-width estimate (px) for the floating breadcrumb pill including
/// padding, color dot, separators, segment labels, and optional mono count badge.
#[cfg(test)]
fn estimate_fitted_breadcrumb_px(tokens: &[FittedBreadcrumbToken], badge_chars: usize) -> f32 {
    let base_chrome = 26.0_f32;
    let badge_px = if badge_chars > 0 {
        24.0 + (badge_chars as f32) * 7.2
    } else {
        0.0
    };
    let sep_px = (tokens.len().saturating_sub(1) as f32) * 14.0;
    let items_px: f32 = tokens
        .iter()
        .map(|tok| match tok {
            FittedBreadcrumbToken::Ellipsis { .. } => 24.0,
            FittedBreadcrumbToken::Node { display_label, .. } => {
                16.0 + (display_label.chars().count() as f32) * 7.6
            }
        })
        .sum();
    base_chrome + badge_px + sep_px + items_px
}

/// Adapts both visible token count and per-segment character caps to `max_bar_w` and `badge_chars`
/// so deep 6+ level paths never right-clip the current node or folder count badge.
fn fit_breadcrumb_tokens(
    chain_items: &[(usize, &str)],
    max_bar_w: f32,
    badge_chars: usize,
) -> Vec<FittedBreadcrumbToken> {
    if chain_items.is_empty() {
        return Vec::new();
    }
    let ids: Vec<usize> = chain_items.iter().map(|&(id, _)| id).collect();
    let label_for = |nid: usize| -> &str {
        chain_items
            .iter()
            .rev()
            .find(|&&(id, _)| id == nid)
            .map(|&(_, label)| label)
            .unwrap_or("")
    };

    let base_chrome = 26.0_f32;
    let badge_px = if badge_chars > 0 {
        24.0 + (badge_chars as f32) * 7.2
    } else {
        0.0
    };

    let start_cap = if max_bar_w >= 470.0 {
        MAX_BREADCRUMB_SEGMENTS
    } else if max_bar_w >= 340.0 {
        4
    } else {
        3
    };

    let mut chosen_tokens = Vec::new();
    let mut chosen_char_budget = 0usize;

    for cap in (2..=start_cap).rev() {
        let tokens = compact_breadcrumb_chain(&ids, cap);
        let sep_px = (tokens.len().saturating_sub(1) as f32) * 14.0;
        let chrome_px: f32 = tokens
            .iter()
            .map(|tok| match tok {
                BreadcrumbToken::Ellipsis { .. } => 24.0,
                BreadcrumbToken::Node(_) => 16.0,
            })
            .sum();
        let avail_text_px = max_bar_w - base_chrome - badge_px - sep_px - chrome_px;
        let char_budget = (avail_text_px / 7.6).floor().max(0.0) as usize;

        let last_idx = tokens.len().saturating_sub(1);
        let needed_min: usize = tokens
            .iter()
            .enumerate()
            .filter_map(|(i, tok)| match tok {
                BreadcrumbToken::Node(nid) => {
                    let len = label_for(*nid).chars().count();
                    let min_readable = if i == last_idx { 10 } else { 6 };
                    Some(len.min(min_readable))
                }
                BreadcrumbToken::Ellipsis { .. } => None,
            })
            .sum();

        chosen_tokens = tokens;
        chosen_char_budget = char_budget;
        if char_budget >= needed_min || cap == 2 || ids.len() <= 2 {
            break;
        }
    }

    // Collect node positions inside chosen_tokens and allocate char budget via water-filling,
    // prioritizing the current (final) segment while ensuring total width stays <= max_bar_w.
    let last_token_idx = chosen_tokens.len().saturating_sub(1);
    let node_slots: Vec<(usize, usize, usize)> = chosen_tokens
        .iter()
        .enumerate()
        .filter_map(|(tok_idx, tok)| match tok {
            BreadcrumbToken::Node(nid) => {
                let raw_len = label_for(*nid).chars().count();
                let hard_cap = if tok_idx == last_token_idx {
                    MAX_CRUMB_LEAF_CHARS
                } else {
                    MAX_CRUMB_FOLDER_CHARS
                };
                Some((tok_idx, *nid, raw_len.min(hard_cap)))
            }
            BreadcrumbToken::Ellipsis { .. } => None,
        })
        .collect();

    let desired_total: usize = node_slots.iter().map(|&(_, _, d)| d).sum();
    let mut alloc: Vec<usize> = node_slots.iter().map(|&(_, _, d)| d).collect();

    if desired_total > chosen_char_budget && !alloc.is_empty() {
        let mut budget = chosen_char_budget.max(alloc.len() * 3);
        alloc.fill(0);

        // First guarantee minimum readable slice (favoring current node), then distribute remainder
        for (slot_idx, &(tok_idx, _, desired)) in node_slots.iter().enumerate() {
            let floor_need = if tok_idx == last_token_idx { 6 } else { 3 };
            let take = desired.min(floor_need).min(budget);
            alloc[slot_idx] = take;
            budget = budget.saturating_sub(take);
        }

        while budget > 0 {
            let mut progressed = false;
            // Give the final (current) segment 2 steps per round vs 1 for ancestors
            for (slot_idx, &(tok_idx, _, desired)) in node_slots.iter().enumerate().rev() {
                if budget == 0 {
                    break;
                }
                let step = if tok_idx == last_token_idx { 2 } else { 1 };
                let room = desired.saturating_sub(alloc[slot_idx]);
                if room > 0 {
                    let add = room.min(step).min(budget);
                    alloc[slot_idx] += add;
                    budget -= add;
                    progressed = true;
                }
            }
            if !progressed {
                break;
            }
        }
    }

    let mut slot_cursor = 0usize;
    chosen_tokens
        .into_iter()
        .map(|tok| match tok {
            BreadcrumbToken::Ellipsis { skipped } => FittedBreadcrumbToken::Ellipsis { skipped },
            BreadcrumbToken::Node(nid) => {
                let cap = alloc
                    .get(slot_cursor)
                    .copied()
                    .unwrap_or(MAX_CRUMB_LEAF_CHARS)
                    .max(2);
                slot_cursor += 1;
                FittedBreadcrumbToken::Node {
                    node_id: nid,
                    display_label: truncate_graph_label(label_for(nid), cap),
                }
            }
        })
        .collect()
}

/// Tail-truncates deep folder paths (e.g. `src/pages/coder/sub3/sub4/sub5` -> `…/sub4/sub5`)
/// so scoped folder chips preserve the deepest folder name without overflowing their width budget.
fn truncate_scope_path(path: &str, max_chars: usize) -> String {
    if path.chars().count() <= max_chars {
        return path.to_string();
    }
    let segments: Vec<&str> = path.split('/').filter(|s| !s.is_empty()).collect();
    if let Some(&last) = segments.last() {
        let prefix = "…/";
        let avail = max_chars.saturating_sub(prefix.chars().count());
        if last.chars().count() <= avail {
            let mut kept = vec![last];
            let mut used = last.chars().count();
            for &seg in segments[..segments.len() - 1].iter().rev() {
                let add = seg.chars().count() + 1;
                if used + add <= avail {
                    kept.push(seg);
                    used += add;
                } else {
                    break;
                }
            }
            kept.reverse();
            return format!("{prefix}{}", kept.join("/"));
        }
        return format!("{prefix}{}", truncate_graph_label(last, avail.max(2)));
    }
    truncate_graph_label(path, max_chars)
}

/// Formats the top-right scope chip label cleanly within its `200px` max width while preserving
/// the full untruncated folder path and `#tag` in the 1.5s tooltip.
fn format_scope_chip_label(
    folder_filter: Option<&str>,
    tag_filter: Option<&str>,
) -> (String, String) {
    let both = folder_filter.is_some() && tag_filter.is_some();
    let mut display_parts = Vec::new();
    let mut full_parts = Vec::new();

    if let Some(f) = folder_filter {
        let max_path_chars = if both { 8 } else { 15 };
        display_parts.push(format!("folder:{}", truncate_scope_path(f, max_path_chars)));
        full_parts.push(format!("folder:{f}"));
    }
    if let Some(t) = tag_filter {
        let max_tag_chars = if both { 7 } else { 18 };
        display_parts.push(format!("#{}", truncate_graph_label(t, max_tag_chars)));
        full_parts.push(format!("#{t}"));
    }

    let display = display_parts.join(" ");
    let full = full_parts.join(" · ");
    let tooltip = if full.is_empty() {
        "Click to clear active folder or #tag scope".to_string()
    } else {
        format!("Scope: {full} — click to clear")
    };
    (display, tooltip)
}

#[inline]
fn node_screen_radius(base_radius: f32, zoom: f32) -> f32 {
    (base_radius * zoom.clamp(0.6, 1.45)).max(4.5)
}

#[inline]
fn folder_branch_stroke_width(depth: usize, highlighted: bool) -> f32 {
    if highlighted {
        2.8
    } else {
        match depth {
            0 => 2.4,
            1 => 1.7,
            _ => 1.2,
        }
    }
}

#[inline]
fn folder_face_border_width(depth: usize, emphasized: bool) -> f32 {
    let base: f32 = match depth {
        0 => 2.2,
        1 => 1.7,
        _ => 1.3,
    };
    if emphasized {
        (base + 0.4).min(2.6)
    } else {
        base
    }
}

#[inline]
fn folder_tab_geometry(r: f32) -> (f32, f32) {
    let tab_w = (r * 0.95).max(8.0).min(r * 1.85);
    let tab_h = (r * 0.34).clamp(3.0, 6.0);
    (tab_w, tab_h)
}

#[inline]
fn folder_stack_extra(subtree_count: usize) -> f32 {
    if subtree_count >= 25 {
        4.0
    } else if subtree_count >= 5 {
        2.5
    } else {
        0.0
    }
}

enum BreadcrumbSegment {
    Folder {
        label: String,
        rel_path: String,
        is_current: bool,
        accent: Rgba,
    },
    Leaf {
        label: String,
        full_tooltip: String,
        is_unresolved: bool,
    },
    Ellipsis {
        skipped: usize,
        full_path: String,
    },
}

struct BreadcrumbModel {
    dot_color: Rgba,
    segments: Vec<BreadcrumbSegment>,
    count_badge: Option<(String, String)>,
}

impl RustidianApp {
    pub(crate) fn render_graph_view(&mut self, cx: &mut Context<Self>) -> impl IntoElement {
        let bounds_cell = self.graph_bounds.clone();
        let graph_snapshot = self.graph.clone();
        let hovered = self
            .hovered_node
            .filter(|&idx| idx < graph_snapshot.nodes.len());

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

        let options = self.graph.options;
        let zoom_pct = (self.graph.zoom * 100.0).round() as i32;
        let node_count = self.graph.nodes.len();
        let edge_count = self.graph.edges.len();
        let is_settling = !self.graph.is_settled();
        let has_scope_chip = self.folder_filter.is_some() || self.tag_filter.is_some();
        let canvas_w = f32::from(self.graph_bounds.get().size.width);
        let crumb_layout = compute_breadcrumb_layout(canvas_w, has_scope_chip);

        let spotlight = hovered.or(selected_node);
        let spotlight_chain: Vec<usize> = spotlight
            .map(|sp| graph_snapshot.ancestor_chain(sp))
            .unwrap_or_default();
        let spotlight_children: Vec<usize> = spotlight
            .map(|sp| graph_snapshot.immediate_children(sp))
            .unwrap_or_default();

        // Build live interactive breadcrumb bar model for the hovered or selected node,
        // fitted cleanly to `crumb_layout.max_bar_w` so current node & badge never clip.
        let breadcrumb: Option<BreadcrumbModel> = spotlight.and_then(|sp| {
            let target_node = graph_snapshot.nodes.get(sp)?;
            let ordered_chain = normalize_chain_top_down(&spotlight_chain, sp);
            let chain_items: Vec<(usize, &str)> = ordered_chain
                .iter()
                .filter_map(|&id| {
                    graph_snapshot
                        .nodes
                        .get(id)
                        .map(|n| (id, n.label.as_str()))
                })
                .collect();
            let full_path_display = chain_items
                .iter()
                .map(|&(_, lbl)| lbl)
                .collect::<Vec<_>>()
                .join(" / ");

            let dot_color = match &target_node.kind {
                NodeKind::Unresolved { .. } => Theme::stamp_red(),
                NodeKind::Tag { .. } => Theme::ink_muted(),
                _ => node_colors
                    .get(sp)
                    .and_then(|c| *c)
                    .map(|c| c.accent)
                    .unwrap_or_else(Theme::ink),
            };

            let count_badge = match &target_node.kind {
                NodeKind::Folder { .. } => Some((
                    format_folder_count_badge(
                        target_node.direct_child_folders,
                        target_node.direct_child_files,
                        target_node.subtree_count,
                    ),
                    format!(
                        "{} total indexed {} in this folder subtree",
                        target_node.subtree_count,
                        if target_node.subtree_count == 1 {
                            "file"
                        } else {
                            "files"
                        }
                    ),
                )),
                NodeKind::Tag { .. } => Some((
                    target_node.subtitle.clone(),
                    "Indexed notes carrying this #tag".to_string(),
                )),
                NodeKind::Unresolved { .. } => Some((
                    "unresolved".to_string(),
                    "Ghost [[wikilink]] not yet on disk — double-click node to create".to_string(),
                )),
                NodeKind::File { .. } => None,
            };
            let badge_chars = count_badge
                .as_ref()
                .map(|(txt, _)| txt.chars().count())
                .unwrap_or(0);

            let fitted_tokens =
                fit_breadcrumb_tokens(&chain_items, crumb_layout.max_bar_w, badge_chars);
            let mut segments = Vec::with_capacity(fitted_tokens.len());
            for token in fitted_tokens {
                match token {
                    FittedBreadcrumbToken::Ellipsis { skipped } => {
                        segments.push(BreadcrumbSegment::Ellipsis {
                            skipped,
                            full_path: full_path_display.clone(),
                        });
                    }
                    FittedBreadcrumbToken::Node {
                        node_id: nid,
                        display_label,
                    } => {
                        let Some(node) = graph_snapshot.nodes.get(nid) else {
                            continue;
                        };
                        let is_current = nid == sp;
                        let accent = node_colors
                            .get(nid)
                            .and_then(|c| *c)
                            .map(|c| c.accent)
                            .unwrap_or_else(Theme::ink);
                        match &node.kind {
                            NodeKind::Folder { rel_path, .. } => {
                                segments.push(BreadcrumbSegment::Folder {
                                    label: display_label,
                                    rel_path: rel_path.clone(),
                                    is_current,
                                    accent,
                                });
                            }
                            NodeKind::File { .. } => {
                                segments.push(BreadcrumbSegment::Leaf {
                                    label: display_label,
                                    full_tooltip: node.subtitle.clone(),
                                    is_unresolved: false,
                                });
                            }
                            NodeKind::Tag { .. } => {
                                segments.push(BreadcrumbSegment::Leaf {
                                    label: display_label,
                                    full_tooltip: format!("{} ({})", node.label, node.subtitle),
                                    is_unresolved: false,
                                });
                            }
                            NodeKind::Unresolved { .. } => {
                                segments.push(BreadcrumbSegment::Leaf {
                                    label: display_label,
                                    full_tooltip: node.subtitle.clone(),
                                    is_unresolved: true,
                                });
                            }
                        }
                    }
                }
            }

            if segments.is_empty() {
                None
            } else {
                Some(BreadcrumbModel {
                    dot_color,
                    segments,
                    count_badge,
                })
            }
        });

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
            .on_hover(cx.listener(|this, hovered: &bool, _, cx| {
                if !hovered && this.hovered_node.is_some() {
                    this.hovered_node = None;
                    cx.notify();
                }
            }))
            .on_mouse_move(cx.listener(|this, ev: &MouseMoveEvent, _, cx| {
                if !matches!(this.drag_mode, DragMode::None) {
                    return;
                }
                let bounds = this.graph_bounds.get();
                let sx = f32::from(ev.position.x - bounds.origin.x);
                let sy = f32::from(ev.position.y - bounds.origin.y);
                let w = f32::from(bounds.size.width).max(1.0);
                let h = f32::from(bounds.size.height).max(1.0);
                let hit = if sx >= 0.0 && sy >= 0.0 && sx <= w && sy <= h {
                    this.graph.hit_test(sx, sy, w, h)
                } else {
                    None
                };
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

                        // Pre-build font variants for graduated hierarchy typography
                        let font_normal = window.text_style().font();
                        let mut font_medium = font_normal.clone();
                        font_medium.weight = FontWeight::MEDIUM;
                        let mut font_semibold = font_normal.clone();
                        font_semibold.weight = FontWeight::SEMIBOLD;
                        let mut font_mono = font_normal.clone();
                        font_mono.family = Theme::font_mono().into();
                        font_mono.weight = FontWeight::SEMIBOLD;

                        let chain_set: HashSet<usize> = spotlight_chain.iter().copied().collect();
                        let direct_children_set: HashSet<usize> =
                            spotlight_children.iter().copied().collect();

                        // 1. Quiet architect dot grid in world space (dynamically scaled so dots never cut off)
                        let mut step_world = 40.0_f32;
                        let safe_zoom = graph_snapshot.zoom.max(0.05);
                        while step_world * safe_zoom < 28.0
                            || ((w / (step_world * safe_zoom)) * (h / (step_world * safe_zoom)))
                                > 2200.0
                        {
                            step_world *= 2.0;
                        }
                        let (w_left, w_top) = graph_snapshot.screen_to_world(0.0, 0.0, w, h);
                        let (w_right, w_bottom) = graph_snapshot.screen_to_world(w, h, w, h);
                        let start_x = (w_left / step_world).floor() * step_world;
                        let start_y = (w_top / step_world).floor() * step_world;

                        let dot_color = rgba(0x00000014);
                        let mut gx = start_x;
                        let mut grid_dots = 0usize;
                        while gx <= w_right && grid_dots < 3200 {
                            let mut gy = start_y;
                            while gy <= w_bottom && grid_dots < 3200 {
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

                        // 2. Paper Desk Territories (`Zones` — painted right over dot grid, before edges & nodes)
                        if graph_snapshot.options.show_zones && !graph_snapshot.nodes.is_empty() {
                            let territories = graph_snapshot.compute_branch_territories();
                            let mut folio_labels: Vec<(f32, f32, String, u32, bool, bool)> =
                                Vec::with_capacity(territories.len());

                            for territory in &territories {
                                if territory.hull.len() < 3
                                    || !territory
                                        .hull
                                        .iter()
                                        .all(|(x, y)| x.is_finite() && y.is_finite())
                                {
                                    continue;
                                }

                                let branch_hex = node_colors
                                    .get(territory.folder_node_id)
                                    .and_then(|c| *c)
                                    .map(|c| c.hex)
                                    .unwrap_or(Theme::INK_MUTED);

                                let territory_is_active = spotlight.is_some_and(|sp| {
                                    sp == territory.folder_node_id
                                        || graph_snapshot
                                            .nodes
                                            .get(sp)
                                            .and_then(|n| n.top_branch_node)
                                            == Some(territory.folder_node_id)
                                        || chain_set.contains(&territory.folder_node_id)
                                });
                                let territory_dimmed = spotlight.is_some() && !territory_is_active;

                                let mut min_sx = f32::MAX;
                                let mut max_sx = f32::MIN;
                                let mut min_sy = f32::MAX;
                                let mut max_sy = f32::MIN;
                                let mut screen_hull: Vec<Point<Pixels>> =
                                    Vec::with_capacity(territory.hull.len());

                                for &(wx, wy) in &territory.hull {
                                    let (sx, sy) = graph_snapshot.world_to_screen(wx, wy, w, h);
                                    if !sx.is_finite() || !sy.is_finite() {
                                        screen_hull.clear();
                                        break;
                                    }
                                    min_sx = min_sx.min(sx);
                                    max_sx = max_sx.max(sx);
                                    min_sy = min_sy.min(sy);
                                    max_sy = max_sy.max(sy);
                                    screen_hull.push(point(
                                        bounds.origin.x + px(sx),
                                        bounds.origin.y + px(sy),
                                    ));
                                }

                                if screen_hull.len() < 3
                                    || max_sx < -80.0
                                    || min_sx > w + 80.0
                                    || max_sy < -80.0
                                    || min_sy > h + 80.0
                                {
                                    continue;
                                }

                                let fill_alpha: u8 = if territory_is_active {
                                    0x16
                                } else if territory_dimmed {
                                    0x05
                                } else {
                                    0x0b
                                };

                                let mut fill_builder = PathBuilder::fill();
                                fill_builder.add_polygon(&screen_hull, true);
                                if let Ok(path) = fill_builder.build() {
                                    window.paint_path(path, with_alpha(branch_hex, fill_alpha));
                                }

                                let (border_w, border_alpha, dashed) = if territory_is_active {
                                    (1.4, 0x80u8, false)
                                } else if territory_dimmed {
                                    (1.0, 0x1eu8, true)
                                } else {
                                    (1.0, 0x38u8, true)
                                };
                                let mut stroke_builder = PathBuilder::stroke(px(border_w));
                                if dashed {
                                    stroke_builder = stroke_builder.dash_array(&[px(6.0), px(4.0)]);
                                }
                                stroke_builder.add_polygon(&screen_hull, true);
                                if let Ok(path) = stroke_builder.build() {
                                    window.paint_path(path, with_alpha(branch_hex, border_alpha));
                                }

                                // Queue Paper Folio Corner Label at territory top-left anchor
                                let (ax_w, ay_w) = territory.label_anchor;
                                if graph_snapshot.zoom >= 0.22
                                    && ax_w.is_finite()
                                    && ay_w.is_finite()
                                {
                                    let (ax, ay) = graph_snapshot.world_to_screen(ax_w, ay_w, w, h);
                                    if ax.is_finite()
                                        && ay.is_finite()
                                        && ax > -220.0
                                        && ax < w + 60.0
                                        && ay > -40.0
                                        && ay < h + 40.0
                                    {
                                        let short = truncate_graph_label(&territory.label, 20)
                                            .to_uppercase();
                                        let folio_text = if territory.file_count > 0 {
                                            format!("{short} · {}", territory.file_count)
                                        } else {
                                            short
                                        };
                                        folio_labels.push((
                                            ax,
                                            ay,
                                            folio_text,
                                            branch_hex,
                                            territory_is_active,
                                            territory_dimmed,
                                        ));
                                    }
                                }
                            }

                            // Paint Paper Folio Corner Labels above all hull fills/strokes
                            for (ax, ay, folio_text, branch_hex, is_active, is_dimmed) in
                                folio_labels
                            {
                                let text_color = if is_dimmed {
                                    with_alpha(branch_hex, 0x55)
                                } else {
                                    rgb(branch_hex)
                                };
                                let label_str: SharedString = folio_text.into();
                                let run = TextRun {
                                    len: label_str.len(),
                                    font: font_semibold.clone(),
                                    color: text_color.into(),
                                    background_color: None,
                                    underline: None,
                                    strikethrough: None,
                                };
                                let shaped = window.text_system().shape_line(
                                    label_str,
                                    px(11.0),
                                    &[run],
                                    None,
                                );

                                let strip_x = bounds.origin.x + px(ax);
                                let strip_y = bounds.origin.y + px(ay - 10.0);
                                let strip_h = px(18.0);
                                let strip_w = shaped.width + px(14.0);
                                let strip_border = with_alpha(
                                    branch_hex,
                                    if is_active {
                                        0x70
                                    } else if is_dimmed {
                                        0x1e
                                    } else {
                                        0x36
                                    },
                                );
                                let strip_bg = if is_dimmed {
                                    rgba(0xffffffc8)
                                } else {
                                    rgba(0xfffffff2)
                                };

                                // Square `0px` `#ffffff` paper strip
                                window.paint_quad(quad(
                                    Bounds::new(point(strip_x, strip_y), size(strip_w, strip_h)),
                                    px(0.),
                                    strip_bg,
                                    px(1.0),
                                    strip_border,
                                    BorderStyle::Solid,
                                ));
                                // Crisp left `2px` branch accent bar (`0px` corners)
                                window.paint_quad(quad(
                                    Bounds::new(point(strip_x, strip_y), size(px(2.0), strip_h)),
                                    px(0.),
                                    if is_dimmed {
                                        with_alpha(branch_hex, 0x45)
                                    } else {
                                        rgb(branch_hex)
                                    },
                                    px(0.),
                                    gpui::transparent_black(),
                                    BorderStyle::Solid,
                                ));
                                let _ = shaped.paint(
                                    point(strip_x + px(8.0), strip_y + px(2.0)),
                                    px(14.0),
                                    TextAlign::Left,
                                    None,
                                    window,
                                    cx,
                                );
                            }
                        }

                        // Precompute screen coordinates & screen radii for all nodes
                        let screen_pts: Vec<(f32, f32)> = graph_snapshot
                            .nodes
                            .iter()
                            .map(|n| graph_snapshot.world_to_screen(n.x, n.y, w, h))
                            .collect();
                        let screen_radii: Vec<f32> = graph_snapshot
                            .nodes
                            .iter()
                            .map(|n| node_screen_radius(n.radius, graph_snapshot.zoom))
                            .collect();

                        // 3. Paint edges in two z-passes (resting/dimmed first, then highlighted ancestor/children edges)
                        let mut highlighted_edges: Vec<usize> = Vec::new();
                        let mut resting_edges: Vec<usize> = Vec::new();

                        for (e_idx, edge) in graph_snapshot.edges.iter().enumerate() {
                            if edge.source >= screen_pts.len() || edge.target >= screen_pts.len() {
                                continue;
                            }
                            let (sx1, sy1) = screen_pts[edge.source];
                            let (sx2, sy2) = screen_pts[edge.target];
                            if !sx1.is_finite()
                                || !sy1.is_finite()
                                || !sx2.is_finite()
                                || !sy2.is_finite()
                            {
                                continue;
                            }
                            if (sx1 < -80.0 && sx2 < -80.0)
                                || (sx1 > w + 80.0 && sx2 > w + 80.0)
                                || (sy1 < -80.0 && sy2 < -80.0)
                                || (sy1 > h + 80.0 && sy2 > h + 80.0)
                            {
                                continue;
                            }

                            let is_ancestor_edge = spotlight.is_some()
                                && graph_snapshot.is_on_ancestor_edge(
                                    &spotlight_chain,
                                    edge.source,
                                    edge.target,
                                );
                            let is_spotlight_child_edge = spotlight.is_some_and(|sp| {
                                edge.kind == EdgeKind::FolderContains
                                    && edge.source == sp
                                    && direct_children_set.contains(&edge.target)
                            });
                            let touches_spotlight = spotlight
                                .is_some_and(|sp| edge.source == sp || edge.target == sp);

                            if is_ancestor_edge || is_spotlight_child_edge || touches_spotlight {
                                highlighted_edges.push(e_idx);
                            } else {
                                resting_edges.push(e_idx);
                            }
                        }

                        for e_idx in resting_edges.into_iter().chain(highlighted_edges) {
                            let edge = &graph_snapshot.edges[e_idx];
                            let (sx1, sy1) = screen_pts[edge.source];
                            let (sx2, sy2) = screen_pts[edge.target];

                            let is_ancestor_edge = spotlight.is_some()
                                && graph_snapshot.is_on_ancestor_edge(
                                    &spotlight_chain,
                                    edge.source,
                                    edge.target,
                                );
                            let is_spotlight_child_edge = spotlight.is_some_and(|sp| {
                                edge.kind == EdgeKind::FolderContains
                                    && edge.source == sp
                                    && direct_children_set.contains(&edge.target)
                            });
                            let touches_spotlight = spotlight
                                .is_some_and(|sp| edge.source == sp || edge.target == sp);
                            let is_highlighted =
                                is_ancestor_edge || is_spotlight_child_edge || touches_spotlight;
                            let dimmed = spotlight.is_some() && !is_highlighted;
                            let branch_color = node_colors[edge.target].or(node_colors[edge.source]);

                            let (stroke_w, color, dashed) = match edge.kind {
                                EdgeKind::FolderContains => {
                                    if edge.is_folder_to_folder {
                                        let active_branch =
                                            is_ancestor_edge || is_spotlight_child_edge;
                                        let w_px =
                                            folder_branch_stroke_width(edge.depth, active_branch);
                                        let c = if let Some(bc) = branch_color {
                                            if active_branch || touches_spotlight {
                                                bc.accent
                                            } else if dimmed {
                                                with_alpha(bc.hex, 0x1e)
                                            } else {
                                                match edge.depth {
                                                    0 => with_alpha(bc.hex, 0x8c),
                                                    1 => with_alpha(bc.hex, 0x6e),
                                                    _ => bc.edge,
                                                }
                                            }
                                        } else if dimmed {
                                            rgb(0xeeeff2)
                                        } else {
                                            rgb(0xcfd3da)
                                        };
                                        (w_px, c, false)
                                    } else {
                                        // Ultra-quiet fine stem from folder -> direct leaf file
                                        let active_stem = is_highlighted;
                                        let w_px = if active_stem { 1.5 } else { 0.85 };
                                        let c = if let Some(bc) = branch_color {
                                            if active_stem {
                                                bc.accent
                                            } else if dimmed {
                                                with_alpha(bc.hex, 0x16)
                                            } else {
                                                with_alpha(bc.hex, 0x48)
                                            }
                                        } else if dimmed {
                                            rgb(0xf0f1f4)
                                        } else {
                                            rgb(0xe1e4ea)
                                        };
                                        (w_px, c, false)
                                    }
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

                            // Crisp directional chevron pointing parent -> child on folder->subfolder edges
                            if edge.kind == EdgeKind::FolderContains && edge.is_folder_to_folder {
                                let dx = sx2 - sx1;
                                let dy = sy2 - sy1;
                                let len = (dx * dx + dy * dy).sqrt();
                                let parent_r = screen_radii[edge.source];
                                let child_r = screen_radii[edge.target];
                                if len.is_finite() && len > 1.0 {
                                    let ux = dx / len;
                                    let uy = dy / len;
                                    let square_extent =
                                        child_r / ux.abs().max(uy.abs()).max(0.7071);
                                    let tip_dist = square_extent + 5.0;
                                    let wing_len = if is_highlighted {
                                        6.0
                                    } else if edge.depth == 0 {
                                        5.8
                                    } else {
                                        5.0
                                    };
                                    if len > parent_r + tip_dist + wing_len + 4.0 {
                                        let px_dir = -uy;
                                        let py_dir = ux;
                                        let wing_spread = wing_len * 0.58;

                                        let tip_x = sx2 - ux * tip_dist;
                                        let tip_y = sy2 - uy * tip_dist;
                                        let left_x =
                                            tip_x - ux * wing_len + px_dir * wing_spread;
                                        let left_y =
                                            tip_y - uy * wing_len + py_dir * wing_spread;
                                        let right_x =
                                            tip_x - ux * wing_len - px_dir * wing_spread;
                                        let right_y =
                                            tip_y - uy * wing_len - py_dir * wing_spread;

                                        let chevron_color = if let Some(bc) = branch_color {
                                            if is_highlighted {
                                                bc.accent
                                            } else if dimmed {
                                                with_alpha(bc.hex, 0x24)
                                            } else {
                                                with_alpha(bc.hex, 0xb0)
                                            }
                                        } else {
                                            color
                                        };
                                        let chevron_w = if is_highlighted { 1.8 } else { 1.4 };

                                        let mut chev = PathBuilder::stroke(px(chevron_w));
                                        chev.move_to(point(
                                            bounds.origin.x + px(left_x),
                                            bounds.origin.y + px(left_y),
                                        ));
                                        chev.line_to(point(
                                            bounds.origin.x + px(tip_x),
                                            bounds.origin.y + px(tip_y),
                                        ));
                                        chev.line_to(point(
                                            bounds.origin.x + px(right_x),
                                            bounds.origin.y + px(right_y),
                                        ));
                                        if let Ok(path) = chev.build() {
                                            window.paint_path(path, chevron_color);
                                        }
                                    }
                                }
                            }
                        }

                        // 4. Paint nodes in depth/focus z-order (dimmed -> resting -> spotlighted)
                        let dense_graph = graph_snapshot.nodes.len() > 80;
                        let mut dimmed_nodes: Vec<usize> = Vec::new();
                        let mut active_nodes: Vec<usize> = Vec::new();
                        let mut focal_nodes: Vec<usize> = Vec::new();

                        for idx in 0..graph_snapshot.nodes.len() {
                            let (sx, sy) = screen_pts[idx];
                            if !sx.is_finite()
                                || !sy.is_finite()
                                || sx < -100.0
                                || sx > w + 100.0
                                || sy < -100.0
                                || sy > h + 100.0
                            {
                                continue;
                            }
                            let is_selected = selected_node == Some(idx);
                            let is_hovered = hovered == Some(idx);
                            let is_on_chain = spotlight.is_some() && chain_set.contains(&idx);
                            let is_direct_child =
                                spotlight.is_some() && direct_children_set.contains(&idx);
                            let is_neighbor = spotlight
                                .is_some_and(|sp| graph_snapshot.are_neighbors(sp, idx));
                            let dimmed = spotlight.is_some()
                                && !(is_on_chain || is_direct_child || is_neighbor);

                            if is_selected || is_hovered {
                                focal_nodes.push(idx);
                            } else if dimmed {
                                dimmed_nodes.push(idx);
                            } else {
                                active_nodes.push(idx);
                            }
                        }

                        let mut leaf_labels: Vec<usize> = Vec::new();
                        let mut sub_folder_labels: Vec<usize> = Vec::new();
                        let mut top_folder_labels: Vec<usize> = Vec::new();
                        let mut focused_labels: Vec<usize> = Vec::new();

                        for idx in dimmed_nodes
                            .into_iter()
                            .chain(active_nodes)
                            .chain(focal_nodes)
                        {
                            let node = &graph_snapshot.nodes[idx];
                            let (sx, sy) = screen_pts[idx];
                            let is_selected = selected_node == Some(idx);
                            let is_hovered = hovered == Some(idx);
                            let is_on_chain = spotlight.is_some() && chain_set.contains(&idx);
                            let is_direct_child =
                                spotlight.is_some() && direct_children_set.contains(&idx);
                            let is_neighbor = spotlight
                                .is_some_and(|sp| graph_snapshot.are_neighbors(sp, idx));
                            let dimmed = spotlight.is_some()
                                && !(is_on_chain || is_direct_child || is_neighbor);
                            let is_direct_child_subfolder = spotlight.is_some_and(|sp| {
                                idx != sp
                                    && is_direct_child
                                    && matches!(node.kind, NodeKind::Folder { .. })
                            });
                            let resolved_color = node_colors[idx];

                            let r = screen_radii[idx];
                            let cx_pt = bounds.origin.x + px(sx);
                            let cy_pt = bounds.origin.y + px(sy);

                            let node_bounds = Bounds::new(
                                point(cx_pt - px(r), cy_pt - px(r)),
                                size(px(r * 2.0), px(r * 2.0)),
                            );

                            // Selection, hover, immediate-child subfolder ring, and ambient folder halo (`0px` square paper!)
                            if is_selected || is_hovered {
                                let ring_pad = 4.5;
                                let ring_color = match node.kind {
                                    NodeKind::Unresolved { .. } => rgba(0xb3122a2a),
                                    _ => resolved_color
                                        .map(|c| with_alpha(c.hex, 0x30))
                                        .unwrap_or_else(|| rgba(0x2438c426)),
                                };
                                let (top_extra, br_extra, ring_radius) = match node.kind {
                                    NodeKind::Tag { .. } => (0.0, 0.0, px(r + ring_pad)),
                                    NodeKind::Folder { .. } => {
                                        let (_, tab_h) = folder_tab_geometry(r);
                                        (tab_h - 1.0, folder_stack_extra(node.subtree_count), px(0.0))
                                    }
                                    _ => (0.0, 0.0, px(0.0)),
                                };
                                window.paint_quad(quad(
                                    Bounds::new(
                                        point(
                                            cx_pt - px(r + ring_pad),
                                            cy_pt - px(r + ring_pad + top_extra),
                                        ),
                                        size(
                                            px((r + ring_pad) * 2.0 + br_extra),
                                            px((r + ring_pad) * 2.0 + top_extra + br_extra),
                                        ),
                                    ),
                                    ring_radius,
                                    ring_color,
                                    px(0.),
                                    gpui::transparent_black(),
                                    BorderStyle::Solid,
                                ));
                            } else if is_direct_child_subfolder {
                                // Crisp subtle `0px` accent ring on immediate child subfolders of the spotlighted folder
                                let ring_pad = 3.5;
                                let (_, tab_h) = folder_tab_geometry(r);
                                let br_extra = folder_stack_extra(node.subtree_count);
                                let hex = resolved_color
                                    .map(|c| c.hex)
                                    .unwrap_or(Theme::BALLPOINT_BLUE);
                                window.paint_quad(quad(
                                    Bounds::new(
                                        point(
                                            cx_pt - px(r + ring_pad),
                                            cy_pt - px(r + ring_pad + tab_h - 1.0),
                                        ),
                                        size(
                                            px((r + ring_pad) * 2.0 + br_extra),
                                            px((r + ring_pad) * 2.0 + (tab_h - 1.0) + br_extra),
                                        ),
                                    ),
                                    px(0.0),
                                    with_alpha(hex, 0x16),
                                    px(1.5),
                                    with_alpha(hex, 0x99),
                                    BorderStyle::Solid,
                                ));
                            } else if is_on_chain && matches!(node.kind, NodeKind::Folder { .. }) {
                                // Quiet ancestor-chain halo lighting the path up to depth-0
                                let ring_pad = 3.5;
                                let (_, tab_h) = folder_tab_geometry(r);
                                let br_extra = folder_stack_extra(node.subtree_count);
                                let hex = resolved_color.map(|c| c.hex).unwrap_or(Theme::INK);
                                window.paint_quad(quad(
                                    Bounds::new(
                                        point(
                                            cx_pt - px(r + ring_pad),
                                            cy_pt - px(r + ring_pad + tab_h - 1.0),
                                        ),
                                        size(
                                            px((r + ring_pad) * 2.0 + br_extra),
                                            px((r + ring_pad) * 2.0 + (tab_h - 1.0) + br_extra),
                                        ),
                                    ),
                                    px(0.0),
                                    with_alpha(hex, 0x1a),
                                    px(1.0),
                                    with_alpha(hex, 0x55),
                                    BorderStyle::Solid,
                                ));
                            } else if matches!(node.kind, NodeKind::Folder { .. }) && !dimmed {
                                // Subtle ambient tonal halo on folder hubs (`0px` square paper geometry)
                                if let Some(c) = resolved_color {
                                    let halo_pad = if node.depth == 0 { 4.5 } else { 3.0 };
                                    let br_extra = folder_stack_extra(node.subtree_count);
                                    window.paint_quad(quad(
                                        Bounds::new(
                                            point(
                                                cx_pt - px(r + halo_pad),
                                                cy_pt - px(r + halo_pad),
                                            ),
                                            size(
                                                px((r + halo_pad) * 2.0 + br_extra),
                                                px((r + halo_pad) * 2.0 + br_extra),
                                            ),
                                        ),
                                        px(0.0),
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
                                            rgba(0x00000014),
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
                                            .map(|c| with_alpha(c.hex, 0x42))
                                            .unwrap_or_else(Theme::rule)
                                    } else {
                                        accent
                                    };
                                    let border_w = if is_selected || is_hovered { 2.0 } else { 1.3 };

                                    window.paint_quad(quad(
                                        node_bounds,
                                        px(0.), // Square paper (Giấy UI Rule #1)
                                        fill_color,
                                        px(border_w),
                                        border_color,
                                        BorderStyle::Solid,
                                    ));

                                    // Tiny inner square dot on non-markdown files to distinguish from notes
                                    if !*is_markdown && !dimmed {
                                        let dot = (r * 0.34).max(1.8);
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
                                    let hex = resolved_color.map(|c| c.hex).unwrap_or(Theme::INK);
                                    let accent = resolved_color
                                        .map(|c| c.accent)
                                        .unwrap_or_else(Theme::ink);
                                    let tint = resolved_color
                                        .map(|c| c.tint)
                                        .unwrap_or_else(Theme::track);

                                    // (a) Stack thickness behind folder (`0px` square offset sheets)
                                    let stack_fill = if dimmed {
                                        Theme::surface()
                                    } else {
                                        Theme::paper()
                                    };
                                    let stack_border = if dimmed {
                                        with_alpha(hex, 0x2c)
                                    } else {
                                        with_alpha(hex, 0x6e)
                                    };
                                    if node.subtree_count >= 25 {
                                        for offset in [4.0_f32, 2.0_f32] {
                                            window.paint_quad(quad(
                                                Bounds::new(
                                                    point(
                                                        cx_pt - px(r) + px(offset),
                                                        cy_pt - px(r) + px(offset),
                                                    ),
                                                    size(px(r * 2.0), px(r * 2.0)),
                                                ),
                                                px(0.0),
                                                stack_fill,
                                                px(1.0),
                                                stack_border,
                                                BorderStyle::Solid,
                                            ));
                                        }
                                    } else if node.subtree_count >= 5 {
                                        window.paint_quad(quad(
                                            Bounds::new(
                                                point(
                                                    cx_pt - px(r) + px(2.5),
                                                    cy_pt - px(r) + px(2.5),
                                                ),
                                                size(px(r * 2.0), px(r * 2.0)),
                                            ),
                                            px(0.0),
                                            stack_fill,
                                            px(1.0),
                                            stack_border,
                                            BorderStyle::Solid,
                                        ));
                                    }

                                    // (b) Top-left Folder Index Tab (`0px` corners, flush atop top-left)
                                    let (tab_w, tab_h) = folder_tab_geometry(r);
                                    let tab_bounds = Bounds::new(
                                        point(cx_pt - px(r), cy_pt - px(r) - px(tab_h) + px(1.0)),
                                        size(px(tab_w), px(tab_h)),
                                    );
                                    if node.depth == 0 {
                                        window.paint_quad(quad(
                                            tab_bounds,
                                            px(0.0),
                                            if dimmed {
                                                with_alpha(hex, 0x45)
                                            } else {
                                                accent
                                            },
                                            px(0.0),
                                            gpui::transparent_black(),
                                            BorderStyle::Solid,
                                        ));
                                    } else {
                                        window.paint_quad(quad(
                                            tab_bounds,
                                            px(0.0),
                                            if dimmed { Theme::surface() } else { tint },
                                            px(1.1),
                                            if dimmed {
                                                with_alpha(hex, 0x40)
                                            } else {
                                                accent
                                            },
                                            BorderStyle::Solid,
                                        ));
                                    }

                                    // (c) Main Folder Face (`0px` square with graduated border thickness)
                                    let face_border_w = folder_face_border_width(
                                        node.depth,
                                        is_selected || is_hovered || is_on_chain,
                                    );
                                    let face_border_color = if dimmed {
                                        with_alpha(hex, 0x45)
                                    } else {
                                        accent
                                    };
                                    window.paint_quad(quad(
                                        node_bounds,
                                        px(0.0),
                                        if dimmed { Theme::surface() } else { tint },
                                        px(face_border_w),
                                        face_border_color,
                                        BorderStyle::Solid,
                                    ));

                                    // (d) Interior detail: compact file count inside depth-0 folders when r >= 13
                                    let mut painted_count = false;
                                    if node.depth == 0 && r >= 13.0 && node.subtree_count > 0 {
                                        let count_str: SharedString =
                                            compact_count_label(node.subtree_count).into();
                                        let count_color = if dimmed {
                                            with_alpha(hex, 0x55)
                                        } else {
                                            accent
                                        };
                                        let run = TextRun {
                                            len: count_str.len(),
                                            font: font_mono.clone(),
                                            color: count_color.into(),
                                            background_color: None,
                                            underline: None,
                                            strikethrough: None,
                                        };
                                        let shaped = window.text_system().shape_line(
                                            count_str,
                                            px(9.5),
                                            &[run],
                                            None,
                                        );
                                        if f32::from(shaped.width) <= r * 1.7 {
                                            let _ = shaped.paint(
                                                point(cx_pt - shaped.width * 0.5, cy_pt - px(6.0)),
                                                px(12.0),
                                                TextAlign::Left,
                                                None,
                                                window,
                                                cx,
                                            );
                                            painted_count = true;
                                        }
                                    }
                                    if !painted_count {
                                        let core = (r * 0.28).clamp(2.0, 4.0);
                                        window.paint_quad(quad(
                                            Bounds::new(
                                                point(cx_pt - px(core), cy_pt - px(core)),
                                                size(px(core * 2.0), px(core * 2.0)),
                                            ),
                                            px(0.0),
                                            if dimmed {
                                                Theme::rule()
                                            } else if node.depth == 0 {
                                                accent
                                            } else {
                                                with_alpha(hex, 0x88)
                                            },
                                            px(0.),
                                            gpui::transparent_black(),
                                            BorderStyle::Solid,
                                        ));
                                    }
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

                            // Graduated label visibility by hierarchy depth & zoom
                            let is_spotlight_relevant = is_selected
                                || is_hovered
                                || is_on_chain
                                || is_direct_child
                                || is_neighbor;
                            let show_label = graph_snapshot.options.show_labels
                                && match &node.kind {
                                    NodeKind::Folder { .. } => match node.depth {
                                        0 => true,
                                        1 => graph_snapshot.zoom >= 0.42 || is_spotlight_relevant,
                                        _ => graph_snapshot.zoom >= 0.62 || is_spotlight_relevant,
                                    },
                                    NodeKind::File { .. } => {
                                        is_selected
                                            || is_hovered
                                            || (spotlight.is_some()
                                                && (is_direct_child || is_neighbor))
                                            || (!dense_graph && graph_snapshot.zoom >= 0.52)
                                            || (dense_graph && graph_snapshot.zoom >= 0.85)
                                    }
                                    NodeKind::Tag { .. } | NodeKind::Unresolved { .. } => {
                                        is_selected
                                            || is_hovered
                                            || (spotlight.is_some() && is_neighbor)
                                            || (!dense_graph && graph_snapshot.zoom >= 0.52)
                                            || (dense_graph && graph_snapshot.zoom >= 0.85)
                                    }
                                };

                            if show_label {
                                if is_selected || is_hovered || is_on_chain {
                                    focused_labels.push(idx);
                                } else if matches!(node.kind, NodeKind::Folder { .. }) {
                                    if node.depth == 0 {
                                        top_folder_labels.push(idx);
                                    } else {
                                        sub_folder_labels.push(idx);
                                    }
                                } else {
                                    leaf_labels.push(idx);
                                }
                            }
                        }

                        // 5. Paint graduated crisp node labels in z-order (depth-0 & focused last so never occluded)
                        for idx in leaf_labels
                            .into_iter()
                            .chain(sub_folder_labels)
                            .chain(top_folder_labels)
                            .chain(focused_labels)
                        {
                            let node = &graph_snapshot.nodes[idx];
                            let (sx, sy) = screen_pts[idx];
                            let is_selected = selected_node == Some(idx);
                            let is_hovered = hovered == Some(idx);
                            let is_on_chain = spotlight.is_some() && chain_set.contains(&idx);
                            let is_direct_child =
                                spotlight.is_some() && direct_children_set.contains(&idx);
                            let is_neighbor = spotlight
                                .is_some_and(|sp| graph_snapshot.are_neighbors(sp, idx));
                            let dimmed = spotlight.is_some()
                                && !(is_on_chain || is_direct_child || is_neighbor);
                            let resolved_color = node_colors[idx];

                            let r = screen_radii[idx];
                            let cx_pt = bounds.origin.x + px(sx);
                            let cy_pt = bounds.origin.y + px(sy);

                            let (label_size_f32, label_font) = match &node.kind {
                                NodeKind::Folder { .. } => match node.depth {
                                    0 => (13.0_f32, font_semibold.clone()),
                                    1 => (
                                        11.5_f32,
                                        if is_selected || is_hovered {
                                            font_semibold.clone()
                                        } else {
                                            font_medium.clone()
                                        },
                                    ),
                                    _ => (
                                        11.0_f32,
                                        if is_selected || is_hovered || is_on_chain {
                                            font_medium.clone()
                                        } else {
                                            font_normal.clone()
                                        },
                                    ),
                                },
                                _ => (
                                    if is_selected || is_hovered {
                                        11.5_f32
                                    } else {
                                        10.5_f32
                                    },
                                    if is_selected || is_hovered {
                                        font_medium.clone()
                                    } else {
                                        font_normal.clone()
                                    },
                                ),
                            };
                            let label_size: Pixels = px(label_size_f32);
                            let line_h: Pixels = px((label_size_f32 + 4.0).round());

                            let label_color = if is_selected || is_hovered {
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

                            let display_label = if is_selected || is_hovered {
                                node.label.clone()
                            } else {
                                truncate_graph_label(&node.label, MAX_UNFOCUSED_LABEL_CHARS)
                            };
                            let label_text: SharedString = display_label.into();
                            let run = TextRun {
                                len: label_text.len(),
                                font: label_font,
                                color: label_color.into(),
                                background_color: None,
                                underline: None,
                                strikethrough: None,
                            };
                            let shaped = window
                                .text_system()
                                .shape_line(label_text, label_size, &[run], None);
                            let bottom_extra = if matches!(node.kind, NodeKind::Folder { .. }) {
                                folder_stack_extra(node.subtree_count)
                            } else {
                                0.0
                            };
                            let text_x = cx_pt - shaped.width * 0.5;
                            let text_y = cy_pt + px(r + bottom_extra + 4.0);

                            if !dimmed {
                                window.paint_quad(quad(
                                    Bounds::new(
                                        point(text_x - px(3.), text_y - px(1.)),
                                        size(shaped.width + px(6.), line_h),
                                    ),
                                    px(0.),
                                    rgba(0xffffffe8),
                                    px(0.),
                                    gpui::transparent_black(),
                                    BorderStyle::Solid,
                                ));
                            }

                            let _ = shaped.paint(
                                point(text_x, text_y),
                                line_h,
                                TextAlign::Left,
                                None,
                                window,
                                cx,
                            );
                        }
                    },
                )
                .size_full(),
            )
            // Empty graph state (square paper card — Giấy UI Rule #1)
            .when(node_count == 0, |this| {
                let filters_or_layers_hidden = self.has_active_filters()
                    || !options.show_folders
                    || !options.show_orphans
                    || !options.show_unresolved;
                this.child(
                    div()
                        .absolute()
                        .inset_0()
                        .flex()
                        .items_center()
                        .justify_center()
                        .child(
                            div()
                                .flex()
                                .flex_col()
                                .items_center()
                                .gap(px(10.))
                                .px(px(20.))
                                .py(px(16.))
                                .bg(Theme::paper())
                                .border_1()
                                .border_color(Theme::hairline())
                                .shadow(Theme::paper_shadow())
                                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                                .on_mouse_move(cx.listener(|this, _, _, cx| {
                                    if matches!(this.drag_mode, DragMode::None) {
                                        cx.stop_propagation();
                                        if this.hovered_node.take().is_some() {
                                            cx.notify();
                                        }
                                    }
                                }))
                                .on_scroll(|_, _, cx| cx.stop_propagation())
                                .child(
                                    div()
                                        .text_size(px(Theme::TEXT_UI))
                                        .text_color(Theme::ink_muted())
                                        .child(if filters_or_layers_hidden {
                                            "No graph nodes match the active filters or layer toggles."
                                        } else {
                                            "This folder has no indexed files yet."
                                        }),
                                )
                                .when(filters_or_layers_hidden, |card| {
                                    card.child(
                                        action_button(
                                            "graph-empty-reset",
                                            "Reset Filters",
                                            None,
                                            ButtonVariant::Secondary,
                                        )
                                        .paper_tooltip(
                                            "Clear active filters and restore default graph layers",
                                        )
                                        .on_click(cx.listener(|this, _, window, cx| {
                                            this.graph.options = GraphOptions::default();
                                            this.clear_all_filters(window, cx);
                                            window.focus(&this.focus_handle, cx);
                                        })),
                                    )
                                }),
                        ),
                )
            })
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
                    .on_mouse_move(cx.listener(|this, _, _, cx| {
                        if matches!(this.drag_mode, DragMode::None) {
                            cx.stop_propagation();
                            if this.hovered_node.take().is_some() {
                                cx.notify();
                            }
                        }
                    }))
                    .on_scroll(|_, _, cx| cx.stop_propagation())
                    .child(
                        filter_pill("graph-opt-folders", "Folders", options.show_folders, false)
                            .paper_tooltip(if options.show_folders {
                                "Hide folder hub nodes in graph"
                            } else {
                                "Show folder hub nodes in graph"
                            })
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.graph.options.show_folders = !this.graph.options.show_folders;
                                window.focus(&this.focus_handle, cx);
                                this.rebuild_graph(cx);
                            })),
                    )
                    .child(
                        filter_pill("graph-opt-zones", "Zones", options.show_zones, false)
                            .paper_tooltip(if options.show_zones {
                                "Hide translucent top-level folder territory zones"
                            } else {
                                "Show translucent top-level folder territory zones"
                            })
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.graph.options.show_zones = !this.graph.options.show_zones;
                                window.focus(&this.focus_handle, cx);
                                cx.notify();
                            })),
                    )
                    .child(
                        filter_pill("graph-opt-tags", "#Tags", options.show_tags, false)
                            .paper_tooltip(if options.show_tags {
                                "Hide #tag nodes in graph"
                            } else {
                                "Show #tag nodes in graph"
                            })
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.graph.options.show_tags = !this.graph.options.show_tags;
                                window.focus(&this.focus_handle, cx);
                                this.rebuild_graph(cx);
                            })),
                    )
                    .child(
                        filter_pill(
                            "graph-opt-broken",
                            "Unresolved",
                            options.show_unresolved,
                            true,
                        )
                        .paper_tooltip(if options.show_unresolved {
                            "Hide unresolved [[wikilink]] ghost nodes"
                        } else {
                            "Show unresolved [[wikilink]] ghost nodes"
                        })
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.graph.options.show_unresolved =
                                !this.graph.options.show_unresolved;
                            window.focus(&this.focus_handle, cx);
                            this.rebuild_graph(cx);
                        })),
                    )
                    .child(
                        filter_pill("graph-opt-orphans", "Orphans", options.show_orphans, false)
                            .paper_tooltip(if options.show_orphans {
                                "Hide unlinked orphan files in graph"
                            } else {
                                "Show unlinked orphan files in graph"
                            })
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.graph.options.show_orphans = !this.graph.options.show_orphans;
                                window.focus(&this.focus_handle, cx);
                                this.rebuild_graph(cx);
                            })),
                    )
                    .child(
                        filter_pill("graph-opt-labels", "Labels", options.show_labels, false)
                            .paper_tooltip(if options.show_labels {
                                "Hide node title labels"
                            } else {
                                "Show node title labels"
                            })
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.graph.options.show_labels = !this.graph.options.show_labels;
                                window.focus(&this.focus_handle, cx);
                                cx.notify();
                            })),
                    ),
            )
            // Floating Interactive Live Breadcrumb Bar (top-center, cleanly clear of filter pills & scope chip)
            .when_some(breadcrumb, |this, crumb| {
                let BreadcrumbLayout {
                    top_y,
                    left_clear,
                    right_clear,
                    max_bar_w,
                } = crumb_layout;

                let mut bar = div()
                    .flex()
                    .items_center()
                    .gap(px(2.))
                    .h(px(30.))
                    .px(px(6.))
                    .py(px(2.))
                    .max_w(px(max_bar_w))
                    .overflow_hidden()
                    .rounded(px(Theme::RADIUS_CONTROL))
                    .bg(Theme::paper())
                    .shadow(Theme::overlay_shadow())
                    .text_size(px(Theme::TEXT_SM))
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .on_mouse_move(cx.listener(|this, _, _, cx| {
                        if matches!(this.drag_mode, DragMode::None) {
                            cx.stop_propagation();
                            if this.hovered_node.take().is_some() {
                                cx.notify();
                            }
                        }
                    }))
                    .on_scroll(|_, _, cx| cx.stop_propagation())
                    .child(
                        div()
                            .size(px(7.))
                            .mr(px(4.))
                            .rounded_full()
                            .flex_shrink_0()
                            .bg(crumb.dot_color),
                    );

                let seg_count = crumb.segments.len();
                for (seg_idx, seg) in crumb.segments.into_iter().enumerate() {
                    if seg_idx > 0 {
                        bar = bar.child(
                            div()
                                .px(px(2.))
                                .flex_shrink_0()
                                .text_color(Theme::rule())
                                .child("›"),
                        );
                    }

                    match seg {
                        BreadcrumbSegment::Folder {
                            label,
                            rel_path,
                            is_current,
                            accent,
                        } => {
                            let click_path = rel_path.clone();
                            let tooltip_text = format!("Select and center on folder '{rel_path}'");
                            bar = bar.child(
                                div()
                                    .id(SharedString::from(format!("graph-crumb-folder-{seg_idx}")))
                                    .flex()
                                    .items_center()
                                    .h(px(24.))
                                    .px(px(6.))
                                    .rounded(px(Theme::RADIUS_SM))
                                    .whitespace_nowrap()
                                    .cursor_pointer()
                                    .text_color(if is_current { accent } else { Theme::ink_muted() })
                                    .font_weight(if is_current {
                                        FontWeight::SEMIBOLD
                                    } else {
                                        FontWeight::MEDIUM
                                    })
                                    .hover(move |s| {
                                        s.bg(Theme::hover()).text_color(if is_current {
                                            accent
                                        } else {
                                            Theme::ink()
                                        })
                                    })
                                    .paper_tooltip(tooltip_text)
                                    .on_click(cx.listener(move |this, _, window, cx| {
                                        this.select_folder(click_path.clone(), cx);
                                        if let Some(node) = this.graph.nodes.iter().find(|n| {
                                            matches!(
                                                &n.kind,
                                                NodeKind::Folder { rel_path: rp, .. }
                                                    if rp == &click_path
                                            )
                                        }) {
                                            if node.x.is_finite() && node.y.is_finite() {
                                                this.graph.pan_x = node.x;
                                                this.graph.pan_y = node.y;
                                                this.graph.zoom = this.graph.zoom.max(0.75);
                                                this.needs_initial_fit = false;
                                            }
                                        }
                                        this.hovered_node = None;
                                        window.focus(&this.focus_handle, cx);
                                        cx.notify();
                                    }))
                                    .child(label),
                            );
                        }
                        BreadcrumbSegment::Ellipsis { skipped, full_path } => {
                            bar = bar.child(
                                div()
                                    .id(SharedString::from(format!("graph-crumb-ellip-{seg_idx}")))
                                    .flex()
                                    .items_center()
                                    .h(px(24.))
                                    .px(px(5.))
                                    .rounded(px(Theme::RADIUS_SM))
                                    .flex_shrink_0()
                                    .text_color(Theme::ink_subtle())
                                    .paper_tooltip(format!(
                                        "{skipped} intermediate {} hidden — {full_path}",
                                        if skipped == 1 { "folder" } else { "folders" }
                                    ))
                                    .child("…"),
                            );
                        }
                        BreadcrumbSegment::Leaf {
                            label,
                            full_tooltip,
                            is_unresolved,
                        } => {
                            let is_last = seg_idx + 1 == seg_count;
                            bar = bar.child(
                                div()
                                    .id(SharedString::from(format!("graph-crumb-leaf-{seg_idx}")))
                                    .flex()
                                    .items_center()
                                    .h(px(24.))
                                    .px(px(5.))
                                    .whitespace_nowrap()
                                    .text_color(if is_unresolved {
                                        Theme::stamp_red()
                                    } else if is_last {
                                        Theme::ink()
                                    } else {
                                        Theme::ink_muted()
                                    })
                                    .font_weight(if is_last {
                                        FontWeight::SEMIBOLD
                                    } else {
                                        FontWeight::MEDIUM
                                    })
                                    .paper_tooltip(full_tooltip)
                                    .child(label),
                            );
                        }
                    }
                }

                if let Some((badge_text, badge_tip)) = crumb.count_badge {
                    bar = bar
                        .child(
                            div()
                                .w(px(1.))
                                .h(px(14.))
                                .mx(px(4.))
                                .flex_shrink_0()
                                .bg(Theme::hairline()),
                        )
                        .child(
                            div()
                                .id("graph-crumb-badge")
                                .flex()
                                .items_center()
                                .h(px(22.))
                                .px(px(6.))
                                .flex_shrink_0()
                                .whitespace_nowrap()
                                .font_family(Theme::font_mono())
                                .text_size(px(11.))
                                .text_color(Theme::ink_muted())
                                .paper_tooltip(badge_tip)
                                .child(badge_text),
                        );
                }

                // Transparent centering wrapper (no mouse handlers so empty canvas sides stay interactive)
                this.child(
                    div()
                        .absolute()
                        .top(px(top_y))
                        .left(px(left_clear))
                        .right(px(right_clear))
                        .flex()
                        .justify_center()
                        .child(bar),
                )
            })
            // Active scope chip (bounded to 200px with tail-truncated path; full path in 1.5s tooltip)
            .when(has_scope_chip, |this| {
                let (scope_text, scope_tooltip) = format_scope_chip_label(
                    self.folder_filter.as_deref(),
                    self.tag_filter.as_deref(),
                );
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
                        .max_w(px(SCOPE_CHIP_MAX_W_PX))
                        .overflow_hidden()
                        .px(px(10.))
                        .rounded(px(Theme::RADIUS_CONTROL))
                        .bg(Theme::ink())
                        .text_color(Theme::paper())
                        .text_size(px(Theme::TEXT_SM))
                        .cursor_pointer()
                        .paper_tooltip(scope_tooltip)
                        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .on_mouse_move(cx.listener(|this, _, _, cx| {
                            if matches!(this.drag_mode, DragMode::None) {
                                cx.stop_propagation();
                                if this.hovered_node.take().is_some() {
                                    cx.notify();
                                }
                            }
                        }))
                        .on_scroll(|_, _, cx| cx.stop_propagation())
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.folder_filter = None;
                            this.tag_filter = None;
                            window.focus(&this.focus_handle, cx);
                            this.rebuild_graph(cx);
                        }))
                        .child(
                            div()
                                .min_w_0()
                                .overflow_hidden()
                                .whitespace_nowrap()
                                .child(scope_text),
                        )
                        .child(div().flex_shrink_0().child("×")),
                )
            })
            // Bottom-left quiet legend & graph stats (Folder Tab vs Note vs Unresolved)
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
                    .on_mouse_move(cx.listener(|this, _, _, cx| {
                        if matches!(this.drag_mode, DragMode::None) {
                            cx.stop_propagation();
                            if this.hovered_node.take().is_some() {
                                cx.notify();
                            }
                        }
                    }))
                    .on_scroll(|_, _, cx| cx.stop_propagation())
                    .child(
                        div()
                            .id("graph-legend-folder")
                            .flex()
                            .items_center()
                            .gap(px(5.))
                            .paper_tooltip(
                                "Folder hubs show a top-left index tab and stacked paper edges; size and branch width scale with depth",
                            )
                            .child(
                                // Miniature `0px` square paper folder with top-left index tab
                                div()
                                    .flex()
                                    .flex_col()
                                    .items_start()
                                    .child(div().w(px(5.)).h(px(2.5)).bg(rgb(0x0f766e)))
                                    .child(
                                        div()
                                            .w(px(9.))
                                            .h(px(7.5))
                                            .bg(rgb(0xe6f4f1))
                                            .border_1()
                                            .border_color(rgb(0x0f766e)),
                                    ),
                            )
                            .child("Folder"),
                    )
                    .child(
                        div()
                            .id("graph-legend-note")
                            .flex()
                            .items_center()
                            .gap(px(5.))
                            .paper_tooltip(
                                "Notes and files inherit their top-level folder hue; select any item to customize its color",
                            )
                            .child(
                                div()
                                    .size(px(8.))
                                    .bg(Theme::paper())
                                    .border_1()
                                    .border_color(rgb(0x1a73e8)),
                            )
                            .child("Note"),
                    )
                    .child(
                        div()
                            .id("graph-legend-unresolved")
                            .flex()
                            .items_center()
                            .gap(px(5.))
                            .paper_tooltip(
                                "Dashed red nodes are [[wikilinks]] not yet on disk; double-click to create",
                            )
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
                            .id("graph-stats-pill")
                            .font_family(Theme::font_mono())
                            .paper_tooltip(
                                "Visible graph nodes and edges — drag nodes to pin or scroll to zoom",
                            )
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
                    .on_mouse_move(cx.listener(|this, _, _, cx| {
                        if matches!(this.drag_mode, DragMode::None) {
                            cx.stop_propagation();
                            if this.hovered_node.take().is_some() {
                                cx.notify();
                            }
                        }
                    }))
                    .on_scroll(|_, _, cx| cx.stop_propagation())
                    .child(
                        tool_button("graph-reheat", ICON_REFRESH, false)
                            .paper_tooltip_with_shortcut("Reheat physics layout & unpin nodes", "R")
                            .on_click(cx.listener(|this, _, window, cx| {
                                for n in &mut this.graph.nodes {
                                    n.pinned = false;
                                }
                                this.graph.reheat(0.85);
                                window.focus(&this.focus_handle, cx);
                                cx.notify();
                            })),
                    )
                    .child(
                        tool_button("graph-fit", ICON_FIT, false)
                            .paper_tooltip_with_shortcut("Fit entire graph in view", "F")
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.fit_graph_now(cx);
                                window.focus(&this.focus_handle, cx);
                            })),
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
                            .paper_tooltip("Zoom out graph")
                            .on_click(cx.listener(|this, _, window, cx| {
                                let b = this.graph_bounds.get();
                                this.graph.zoom_at(
                                    0.82,
                                    f32::from(b.size.width) * 0.5,
                                    f32::from(b.size.height) * 0.5,
                                    f32::from(b.size.width).max(1.0),
                                    f32::from(b.size.height).max(1.0),
                                );
                                window.focus(&this.focus_handle, cx);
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
                            .paper_tooltip("Reset graph zoom to 100%")
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.graph.zoom = 1.0;
                                window.focus(&this.focus_handle, cx);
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
                            .paper_tooltip("Zoom in graph")
                            .on_click(cx.listener(|this, _, window, cx| {
                                let b = this.graph_bounds.get();
                                this.graph.zoom_at(
                                    1.22,
                                    f32::from(b.size.width) * 0.5,
                                    f32::from(b.size.height) * 0.5,
                                    f32::from(b.size.width).max(1.0),
                                    f32::from(b.size.height).max(1.0),
                                );
                                window.focus(&this.focus_handle, cx);
                                cx.notify();
                            }))
                            .child("+"),
                    ),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn truncate_graph_label_preserves_short_and_truncates_utf8_safely() {
        assert_eq!(truncate_graph_label("README.md", 28), "README.md");
        let long_vn = "Ghi chú kiến trúc hệ thống quản lý tệp tin tiếng Việt dài";
        let truncated = truncate_graph_label(long_vn, 28);
        assert_eq!(truncated.chars().count(), 28);
        assert!(truncated.ends_with('…'));
    }

    #[test]
    fn compact_breadcrumb_chain_handles_deep_six_level_nesting_without_overflow() {
        let short = [0, 1, 2, 3];
        assert_eq!(
            compact_breadcrumb_chain(&short, MAX_BREADCRUMB_SEGMENTS),
            vec![
                BreadcrumbToken::Node(0),
                BreadcrumbToken::Node(1),
                BreadcrumbToken::Node(2),
                BreadcrumbToken::Node(3),
            ]
        );

        let deep_six = [0, 1, 2, 3, 4, 5, 6];
        assert_eq!(
            compact_breadcrumb_chain(&deep_six, MAX_BREADCRUMB_SEGMENTS),
            vec![
                BreadcrumbToken::Node(0),
                BreadcrumbToken::Ellipsis { skipped: 3 },
                BreadcrumbToken::Node(4),
                BreadcrumbToken::Node(5),
                BreadcrumbToken::Node(6),
            ]
        );
    }

    #[test]
    fn normalize_chain_top_down_handles_either_order_and_deduplicates_cycles() {
        assert_eq!(normalize_chain_top_down(&[0, 1, 2, 5], 5), vec![0, 1, 2, 5]);
        assert_eq!(normalize_chain_top_down(&[5, 2, 1, 0], 5), vec![0, 1, 2, 5]);
        assert_eq!(
            normalize_chain_top_down(&[0, 1, 2, 1, 5], 5),
            vec![0, 1, 2, 5]
        );
        assert_eq!(normalize_chain_top_down(&[], 7), vec![7]);
    }

    #[test]
    fn format_folder_count_badge_handles_all_combinations() {
        assert_eq!(format_folder_count_badge(2, 14, 42), "2 folders · 14 files");
        assert_eq!(format_folder_count_badge(1, 1, 5), "1 folder · 1 file");
        assert_eq!(format_folder_count_badge(0, 8, 8), "8 files");
        assert_eq!(format_folder_count_badge(3, 0, 19), "3 folders · 19 total");
        assert_eq!(format_folder_count_badge(0, 0, 0), "empty");
    }

    #[test]
    fn folder_geometry_and_taper_helpers_follow_spec() {
        assert_eq!(folder_branch_stroke_width(0, false), 2.4);
        assert_eq!(folder_branch_stroke_width(1, false), 1.7);
        assert_eq!(folder_branch_stroke_width(2, false), 1.2);
        assert_eq!(folder_branch_stroke_width(3, true), 2.8);

        assert_eq!(folder_face_border_width(0, false), 2.2);
        assert_eq!(folder_face_border_width(1, false), 1.7);
        assert_eq!(folder_face_border_width(2, false), 1.3);

        assert_eq!(folder_stack_extra(0), 0.0);
        assert_eq!(folder_stack_extra(5), 2.5);
        assert_eq!(folder_stack_extra(25), 4.0);

        let (tw, th) = folder_tab_geometry(16.0);
        assert!((tw - 15.2).abs() < 0.01);
        assert!((th - 5.44).abs() < 0.01);

        let (tw_small, th_small) = folder_tab_geometry(4.5);
        assert!(tw_small <= 4.5 * 2.0);
        assert!((3.0..=6.0).contains(&th_small));

        assert_eq!(compact_count_label(138), "138");
        assert_eq!(compact_count_label(1250), "1.2k");
        assert_eq!(compact_count_label(12500), "12k");
    }

    #[test]
    fn breadcrumb_layout_and_fitting_prevent_clipping_on_long_six_level_paths() {
        // 1440px window with sidebar (256) + inspector (340) open -> canvas_w = 844px drops to row 2
        let inspector_open = compute_breadcrumb_layout(844.0, false);
        assert_eq!(inspector_open.top_y, 52.0);
        assert!(inspector_open.max_bar_w >= 600.0);

        // Wide window without scope chip stays on row 1 cleanly clear of top-left pills
        let wide_no_scope = compute_breadcrumb_layout(1050.0, false);
        assert_eq!(wide_no_scope.top_y, 12.0);
        assert!(wide_no_scope.left_clear >= LEFT_PILLS_CLEAR_PX);
        assert!(wide_no_scope.max_bar_w >= 520.0);

        // Wide window with scope chip needs >= 1180px for row 1, clearing 200px-capped scope chip
        let narrow_with_scope = compute_breadcrumb_layout(1050.0, true);
        assert_eq!(narrow_with_scope.top_y, 52.0);
        let wide_with_scope = compute_breadcrumb_layout(1220.0, true);
        assert_eq!(wide_with_scope.top_y, 12.0);
        assert!(wide_with_scope.right_clear >= RIGHT_SCOPE_CLEAR_PX);

        // Stress test: 6-level nesting (7 nodes) with very long names + folder count badge
        let long_chain = [
            (0usize, "workspace-architecture-root"),
            (1, "frontend-interactive-modules"),
            (2, "visualization-components"),
            (3, "force-directed-graph-canvas"),
            (4, "hierarchical-paper-territories"),
            (5, "deeply-nested-subdirectories"),
            (6, "super-long-current-folder-name"),
        ];
        let badge = format_folder_count_badge(2, 14, 42);
        let badge_chars = badge.chars().count();

        for max_w in [640.0_f32, 520.0, 440.0, 340.0] {
            let fitted = fit_breadcrumb_tokens(&long_chain, max_w, badge_chars);
            assert!(
                !fitted.is_empty(),
                "breadcrumb must remain non-empty at width {max_w}"
            );
            assert!(
                matches!(
                    fitted.last(),
                    Some(FittedBreadcrumbToken::Node { node_id: 6, .. })
                ),
                "current node must always stay visible at width {max_w}"
            );
            let est = estimate_fitted_breadcrumb_px(&fitted, badge_chars);
            assert!(
                est <= max_w + 1.0,
                "estimated breadcrumb width ({est:.1}px) must fit within max_bar_w ({max_w:.1}px)"
            );
        }
    }

    #[test]
    fn scope_chip_truncates_deep_paths_while_preserving_full_tooltip() {
        let deep = "src/pages/coder/sub3/sub4/sub5";
        let (display, tip) = format_scope_chip_label(Some(deep), None);
        assert_eq!(display, "folder:…/sub4/sub5");
        assert!(tip.contains(deep));

        let (both_display, both_tip) =
            format_scope_chip_label(Some(deep), Some("architecture-design-system"));
        assert!(both_display.chars().count() <= 24);
        assert!(both_tip.contains(deep));
        assert!(both_tip.contains("#architecture-design-system"));

        let (single_long_display, _) =
            format_scope_chip_label(Some("super-extremely-long-single-folder-name"), None);
        assert!(single_long_display.starts_with("folder:…/"));
        assert!(single_long_display.chars().count() <= 22);
    }
}
