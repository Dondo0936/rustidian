use std::collections::HashMap;

use super::{EdgeKind, ForceGraph, GraphNode, NodeKind};

/// Padded Paper Desk Territory convex hull surrounding a depth-0 top-level folder branch.
#[derive(Clone, Debug)]
pub struct BranchTerritory {
    pub folder_node_id: usize,
    pub folder_rel_path: String,
    pub label: String,
    pub file_count: usize,
    pub hull: Vec<(f32, f32)>,
    pub label_anchor: (f32, f32),
}

impl ForceGraph {
    /// Returns `true` when kinetic temperature has decayed enough to stop background animation ticks.
    pub fn is_settled(&self) -> bool {
        self.nodes.is_empty() || self.alpha < 0.008
    }

    /// Re-energizes physics simulation (e.g., when user presses `R` or drags a node).
    pub fn reheat(&mut self, energy: f32) {
        if self.nodes.is_empty() {
            self.alpha = 0.0;
            return;
        }
        self.alpha = self.alpha.max(energy.clamp(0.05, 1.0));
    }

    /// Advances the pure-Rust force-directed layout by one damped physics tick.
    pub fn step(&mut self) {
        let n = self.nodes.len();
        if n == 0 {
            self.alpha = 0.0;
            return;
        }
        if self.is_settled() {
            return;
        }

        let mut fx = vec![0.0f32; n];
        let mut fy = vec![0.0f32; n];

        // 1. Pairwise Coulomb repulsion (softened to prevent singularities, boosted between depth-0 hubs)
        let repulsion = 4_800.0f32;
        for i in 0..n {
            let xi = self.nodes[i].x;
            let yi = self.nodes[i].y;
            if !xi.is_finite() || !yi.is_finite() {
                continue;
            }
            let wi = node_mass(&self.nodes[i]);
            let is_depth0_i = is_depth0_folder(&self.nodes[i]);

            for j in (i + 1)..n {
                let xj = self.nodes[j].x;
                let yj = self.nodes[j].y;
                if !xj.is_finite() || !yj.is_finite() {
                    continue;
                }
                let mut dx = xi - xj;
                let mut dy = yi - yj;
                let mut dist_sq = dx * dx + dy * dy;
                if dist_sq < 1.0 {
                    // Deterministic tiny jitter so coincident nodes separate cleanly
                    let angle = ((i * 31 + j * 17) as f32) * 0.71;
                    dx = angle.cos();
                    dy = angle.sin();
                    dist_sq = 1.0;
                }

                let is_depth0_j = is_depth0_folder(&self.nodes[j]);
                let both_depth0 = is_depth0_i && is_depth0_j;

                // Cap long-range O(N^2) influence for large graphs (wider cutoff for depth-0 territories)
                let max_dist_sq = if both_depth0 { 1_200_000.0 } else { 420_000.0 };
                if dist_sq > max_dist_sq {
                    continue;
                }

                let dist = dist_sq.sqrt();
                let wj = node_mass(&self.nodes[j]);
                let pair_mult = if both_depth0 { 2.2 } else { 1.0 };
                let force = (repulsion * wi * wj * pair_mult) / (dist_sq + 180.0);
                let ux = (dx / dist) * force;
                let uy = (dy / dist) * force;

                fx[i] += ux;
                fy[i] += uy;
                fx[j] -= ux;
                fy[j] -= uy;
            }
        }

        // 2. Hooke's law spring attraction per semantic edge kind & hierarchy depth
        for edge in &self.edges {
            let s = edge.source;
            let t = edge.target;
            if s >= n || t >= n {
                continue;
            }
            let dx = self.nodes[t].x - self.nodes[s].x;
            let dy = self.nodes[t].y - self.nodes[s].y;
            if !dx.is_finite() || !dy.is_finite() {
                continue;
            }
            let dist = (dx * dx + dy * dy).sqrt().max(0.01);

            let (ideal_len, stiffness) = match edge.kind {
                EdgeKind::FolderContains => {
                    if edge.is_folder_to_folder {
                        match edge.depth {
                            0 => (115.0, 0.068),
                            1 => (78.0, 0.074),
                            _ => (58.0, 0.078),
                        }
                    } else {
                        (40.0 + self.nodes[s].radius * 1.15, 0.085)
                    }
                }
                EdgeKind::WikiLink => (112.0, 0.062),
                EdgeKind::BrokenLink => (86.0, 0.055),
                EdgeKind::TagLink => (135.0, 0.028),
            };

            let stretch = dist - ideal_len;
            let force = stretch * stiffness;
            let ux = (dx / dist) * force;
            let uy = (dy / dist) * force;

            fx[s] += ux;
            fy[s] += uy;
            fx[t] -= ux;
            fy[t] -= uy;
        }

        // 3. Soft radial gravity toward origin so disconnected islands remain framed
        let gravity = 0.014f32;
        for i in 0..n {
            if self.nodes[i].x.is_finite() && self.nodes[i].y.is_finite() {
                fx[i] -= self.nodes[i].x * gravity;
                fy[i] -= self.nodes[i].y * gravity;
            }
        }

        // 4. Damped velocity integration with speed clamp
        let damping = 0.84f32;
        let max_step = 26.0f32 * self.alpha.max(0.25);
        for i in 0..n {
            let node = &mut self.nodes[i];
            if node.pinned {
                node.vx = 0.0;
                node.vy = 0.0;
                continue;
            }
            if !fx[i].is_finite() || !fy[i].is_finite() {
                node.vx = 0.0;
                node.vy = 0.0;
                continue;
            }
            node.vx = (node.vx + fx[i] * self.alpha) * damping;
            node.vy = (node.vy + fy[i] * self.alpha) * damping;

            let speed = (node.vx * node.vx + node.vy * node.vy).sqrt();
            if speed > max_step {
                let scale = max_step / speed;
                node.vx *= scale;
                node.vy *= scale;
            }

            if node.vx.is_finite() && node.vy.is_finite() {
                node.x += node.vx;
                node.y += node.vy;
            }
        }

        // Cool simulation smoothly
        self.alpha *= 0.986;
        if self.alpha < 0.008 {
            self.alpha = 0.0;
        }
    }

    /// Computes Paper Desk Territory convex hulls for every depth-0 top-level folder branch.
    pub fn compute_branch_territories(&self) -> Vec<BranchTerritory> {
        let mut by_branch: HashMap<usize, Vec<&GraphNode>> = HashMap::new();
        for node in &self.nodes {
            if let Some(branch_id) = node.top_branch_node {
                by_branch.entry(branch_id).or_default().push(node);
            }
        }

        let mut territories = Vec::new();
        for (idx, node) in self.nodes.iter().enumerate() {
            let NodeKind::Folder { rel_path, .. } = &node.kind else {
                continue;
            };
            if node.depth != 0 {
                continue;
            }
            let Some(members) = by_branch.get(&idx) else {
                continue;
            };

            let mut padded_points: Vec<(f32, f32)> = Vec::with_capacity(members.len() * 4);
            for member in members {
                if !member.x.is_finite() || !member.y.is_finite() {
                    continue;
                }
                let pad = member.radius.max(0.0) + 24.0;
                if !pad.is_finite() {
                    continue;
                }
                padded_points.push((member.x - pad, member.y - pad));
                padded_points.push((member.x + pad, member.y - pad));
                padded_points.push((member.x + pad, member.y + pad));
                padded_points.push((member.x - pad, member.y + pad));
            }

            let hull = convex_hull_ccw(padded_points);
            if hull.len() < 3 {
                continue;
            }

            let min_y = hull.iter().map(|p| p.1).fold(f32::INFINITY, f32::min);
            let max_y = hull.iter().map(|p| p.1).fold(f32::NEG_INFINITY, f32::max);
            let top_band = ((max_y - min_y) * 0.15).clamp(1.0, 24.0);
            let min_x_near_top = hull
                .iter()
                .filter(|p| p.1 <= min_y + top_band)
                .map(|p| p.0)
                .fold(f32::INFINITY, f32::min);

            if !min_x_near_top.is_finite() || !min_y.is_finite() {
                continue;
            }

            territories.push(BranchTerritory {
                folder_node_id: idx,
                folder_rel_path: rel_path.clone(),
                label: node.label.clone(),
                file_count: node.subtree_count,
                hull,
                label_anchor: (min_x_near_top, min_y),
            });
        }

        territories
    }

    /// Converts world coordinates `(wx, wy)` to viewport-local pixel coordinates.
    pub fn world_to_screen(&self, wx: f32, wy: f32, width: f32, height: f32) -> (f32, f32) {
        let sx = (wx - self.pan_x) * self.zoom + width * 0.5;
        let sy = (wy - self.pan_y) * self.zoom + height * 0.5;
        (sx, sy)
    }

    /// Converts viewport-local pixel coordinates `(sx, sy)` to world coordinates.
    pub fn screen_to_world(&self, sx: f32, sy: f32, width: f32, height: f32) -> (f32, f32) {
        let zoom = self.zoom.max(0.01);
        let wx = (sx - width * 0.5) / zoom + self.pan_x;
        let wy = (sy - height * 0.5) / zoom + self.pan_y;
        (wx, wy)
    }

    /// Zooms smoothly keeping the world point under cursor `(sx, sy)` stationary.
    pub fn zoom_at(&mut self, factor: f32, sx: f32, sy: f32, width: f32, height: f32) {
        if !factor.is_finite() || factor <= 0.0 {
            return;
        }
        let (wx_before, wy_before) = self.screen_to_world(sx, sy, width, height);
        self.zoom = (self.zoom * factor).clamp(0.22, 3.2);
        let (wx_after, wy_after) = self.screen_to_world(sx, sy, width, height);
        self.pan_x += wx_before - wx_after;
        self.pan_y += wy_before - wy_after;
    }

    /// Centers and scales the camera to fit every node inside `(width, height)`.
    pub fn fit_to_viewport(&mut self, width: f32, height: f32) {
        if self.nodes.is_empty() || width < 40.0 || height < 40.0 {
            self.pan_x = 0.0;
            self.pan_y = 0.0;
            self.zoom = 1.0;
            return;
        }

        let mut min_x = f32::MAX;
        let mut max_x = f32::MIN;
        let mut min_y = f32::MAX;
        let mut max_y = f32::MIN;

        for node in &self.nodes {
            if !node.x.is_finite() || !node.y.is_finite() {
                continue;
            }
            let pad = node.radius.max(8.0) + 32.0;
            min_x = min_x.min(node.x - pad);
            max_x = max_x.max(node.x + pad);
            min_y = min_y.min(node.y - pad);
            max_y = max_y.max(node.y + pad);
        }

        if min_x > max_x || min_y > max_y {
            self.pan_x = 0.0;
            self.pan_y = 0.0;
            self.zoom = 1.0;
            return;
        }

        let span_x = (max_x - min_x).max(160.0);
        let span_y = (max_y - min_y).max(160.0);
        self.pan_x = (min_x + max_x) * 0.5;
        self.pan_y = (min_y + max_y) * 0.5;

        let margin = 0.80;
        let zx = (width * margin) / span_x;
        let zy = (height * margin) / span_y;
        self.zoom = zx.min(zy).clamp(0.32, 1.45);
    }

    /// Hit-tests viewport-local coordinates against all nodes (returns top-most match).
    pub fn hit_test(&self, sx: f32, sy: f32, width: f32, height: f32) -> Option<usize> {
        let (wx, wy) = self.screen_to_world(sx, sy, width, height);
        let min_hit_world = 14.0 / self.zoom.max(0.25);

        let mut best: Option<(usize, f32)> = None;
        for node in &self.nodes {
            let dx = wx - node.x;
            let dy = wy - node.y;
            let dist = (dx * dx + dy * dy).sqrt();
            let hit_r = node.radius.max(min_hit_world);
            if dist <= hit_r {
                if best.is_none_or(|(_, best_d)| dist < best_d) {
                    best = Some((node.id, dist));
                }
            }
        }
        best.map(|(id, _)| id)
    }
}

fn node_mass(node: &GraphNode) -> f32 {
    match node.kind {
        NodeKind::Folder { .. } => match node.depth {
            0 => 3.2,
            1 => 1.8,
            _ => 1.2,
        },
        NodeKind::File { .. } => 0.95,
        NodeKind::Tag { .. } | NodeKind::Unresolved { .. } => 0.85,
    }
}

fn is_depth0_folder(node: &GraphNode) -> bool {
    matches!(node.kind, NodeKind::Folder { .. }) && node.depth == 0
}

fn cross_2d(o: (f32, f32), a: (f32, f32), b: (f32, f32)) -> f64 {
    (a.0 as f64 - o.0 as f64) * (b.1 as f64 - o.1 as f64)
        - (a.1 as f64 - o.1 as f64) * (b.0 as f64 - o.0 as f64)
}

/// Andrew's monotone chain 2D convex hull (CCW, deduped, finite-checked).
fn convex_hull_ccw(points: Vec<(f32, f32)>) -> Vec<(f32, f32)> {
    let mut pts: Vec<(f32, f32)> = points
        .into_iter()
        .filter(|(x, y)| x.is_finite() && y.is_finite())
        .collect();
    if pts.len() <= 1 {
        return pts;
    }

    pts.sort_by(|a, b| a.0.total_cmp(&b.0).then_with(|| a.1.total_cmp(&b.1)));
    pts.dedup_by(|a, b| (a.0 - b.0).abs() < 1e-4 && (a.1 - b.1).abs() < 1e-4);
    if pts.len() <= 2 {
        return pts;
    }

    let mut lower: Vec<(f32, f32)> = Vec::with_capacity(pts.len());
    for &p in &pts {
        while lower.len() >= 2 && cross_2d(lower[lower.len() - 2], lower[lower.len() - 1], p) <= 0.0
        {
            lower.pop();
        }
        lower.push(p);
    }

    let mut upper: Vec<(f32, f32)> = Vec::with_capacity(pts.len());
    for &p in pts.iter().rev() {
        while upper.len() >= 2 && cross_2d(upper[upper.len() - 2], upper[upper.len() - 1], p) <= 0.0
        {
            upper.pop();
        }
        upper.push(p);
    }

    lower.pop();
    upper.pop();
    lower.extend(upper);
    lower
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::path::PathBuf;
    use std::time::{SystemTime, UNIX_EPOCH};

    use super::*;
    use crate::graph::GraphOptions;
    use crate::vault::VaultIndex;

    fn make_temp_vault(tag: &str) -> PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!(
            "rustidian_graph_test_{}_{}_{}",
            tag,
            std::process::id(),
            nanos
        ));
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn signed_area_2d(poly: &[(f32, f32)]) -> f64 {
        let mut area = 0.0f64;
        for i in 0..poly.len() {
            let (x1, y1) = poly[i];
            let (x2, y2) = poly[(i + 1) % poly.len()];
            area += (x1 as f64) * (y2 as f64) - (x2 as f64) * (y1 as f64);
        }
        area * 0.5
    }

    #[test]
    fn force_graph_converges_and_stays_finite() {
        let sample = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("sample-vault");
        let vault = VaultIndex::scan(&sample).unwrap();
        let mut graph = ForceGraph::from_vault(&vault, GraphOptions::default(), None, None, None);

        assert!(!graph.nodes.is_empty());
        assert!(!graph.edges.is_empty());
        assert!(graph.options.show_zones);

        for _ in 0..450 {
            graph.step();
        }
        assert!(graph.is_settled(), "simulation should settle cleanly");
        for node in &graph.nodes {
            assert!(node.x.is_finite() && node.y.is_finite());
        }

        graph.fit_to_viewport(960.0, 640.0);
        assert!(graph.zoom >= 0.32 && graph.zoom <= 1.45);
    }

    #[test]
    fn screen_and_world_transforms_invert() {
        let mut graph = ForceGraph {
            nodes: vec![],
            edges: vec![],
            adjacency: vec![],
            pan_x: 42.0,
            pan_y: -18.0,
            zoom: 1.5,
            alpha: 0.0,
            options: GraphOptions::default(),
        };
        let (sx, sy) = graph.world_to_screen(120.0, -55.0, 800.0, 600.0);
        let (wx, wy) = graph.screen_to_world(sx, sy, 800.0, 600.0);
        assert!((wx - 120.0).abs() < 0.01);
        assert!((wy + 55.0).abs() < 0.01);

        graph.zoom_at(1.25, sx, sy, 800.0, 600.0);
        let (wx2, wy2) = graph.screen_to_world(sx, sy, 800.0, 600.0);
        assert!((wx2 - 120.0).abs() < 0.01);
        assert!((wy2 + 55.0).abs() < 0.01);

        // Non-finite or non-positive zoom factors are ignored safely
        let prev_zoom = graph.zoom;
        let prev_pan = (graph.pan_x, graph.pan_y);
        graph.zoom_at(f32::NAN, sx, sy, 800.0, 600.0);
        graph.zoom_at(f32::INFINITY, sx, sy, 800.0, 600.0);
        graph.zoom_at(0.0, sx, sy, 800.0, 600.0);
        graph.zoom_at(-1.0, sx, sy, 800.0, 600.0);
        assert_eq!(graph.zoom, prev_zoom);
        assert_eq!((graph.pan_x, graph.pan_y), prev_pan);
    }

    #[test]
    fn empty_and_filtered_out_graphs_stay_settled_and_prune_empty_folders() {
        let sample = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("sample-vault");
        let vault = VaultIndex::scan(&sample).unwrap();

        let mut empty = ForceGraph::from_vault(
            &vault,
            GraphOptions::default(),
            None,
            Some("nonexistent-tag-xyz"),
            None,
        );
        assert!(empty.nodes.is_empty());
        assert!(empty.is_settled(), "empty graph must start settled");
        assert!(empty.compute_branch_territories().is_empty());
        assert!(empty.ancestor_chain(0).is_empty());
        assert!(empty.immediate_children(0).is_empty());
        empty.reheat(0.85);
        assert!(empty.is_settled(), "reheating empty graph must remain settled");
        empty.fit_to_viewport(800.0, 600.0);
        assert_eq!(empty.zoom, 1.0);

        // Filtering by a tag should omit folders with zero matching files
        let rust_graph = ForceGraph::from_vault(
            &vault,
            GraphOptions::default(),
            None,
            Some("rust"),
            None,
        );
        for node in &rust_graph.nodes {
            if let NodeKind::Folder { rel_path, .. } = &node.kind {
                let prefix = format!("{rel_path}/");
                let has_rust = vault.files.iter().any(|f| {
                    (f.folder == *rel_path || f.folder.starts_with(&prefix))
                        && f.tags.iter().any(|t| t == "rust")
                });
                assert!(
                    has_rust,
                    "folder {rel_path} should not appear when it has no #rust files"
                );
            }
        }
    }

    #[test]
    fn graduated_radii_and_hierarchy_queries_work_across_deep_nesting() {
        let root = make_temp_vault("hierarchy");
        fs::create_dir_all(root.join("src/pages/coder/sub3/sub4/sub5")).unwrap();
        fs::create_dir_all(root.join("src/utils")).unwrap();
        fs::write(root.join("README.md"), "# Root\n").unwrap();
        fs::write(root.join("src/index.md"), "# Index\n[[bill]]\n").unwrap();
        fs::write(root.join("src/pages/home.md"), "# Home\n").unwrap();
        fs::write(root.join("src/pages/coder/bill.md"), "# Bill\n").unwrap();
        fs::write(
            root.join("src/pages/coder/sub3/sub4/sub5/leaf.md"),
            "# Deep Leaf\n",
        )
        .unwrap();
        fs::write(root.join("src/utils/helper.txt"), "plain text").unwrap();

        let vault = VaultIndex::scan(&root).unwrap();
        let mut graph = ForceGraph::from_vault(&vault, GraphOptions::default(), None, None, None);

        let find_folder = |rel: &str| {
            graph
                .nodes
                .iter()
                .position(|n| matches!(&n.kind, NodeKind::Folder { rel_path, .. } if rel_path == rel))
                .unwrap_or_else(|| panic!("missing folder {rel}"))
        };
        let find_file = |rel: &str| {
            graph
                .nodes
                .iter()
                .position(|n| n.key == format!("file:{rel}"))
                .unwrap_or_else(|| panic!("missing file {rel}"))
        };

        let src_id = find_folder("src");
        let pages_id = find_folder("src/pages");
        let utils_id = find_folder("src/utils");
        let coder_id = find_folder("src/pages/coder");
        let sub3_id = find_folder("src/pages/coder/sub3");
        let sub5_id = find_folder("src/pages/coder/sub3/sub4/sub5");
        let bill_id = find_file("src/pages/coder/bill.md");
        let deep_leaf_id = find_file("src/pages/coder/sub3/sub4/sub5/leaf.md");
        let root_readme_id = find_file("README.md");

        // Graduated radii: depth 0 > depth 1 > depth 2 > depth 3+ and leaf files
        assert!(graph.nodes[src_id].radius > graph.nodes[pages_id].radius);
        assert!(graph.nodes[pages_id].radius > graph.nodes[coder_id].radius);
        assert!(graph.nodes[coder_id].radius > graph.nodes[sub3_id].radius);
        assert!(graph.nodes[coder_id].radius > graph.nodes[bill_id].radius);
        assert_eq!(graph.nodes[sub3_id].radius, 6.8);
        assert!(graph.nodes[bill_id].radius <= 8.2);

        // Depths, subtree_count, direct_child_folders, direct_child_files, parent_node, top_branch_node
        assert_eq!(graph.nodes[src_id].depth, 0);
        assert_eq!(graph.nodes[pages_id].depth, 1);
        assert_eq!(graph.nodes[coder_id].depth, 2);
        assert_eq!(graph.nodes[bill_id].depth, 3);
        assert_eq!(graph.nodes[sub5_id].depth, 5);
        assert_eq!(graph.nodes[deep_leaf_id].depth, 6);
        assert_eq!(graph.nodes[root_readme_id].depth, 0);

        assert_eq!(graph.nodes[src_id].subtree_count, 5);
        assert_eq!(graph.nodes[src_id].direct_child_folders, 2);
        assert_eq!(graph.nodes[src_id].direct_child_files, 1);
        assert_eq!(graph.nodes[src_id].parent_node, None);
        assert_eq!(graph.nodes[src_id].top_branch_node, Some(src_id));
        assert_eq!(graph.nodes[deep_leaf_id].top_branch_node, Some(src_id));
        assert_eq!(graph.nodes[root_readme_id].parent_node, None);
        assert_eq!(graph.nodes[root_readme_id].top_branch_node, None);

        // Edge metadata
        assert!(graph.edges.iter().any(|e| {
            e.source == src_id
                && e.target == pages_id
                && e.kind == EdgeKind::FolderContains
                && e.depth == 0
                && e.is_folder_to_folder
        }));
        assert!(graph.edges.iter().any(|e| {
            e.source == coder_id
                && e.target == bill_id
                && e.kind == EdgeKind::FolderContains
                && e.depth == 2
                && !e.is_folder_to_folder
        }));

        // ancestor_chain & is_on_ancestor_edge
        let chain = graph.ancestor_chain(deep_leaf_id);
        assert_eq!(chain.len(), 7);
        assert_eq!(chain[0], src_id);
        assert_eq!(chain[1], pages_id);
        assert_eq!(chain[2], coder_id);
        assert_eq!(chain[5], sub5_id);
        assert_eq!(chain[6], deep_leaf_id);

        assert!(graph.is_on_ancestor_edge(&chain, src_id, pages_id));
        assert!(graph.is_on_ancestor_edge(&chain, pages_id, src_id));
        assert!(graph.is_on_ancestor_edge(&chain, sub5_id, deep_leaf_id));
        assert!(!graph.is_on_ancestor_edge(&chain, src_id, coder_id));
        assert!(!graph.is_on_ancestor_edge(&chain, src_id, utils_id));

        // immediate_children
        let src_children = graph.immediate_children(src_id);
        assert_eq!(src_children.len(), 3); // pages, utils, index.md
        assert!(src_children.contains(&pages_id));
        assert!(src_children.contains(&utils_id));

        // Cycle protection in ancestor_chain
        let orig_parent = graph.nodes[src_id].parent_node;
        graph.nodes[src_id].parent_node = Some(pages_id);
        let cyclic_chain = graph.ancestor_chain(pages_id);
        assert_eq!(cyclic_chain.len(), 2);
        graph.nodes[src_id].parent_node = orig_parent;

        // Physics convergence on deep hierarchy
        for _ in 0..450 {
            graph.step();
        }
        assert!(graph.is_settled());
        for node in &graph.nodes {
            assert!(node.x.is_finite() && node.y.is_finite());
        }

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn compute_branch_territories_handles_single_two_and_multi_node_clusters() {
        let root = make_temp_vault("territories");
        // 1-node cluster: empty depth-0 folder
        fs::create_dir_all(root.join("SoloFolder")).unwrap();
        // 2-node cluster: depth-0 folder + 1 file
        fs::create_dir_all(root.join("PairFolder")).unwrap();
        fs::write(root.join("PairFolder/one.md"), "# One\n").unwrap();
        // Multi-node cluster: depth-0 folder + subfolder + multiple files
        fs::create_dir_all(root.join("MultiFolder/Sub")).unwrap();
        fs::write(root.join("MultiFolder/a.md"), "# A\n[[b]]\n").unwrap();
        fs::write(root.join("MultiFolder/b.md"), "# B\n").unwrap();
        fs::write(root.join("MultiFolder/Sub/c.md"), "# C\n").unwrap();
        // Root file (should not create a territory)
        fs::write(root.join("RootOnly.md"), "# Root\n").unwrap();

        let vault = VaultIndex::scan(&root).unwrap();
        let graph = ForceGraph::from_vault(&vault, GraphOptions::default(), None, None, None);
        let territories = graph.compute_branch_territories();

        assert_eq!(territories.len(), 3);
        for name in ["SoloFolder", "PairFolder", "MultiFolder"] {
            let t = territories
                .iter()
                .find(|t| t.folder_rel_path == name)
                .unwrap_or_else(|| panic!("missing territory for {name}"));
            assert!(
                t.hull.len() >= 4,
                "{name} padded hull should have >= 4 vertices, got {}",
                t.hull.len()
            );
            assert!(
                signed_area_2d(&t.hull) > 0.0,
                "{name} convex hull must be positively oriented (CCW)"
            );
            for &(x, y) in &t.hull {
                assert!(x.is_finite() && y.is_finite());
            }
            assert!(t.label_anchor.0.is_finite() && t.label_anchor.1.is_finite());
            let min_y = t.hull.iter().map(|p| p.1).fold(f32::INFINITY, f32::min);
            assert!((t.label_anchor.1 - min_y).abs() < 1e-4);
        }

        // Verify exact file counts on territories
        let solo = territories
            .iter()
            .find(|t| t.folder_rel_path == "SoloFolder")
            .unwrap();
        let pair = territories
            .iter()
            .find(|t| t.folder_rel_path == "PairFolder")
            .unwrap();
        let multi = territories
            .iter()
            .find(|t| t.folder_rel_path == "MultiFolder")
            .unwrap();
        assert_eq!(solo.file_count, 0);
        assert_eq!(pair.file_count, 1);
        assert_eq!(multi.file_count, 3);

        // Root-only vault yields 0 territories
        let root_only = make_temp_vault("root_only");
        fs::write(root_only.join("only.md"), "# Only\n").unwrap();
        let ro_vault = VaultIndex::scan(&root_only).unwrap();
        let ro_graph = ForceGraph::from_vault(&ro_vault, GraphOptions::default(), None, None, None);
        assert!(ro_graph.compute_branch_territories().is_empty());

        let _ = fs::remove_dir_all(&root);
        let _ = fs::remove_dir_all(&root_only);
    }

    #[test]
    fn scoped_folder_filter_and_hidden_folders_and_non_finite_coords_are_safe() {
        let root = make_temp_vault("edge_cases");
        fs::create_dir_all(root.join("a/b/c")).unwrap();
        fs::write(root.join("a/b/one.md"), "# One\n").unwrap();
        fs::write(root.join("a/b/c/two.md"), "# Two\n").unwrap();
        let vault = VaultIndex::scan(&root).unwrap();

        // Scoped to nested folder "a/b": "a/b" rebases to depth 0 and gets a territory hull
        let mut scoped = ForceGraph::from_vault(
            &vault,
            GraphOptions::default(),
            Some("a/b"),
            None,
            None,
        );
        let b_id = scoped
            .nodes
            .iter()
            .position(|n| matches!(&n.kind, NodeKind::Folder { rel_path, .. } if rel_path == "a/b"))
            .expect("scoped root folder present");
        let c_id = scoped
            .nodes
            .iter()
            .position(|n| matches!(&n.kind, NodeKind::Folder { rel_path, .. } if rel_path == "a/b/c"))
            .expect("scoped child folder present");
        assert_eq!(scoped.nodes[b_id].depth, 0);
        assert_eq!(scoped.nodes[b_id].parent_node, None);
        assert_eq!(scoped.nodes[c_id].depth, 1);
        assert_eq!(scoped.nodes[c_id].parent_node, Some(b_id));
        assert_eq!(scoped.nodes[c_id].top_branch_node, Some(b_id));
        assert_eq!(scoped.compute_branch_territories().len(), 1);

        // Non-finite coordinates in a single member never produce NaN/Inf hull points
        scoped.nodes[c_id].x = f32::NAN;
        let safe_territories = scoped.compute_branch_territories();
        assert_eq!(safe_territories.len(), 1);
        for &(x, y) in &safe_territories[0].hull {
            assert!(x.is_finite() && y.is_finite());
        }

        // Hidden folders yield no territories and no dangling parent_node references
        let mut opts = GraphOptions::default();
        opts.show_folders = false;
        let no_folders = ForceGraph::from_vault(&vault, opts, None, None, None);
        assert!(no_folders.compute_branch_territories().is_empty());
        for node in &no_folders.nodes {
            assert_eq!(node.parent_node, None);
            assert_eq!(node.top_branch_node, None);
        }

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn rebuild_preserves_previous_node_positions() {
        let sample = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("sample-vault");
        let vault = VaultIndex::scan(&sample).unwrap();
        let mut first = ForceGraph::from_vault(&vault, GraphOptions::default(), None, None, None);
        first.nodes[0].x = 321.5;
        first.nodes[0].y = -123.25;
        first.nodes[0].pinned = true;
        let moved_key = first.nodes[0].key.clone();

        let rebuilt =
            ForceGraph::from_vault(&vault, GraphOptions::default(), None, None, Some(&first));
        let found = rebuilt
            .nodes
            .iter()
            .find(|n| n.key == moved_key)
            .expect("node should still exist");
        assert_eq!(found.x, 321.5);
        assert_eq!(found.y, -123.25);
        assert!(found.pinned);
    }
}
