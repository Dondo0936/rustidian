pub mod layout;

pub use layout::BranchTerritory;

use std::collections::{HashMap, HashSet};
use std::f32::consts::{FRAC_PI_2, PI, TAU};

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
    /// Hierarchy depth: 0 = top-level folder (or root file / tag / unresolved),
    /// 1 = child folder, etc.; files inside a folder = `parent_folder_depth + 1`.
    pub depth: usize,
    /// Total files inside folder subtree for `NodeKind::Folder`; `0` for others.
    pub subtree_count: usize,
    /// Immediate subfolder count for `NodeKind::Folder`; `0` for others.
    pub direct_child_folders: usize,
    /// Immediate direct file count for `NodeKind::Folder`; `0` for others.
    pub direct_child_files: usize,
    /// Immediate parent folder node index for folders & files inside folders;
    /// `None` for depth-0 folders, root files, tags, and unresolved nodes.
    pub parent_node: Option<usize>,
    /// Depth-0 ancestor folder node index owning this node (including depth-0 folder itself);
    /// `None` for root files, tags, and unresolved nodes.
    pub top_branch_node: Option<usize>,
}

#[derive(Clone, Debug)]
pub struct GraphEdge {
    pub source: usize,
    pub target: usize,
    pub kind: EdgeKind,
    /// Source parent folder depth for `EdgeKind::FolderContains`; `0` otherwise.
    pub depth: usize,
    /// `true` when `EdgeKind::FolderContains` connects parent folder -> child subfolder;
    /// `false` for folder -> leaf file or other edge kinds.
    pub is_folder_to_folder: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct GraphOptions {
    pub show_folders: bool,
    pub show_tags: bool,
    pub show_unresolved: bool,
    pub show_orphans: bool,
    pub show_labels: bool,
    pub show_zones: bool,
}

impl Default for GraphOptions {
    fn default() -> Self {
        Self {
            show_folders: true,
            show_tags: true,
            show_unresolved: true,
            show_orphans: true,
            show_labels: true,
            show_zones: true,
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

        // Rebase folder depth when scoped to a nested folder so the scoped root acts as depth-0.
        let base_depth = folder_filter
            .map(|ff| ff.trim_matches('/').matches('/').count())
            .unwrap_or(0);

        // 1. Folder hub nodes (sorted by depth then path so parents always precede children)
        let mut folder_angles: HashMap<usize, f32> = HashMap::new();
        if options.show_folders {
            let mut included_folders: Vec<(&crate::vault::FolderEntry, usize)> = Vec::new();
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
                let depth = folder.depth.saturating_sub(base_depth);
                included_folders.push((folder, depth));
            }
            included_folders.sort_by(|(a, da), (b, db)| {
                da.cmp(db).then_with(|| a.rel_path.cmp(&b.rel_path))
            });

            let depth0_count = included_folders.iter().filter(|(_, d)| *d == 0).count();
            let mut subfolder_counts_by_parent: HashMap<&str, usize> = HashMap::new();
            for &(folder, depth) in &included_folders {
                if depth > 0 && !folder.parent.is_empty() {
                    *subfolder_counts_by_parent
                        .entry(folder.parent.as_str())
                        .or_insert(0) += 1;
                }
            }

            let mut depth0_index = 0usize;
            let mut placed_subfolders: HashMap<usize, usize> = HashMap::new();

            for (folder, depth) in included_folders {
                let id = nodes.len();
                let key = format!("folder:{}", folder.rel_path);
                let parent_node = if depth == 0 || folder.parent.is_empty() {
                    None
                } else {
                    folder_to_node.get(&folder.parent).copied()
                };
                let top_branch_node = if depth == 0 {
                    Some(id)
                } else {
                    parent_node.and_then(|p| nodes[p].top_branch_node)
                };

                let (x, y, pinned, angle) = if depth == 0 {
                    let k = depth0_index;
                    depth0_index += 1;
                    let seeded_angle = (k as f32) * TAU / (depth0_count.max(1) as f32) - FRAC_PI_2;
                    let ring_r = 160.0 + (depth0_count as f32) * 18.0;
                    if let Some(&(px, py, pinned)) = prev_positions.get(key.as_str()) {
                        let a = if px.abs() > 1e-3 || py.abs() > 1e-3 {
                            py.atan2(px)
                        } else {
                            seeded_angle
                        };
                        (px, py, pinned, a)
                    } else {
                        (
                            seeded_angle.cos() * ring_r,
                            seeded_angle.sin() * ring_r,
                            false,
                            seeded_angle,
                        )
                    }
                } else if let Some(pid) = parent_node {
                    let parent_x = nodes[pid].x;
                    let parent_y = nodes[pid].y;
                    let parent_angle = folder_angles.get(&pid).copied().unwrap_or(0.0);
                    let sibling_total = subfolder_counts_by_parent
                        .get(folder.parent.as_str())
                        .copied()
                        .unwrap_or(1);
                    let sibling_idx = {
                        let count = placed_subfolders.entry(pid).or_insert(0);
                        let cur = *count;
                        *count += 1;
                        cur
                    };
                    let spread = if depth == 1 {
                        ((sibling_total.saturating_sub(1) as f32) * 0.48).min(PI * 0.72)
                    } else {
                        ((sibling_total.saturating_sub(1) as f32) * 0.42).min(PI * 0.62)
                    };
                    let t = if sibling_total <= 1 {
                        0.0
                    } else {
                        (sibling_idx as f32) / ((sibling_total - 1) as f32) - 0.5
                    };
                    let seeded_angle = parent_angle + t * spread;
                    let radial_dist = match depth {
                        1 => 115.0,
                        2 => 80.0,
                        _ => 60.0,
                    };
                    if let Some(&(px, py, pinned)) = prev_positions.get(key.as_str()) {
                        let dx = px - parent_x;
                        let dy = py - parent_y;
                        let a = if dx.abs() > 1e-3 || dy.abs() > 1e-3 {
                            dy.atan2(dx)
                        } else {
                            seeded_angle
                        };
                        (px, py, pinned, a)
                    } else {
                        (
                            parent_x + seeded_angle.cos() * radial_dist,
                            parent_y + seeded_angle.sin() * radial_dist,
                            false,
                            seeded_angle,
                        )
                    }
                } else {
                    let (px, py, pinned) = prev_positions
                        .get(key.as_str())
                        .copied()
                        .unwrap_or_else(|| initial_spiral_pos(id, 140.0));
                    (px, py, pinned, py.atan2(px))
                };

                let radius = folder_radius(depth, folder.total_file_count);
                nodes.push(GraphNode {
                    id,
                    key,
                    label: folder.name.clone(),
                    subtitle: format!("{} files", folder.total_file_count),
                    kind: NodeKind::Folder {
                        rel_path: folder.rel_path.clone(),
                        depth,
                    },
                    x,
                    y,
                    vx: 0.0,
                    vy: 0.0,
                    radius,
                    degree: 0,
                    broken_count: folder.broken_link_count,
                    pinned,
                    depth,
                    subtree_count: folder.total_file_count,
                    direct_child_folders: 0,
                    direct_child_files: 0,
                    parent_node,
                    top_branch_node,
                });
                folder_to_node.insert(folder.rel_path.clone(), id);
                folder_angles.insert(id, angle);

                if let Some(pid) = parent_node {
                    nodes[pid].direct_child_folders += 1;
                    let parent_depth = nodes[pid].depth;
                    edges.push(GraphEdge {
                        source: pid,
                        target: id,
                        kind: EdgeKind::FolderContains,
                        depth: parent_depth,
                        is_folder_to_folder: true,
                    });
                }
            }
        }

        // Precompute direct file counts per folder so leaf files orbit cleanly around their parent.
        let mut direct_files_by_folder: HashMap<&str, usize> = HashMap::new();
        for file in &vault.files {
            if included_files.contains(&file.id) && !file.folder.is_empty() {
                *direct_files_by_folder
                    .entry(file.folder.as_str())
                    .or_insert(0) += 1;
            }
        }
        let mut placed_files: HashMap<usize, usize> = HashMap::new();

        // 2. File nodes
        for file in &vault.files {
            if !included_files.contains(&file.id) {
                continue;
            }
            let id = nodes.len();
            let key = format!("file:{}", file.rel_path);
            let parent_node = if options.show_folders {
                folder_to_node.get(&file.folder).copied()
            } else {
                None
            };
            let depth = parent_node.map(|p| nodes[p].depth + 1).unwrap_or(0);
            let top_branch_node = parent_node.and_then(|p| nodes[p].top_branch_node);

            let (x, y, pinned) = prev_positions
                .get(key.as_str())
                .copied()
                .unwrap_or_else(|| {
                    // Orbit direct leaf files tightly around their parent folder hub
                    if let Some(fnode) = parent_node {
                        let file_total = direct_files_by_folder
                            .get(file.folder.as_str())
                            .copied()
                            .unwrap_or(1);
                        let file_idx = {
                            let count = placed_files.entry(fnode).or_insert(0);
                            let cur = *count;
                            *count += 1;
                            cur
                        };
                        let base_angle = folder_angles.get(&fnode).copied().unwrap_or(0.0);
                        let ring = (file_idx / 12) as f32;
                        let count_in_ring = file_total.min(12).max(1);
                        let angle = base_angle
                            + (file_idx as f32) * TAU / (count_in_ring as f32)
                            + ring * 0.35;
                        let orbit_r = nodes[fnode].radius
                            + 36.0
                            + ring * 22.0
                            + ((file_idx % 3) as f32) * 3.5;
                        (
                            nodes[fnode].x + angle.cos() * orbit_r,
                            nodes[fnode].y + angle.sin() * orbit_r,
                            false,
                        )
                    } else {
                        initial_spiral_pos(id, 65.0)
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
                radius: if file.is_markdown { 4.8 } else { 4.4 },
                degree: 0,
                broken_count: broken,
                pinned,
                depth,
                subtree_count: 0,
                direct_child_folders: 0,
                direct_child_files: 0,
                parent_node,
                top_branch_node,
            });
            file_to_node.insert(file.id, id);

            if let Some(folder_node) = parent_node {
                nodes[folder_node].direct_child_files += 1;
                let parent_depth = nodes[folder_node].depth;
                edges.push(GraphEdge {
                    source: folder_node,
                    target: id,
                    kind: EdgeKind::FolderContains,
                    depth: parent_depth,
                    is_folder_to_folder: false,
                });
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
                    depth: 0,
                    subtree_count: 0,
                    direct_child_folders: 0,
                    direct_child_files: 0,
                    parent_node: None,
                    top_branch_node: None,
                });
                tag_to_node.insert(tag.clone(), id);
                for fnode in matching {
                    edges.push(GraphEdge {
                        source: fnode,
                        target: id,
                        kind: EdgeKind::TagLink,
                        depth: 0,
                        is_folder_to_folder: false,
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
                                depth: 0,
                                is_folder_to_folder: false,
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
                                radius: 6.0,
                                degree: 0,
                                broken_count: 1,
                                pinned,
                                depth: 0,
                                subtree_count: 0,
                                direct_child_folders: 0,
                                direct_child_files: 0,
                                parent_node: None,
                                top_branch_node: None,
                            });
                            ghost_to_node.insert(ukey.clone(), id);
                            id
                        };
                        edges.push(GraphEdge {
                            source: src_node,
                            target: ghost_node,
                            kind: EdgeKind::BrokenLink,
                            depth: 0,
                            is_folder_to_folder: false,
                        });
                    }
                }
            }
        }

        // Compute degrees & adjacency sets, and scale compact leaf file radii gently by connectivity
        let mut adjacency = vec![HashSet::new(); nodes.len()];
        for edge in &edges {
            adjacency[edge.source].insert(edge.target);
            adjacency[edge.target].insert(edge.source);
            nodes[edge.source].degree += 1;
            nodes[edge.target].degree += 1;
        }
        for node in &mut nodes {
            if let NodeKind::File { is_markdown, .. } = node.kind {
                let base = if is_markdown { 4.8 } else { 4.4 };
                node.radius = (base + (node.degree as f32).sqrt() * 0.9).min(8.2);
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

    /// Walks `parent_node` up to the depth-0 folder and returns `[depth0_folder, ..., parent, node_id]`.
    /// Guarded against out-of-bounds indices and cycles.
    pub fn ancestor_chain(&self, node_id: usize) -> Vec<usize> {
        if node_id >= self.nodes.len() {
            return Vec::new();
        }
        let mut chain = Vec::new();
        let mut visited = HashSet::new();
        let mut cur = node_id;
        while cur < self.nodes.len() && visited.insert(cur) {
            chain.push(cur);
            match self.nodes[cur].parent_node {
                Some(parent) => cur = parent,
                None => break,
            }
        }
        chain.reverse();
        chain
    }

    /// Returns all node IDs whose `parent_node == Some(node_id)`.
    pub fn immediate_children(&self, node_id: usize) -> Vec<usize> {
        if node_id >= self.nodes.len() {
            return Vec::new();
        }
        self.nodes
            .iter()
            .enumerate()
            .filter_map(|(idx, n)| (n.parent_node == Some(node_id)).then_some(idx))
            .collect()
    }

    /// Returns `true` when `(src, dst)` or `(dst, src)` is a consecutive pair in `chain`.
    pub fn is_on_ancestor_edge(&self, chain: &[usize], src: usize, dst: usize) -> bool {
        chain
            .windows(2)
            .any(|w| (w[0] == src && w[1] == dst) || (w[0] == dst && w[1] == src))
    }
}

fn folder_radius(depth: usize, total_file_count: usize) -> f32 {
    let count_sqrt = (total_file_count as f32).sqrt();
    match depth {
        0 => 14.5 + count_sqrt.min(9.0) * 0.8,
        1 => 10.5 + count_sqrt.min(6.0) * 0.45,
        2 => 8.2 + count_sqrt.min(4.0) * 0.3,
        _ => 6.8,
    }
}

fn initial_spiral_pos(index: usize, scale: f32) -> (f32, f32, bool) {
    let i = (index as f32) + 1.0;
    let angle = i * 2.3999632; // golden angle
    let r = scale * (i / 6.0).sqrt();
    (angle.cos() * r, angle.sin() * r, false)
}
