pub mod layout;

use std::collections::{HashMap, HashSet};

use crate::vault::VaultIndex;

/// Stable node kind in the force-directed second-brain graph.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum NodeKind {
    File { file_id: usize, is_markdown: bool },
    Folder { rel_path: String, depth: usize },
    Tag { tag: String },
    Unresolved { key: String },
}

/// Semantic edge kind determining both physics spring length and Giấy UI stroke style.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EdgeKind {
    /// Directory containment (solid ultra-light hairline).
    FolderContains,
    /// Resolved `[[wikilink]]` (solid ink stroke; ballpoint blue when active).
    WikiLink,
    /// Unresolved `[[wikilink]]` (dashed stamp-red stroke — Giấy UI Rule #2 & #3).
    BrokenLink,
    /// `#tag` membership (dashed neutral rule stroke).
    TagLink,
}

#[derive(Clone, Debug)]
pub struct GraphNode {
    pub id: usize,
    /// Stable cross-reload key (`file:...`, `folder:...`, `tag:...`, `ghost:...`).
    pub key: String,
    pub label: String,
    pub subtitle: String,
    pub kind: NodeKind,
    pub x: f32,
    pub y: f32,
    pub vx: f32,
    pub vy: f32,
    pub radius: f32,
    pub degree: usize,
    pub broken_count: usize,
    pub pinned: bool,
}

#[derive(Clone, Debug)]
pub struct GraphEdge {
    pub source: usize,
    pub target: usize,
    pub kind: EdgeKind,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct GraphOptions {
    pub show_folders: bool,
    pub show_tags: bool,
    pub show_unresolved: bool,
    pub show_orphans: bool,
    pub show_labels: bool,
}

impl Default for GraphOptions {
    fn default() -> Self {
        Self {
            show_folders: true,
            show_tags: true,
            show_unresolved: true,
            show_orphans: true,
            show_labels: true,
        }
    }
}

/// Complete force-directed graph state + camera viewport.
#[derive(Clone, Debug)]
pub struct ForceGraph {
    pub nodes: Vec<GraphNode>,
    pub edges: Vec<GraphEdge>,
    pub adjacency: Vec<HashSet<usize>>,
    /// Camera offset in world coordinates mapped to viewport center.
    pub pan_x: f32,
    pub pan_y: f32,
    pub zoom: f32,
    /// Simulation temperature `[0.0 ..= 1.0]`. Drops to 0 when settled.
    pub alpha: f32,
    pub options: GraphOptions,
}

impl ForceGraph {
    pub fn from_vault(
        vault: &VaultIndex,
        options: GraphOptions,
        folder_filter: Option<&str>,
        tag_filter: Option<&str>,
        previous: Option<&ForceGraph>,
    ) -> Self {
        let prev_positions: HashMap<&str, (f32, f32, bool)> = previous
            .map(|g| {
                g.nodes
                    .iter()
                    .map(|n| (n.key.as_str(), (n.x, n.y, n.pinned)))
                    .collect()
            })
            .unwrap_or_default();

        let mut nodes: Vec<GraphNode> = Vec::new();
        let mut edges: Vec<GraphEdge> = Vec::new();
        let mut file_to_node: HashMap<usize, usize> = HashMap::new();
        let mut folder_to_node: HashMap<String, usize> = HashMap::new();
        let mut tag_to_node: HashMap<String, usize> = HashMap::new();
        let mut ghost_to_node: HashMap<String, usize> = HashMap::new();

        // Filter which files are included
        let included_files: HashSet<usize> = vault
            .files
            .iter()
            .filter(|f| {
                if let Some(folder) = folder_filter {
                    let prefix = format!("{folder}/");
                    if f.folder != folder && !f.folder.starts_with(&prefix) {
                        return false;
                    }
                }
                if let Some(tag) = tag_filter {
                    if !f.tags.iter().any(|t| t == tag) {
                        return false;
                    }
                }
                if !options.show_orphans && f.is_orphan() {
                    return false;
                }
                true
            })
            .map(|f| f.id)
            .collect();

        // When narrowing by tag or hiding orphans, only show folder hubs that contain matching files.
        let prune_empty_folders = tag_filter.is_some() || !options.show_orphans;
        let active_folders: HashSet<String> = if prune_empty_folders {
            let mut set = HashSet::new();
            for f in &vault.files {
                if !included_files.contains(&f.id) {
                    continue;
                }
                let mut cur = f.folder.as_str();
                while !cur.is_empty() {
                    set.insert(cur.to_string());
                    cur = match cur.rfind('/') {
                        Some(idx) => &cur[..idx],
                        None => "",
                    };
                }
            }
            set
        } else {
            HashSet::new()
        };

        // 1. Folder hub nodes
        if options.show_folders {
            for folder in &vault.folders {
                if let Some(ff) = folder_filter {
                    let prefix = format!("{ff}/");
                    if folder.rel_path != ff && !folder.rel_path.starts_with(&prefix) {
                        continue;
                    }
                }
                if prune_empty_folders && !active_folders.contains(&folder.rel_path) {
                    continue;
                }
                let id = nodes.len();
                let key = format!("folder:{}", folder.rel_path);
                let (x, y, pinned) = prev_positions
                    .get(key.as_str())
                    .copied()
                    .unwrap_or_else(|| initial_spiral_pos(id, 140.0));
                nodes.push(GraphNode {
                    id,
                    key,
                    label: folder.name.clone(),
                    subtitle: format!("{} files", folder.total_file_count),
                    kind: NodeKind::Folder {
                        rel_path: folder.rel_path.clone(),
                        depth: folder.depth,
                    },
                    x,
                    y,
                    vx: 0.0,
                    vy: 0.0,
                    radius: 8.5,
                    degree: 0,
                    broken_count: folder.broken_link_count,
                    pinned,
                });
                folder_to_node.insert(folder.rel_path.clone(), id);
            }

            // Connect nested folders to parent folder hubs
            for folder in &vault.folders {
                if !folder.parent.is_empty() {
                    if let (Some(&parent_id), Some(&child_id)) = (
                        folder_to_node.get(&folder.parent),
                        folder_to_node.get(&folder.rel_path),
                    ) {
                        edges.push(GraphEdge {
                            source: parent_id,
                            target: child_id,
                            kind: EdgeKind::FolderContains,
                        });
                    }
                }
            }
        }

        // 2. File nodes
        for file in &vault.files {
            if !included_files.contains(&file.id) {
                continue;
            }
            let id = nodes.len();
            let key = format!("file:{}", file.rel_path);
            let (x, y, pinned) = prev_positions
                .get(key.as_str())
                .copied()
                .unwrap_or_else(|| {
                    // Seed near parent folder hub if present for calmer convergence
                    if let Some(&fnode) = folder_to_node.get(&file.folder) {
                        let angle = (id as f32) * 2.3999632;
                        let r = 42.0 + ((id % 7) as f32) * 9.0;
                        (
                            nodes[fnode].x + angle.cos() * r,
                            nodes[fnode].y + angle.sin() * r,
                            false,
                        )
                    } else {
                        initial_spiral_pos(id, 90.0)
                    }
                });

            let broken = file.broken_link_count();
            nodes.push(GraphNode {
                id,
                key,
                label: if file.is_markdown {
                    file.title.clone()
                } else {
                    file.name.clone()
                },
                subtitle: file.rel_path.clone(),
                kind: NodeKind::File {
                    file_id: file.id,
                    is_markdown: file.is_markdown,
                },
                x,
                y,
                vx: 0.0,
                vy: 0.0,
                radius: 6.5,
                degree: 0,
                broken_count: broken,
                pinned,
            });
            file_to_node.insert(file.id, id);

            if options.show_folders {
                if let Some(&folder_node) = folder_to_node.get(&file.folder) {
                    edges.push(GraphEdge {
                        source: folder_node,
                        target: id,
                        kind: EdgeKind::FolderContains,
                    });
                }
            }
        }

        // 3. Tag hub nodes
        if options.show_tags {
            for (tag, file_ids) in &vault.tags {
                let matching: Vec<usize> = file_ids
                    .iter()
                    .filter_map(|fid| file_to_node.get(fid).copied())
                    .collect();
                if matching.is_empty() {
                    continue;
                }
                let id = nodes.len();
                let key = format!("tag:{tag}");
                let (x, y, pinned) = prev_positions
                    .get(key.as_str())
                    .copied()
                    .unwrap_or_else(|| initial_spiral_pos(id + 13, 190.0));
                nodes.push(GraphNode {
                    id,
                    key,
                    label: format!("#{tag}"),
                    subtitle: format!("{} notes", matching.len()),
                    kind: NodeKind::Tag { tag: tag.clone() },
                    x,
                    y,
                    vx: 0.0,
                    vy: 0.0,
                    radius: 5.5,
                    degree: 0,
                    broken_count: 0,
                    pinned,
                });
                tag_to_node.insert(tag.clone(), id);
                for fnode in matching {
                    edges.push(GraphEdge {
                        source: fnode,
                        target: id,
                        kind: EdgeKind::TagLink,
                    });
                }
            }
        }

        // 4. Resolved [[wikilinks]] & Unresolved ghost nodes (dashed!)
        let mut seen_wiki_edges: HashSet<(usize, usize)> = HashSet::new();
        for file in &vault.files {
            let Some(&src_node) = file_to_node.get(&file.id) else {
                continue;
            };
            for link in &file.outgoing_links {
                if let Some(target_file_id) = link.target_file {
                    if let Some(&dst_node) = file_to_node.get(&target_file_id) {
                        let pair = if src_node < dst_node {
                            (src_node, dst_node)
                        } else {
                            (dst_node, src_node)
                        };
                        if seen_wiki_edges.insert(pair) {
                            edges.push(GraphEdge {
                                source: src_node,
                                target: dst_node,
                                kind: EdgeKind::WikiLink,
                            });
                        }
                    }
                } else if options.show_unresolved {
                    if let Some(ukey) = &link.unresolved_key {
                        let ghost_node = if let Some(&existing) = ghost_to_node.get(ukey) {
                            existing
                        } else {
                            let id = nodes.len();
                            let key = format!("ghost:{ukey}");
                            let (x, y, pinned) = prev_positions
                                .get(key.as_str())
                                .copied()
                                .unwrap_or_else(|| {
                                    let angle = (id as f32) * 2.3999632;
                                    (
                                        nodes[src_node].x + angle.cos() * 75.0,
                                        nodes[src_node].y + angle.sin() * 75.0,
                                        false,
                                    )
                                });
                            nodes.push(GraphNode {
                                id,
                                key,
                                label: link.target.clone(),
                                subtitle: "Unresolved note (double-click to create)".to_string(),
                                kind: NodeKind::Unresolved { key: ukey.clone() },
                                x,
                                y,
                                vx: 0.0,
                                vy: 0.0,
                                radius: 6.5,
                                degree: 0,
                                broken_count: 1,
                                pinned,
                            });
                            ghost_to_node.insert(ukey.clone(), id);
                            id
                        };
                        edges.push(GraphEdge {
                            source: src_node,
                            target: ghost_node,
                            kind: EdgeKind::BrokenLink,
                        });
                    }
                }
            }
        }

        // Compute degrees & adjacency sets, and scale file node radii gently by connectivity
        let mut adjacency = vec![HashSet::new(); nodes.len()];
        for edge in &edges {
            adjacency[edge.source].insert(edge.target);
            adjacency[edge.target].insert(edge.source);
            nodes[edge.source].degree += 1;
            nodes[edge.target].degree += 1;
        }
        for node in &mut nodes {
            if let NodeKind::File { is_markdown, .. } = node.kind {
                let base = if is_markdown { 6.5 } else { 5.5 };
                node.radius = (base + (node.degree as f32).sqrt() * 2.2).min(15.0);
            }
        }

        let (pan_x, pan_y, zoom) = previous
            .map(|g| (g.pan_x, g.pan_y, g.zoom))
            .unwrap_or((0.0, 0.0, 1.0));

        let mut graph = Self {
            nodes,
            edges,
            adjacency,
            pan_x,
            pan_y,
            zoom,
            alpha: 1.0,
            options,
        };

        // Pre-warm layout slightly on initial creation so first painted frame is immediately legible.
        // An empty graph stays settled immediately so background ticks never spin at 60fps.
        if graph.nodes.is_empty() {
            graph.alpha = 0.0;
        } else if previous.is_none() {
            for _ in 0..85 {
                graph.step();
            }
            graph.alpha = 0.45;
        } else {
            graph.alpha = 0.65;
        }

        graph
    }

    pub fn node_for_file(&self, file_id: usize) -> Option<usize> {
        self.nodes.iter().position(|n| {
            matches!(n.kind, NodeKind::File { file_id: fid, .. } if fid == file_id)
        })
    }

    pub fn are_neighbors(&self, a: usize, b: usize) -> bool {
        a == b
            || self
                .adjacency
                .get(a)
                .is_some_and(|neighbors| neighbors.contains(&b))
    }
}

fn initial_spiral_pos(index: usize, scale: f32) -> (f32, f32, bool) {
    let i = (index as f32) + 1.0;
    let angle = i * 2.3999632; // golden angle
    let r = scale * (i / 6.0).sqrt();
    (angle.cos() * r, angle.sin() * r, false)
}
