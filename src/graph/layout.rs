use super::{EdgeKind, ForceGraph, NodeKind};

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

        // 1. Pairwise Coulomb repulsion (softened to prevent singularities)
        let repulsion = 4_800.0f32;
        for i in 0..n {
            let xi = self.nodes[i].x;
            let yi = self.nodes[i].y;
            let wi = node_mass(&self.nodes[i].kind);

            for j in (i + 1)..n {
                let mut dx = xi - self.nodes[j].x;
                let mut dy = yi - self.nodes[j].y;
                let mut dist_sq = dx * dx + dy * dy;
                if dist_sq < 1.0 {
                    // Deterministic tiny jitter so coincident nodes separate cleanly
                    let angle = ((i * 31 + j * 17) as f32) * 0.71;
                    dx = angle.cos();
                    dy = angle.sin();
                    dist_sq = 1.0;
                }

                // Cap long-range O(N^2) influence for large folders
                if dist_sq > 420_000.0 {
                    continue;
                }

                let dist = dist_sq.sqrt();
                let wj = node_mass(&self.nodes[j].kind);
                let force = (repulsion * wi * wj) / (dist_sq + 180.0);
                let ux = (dx / dist) * force;
                let uy = (dy / dist) * force;

                fx[i] += ux;
                fy[i] += uy;
                fx[j] -= ux;
                fy[j] -= uy;
            }
        }

        // 2. Hooke's law spring attraction per semantic edge kind
        for edge in &self.edges {
            let s = edge.source;
            let t = edge.target;
            if s >= n || t >= n {
                continue;
            }
            let dx = self.nodes[t].x - self.nodes[s].x;
            let dy = self.nodes[t].y - self.nodes[s].y;
            let dist = (dx * dx + dy * dy).sqrt().max(0.01);

            let (ideal_len, stiffness) = match edge.kind {
                EdgeKind::FolderContains => (82.0, 0.048),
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
            fx[i] -= self.nodes[i].x * gravity;
            fy[i] -= self.nodes[i].y * gravity;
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
            node.vx = (node.vx + fx[i] * self.alpha) * damping;
            node.vy = (node.vy + fy[i] * self.alpha) * damping;

            let speed = (node.vx * node.vx + node.vy * node.vy).sqrt();
            if speed > max_step {
                let scale = max_step / speed;
                node.vx *= scale;
                node.vy *= scale;
            }

            node.x += node.vx;
            node.y += node.vy;
        }

        // Cool simulation smoothly
        self.alpha *= 0.986;
        if self.alpha < 0.008 {
            self.alpha = 0.0;
        }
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
            min_x = min_x.min(node.x - 40.0);
            max_x = max_x.max(node.x + 40.0);
            min_y = min_y.min(node.y - 40.0);
            max_y = max_y.max(node.y + 40.0);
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

fn node_mass(kind: &NodeKind) -> f32 {
    match kind {
        NodeKind::Folder { .. } => 1.35,
        NodeKind::File { .. } => 1.0,
        NodeKind::Tag { .. } => 0.85,
        NodeKind::Unresolved { .. } => 0.9,
    }
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use super::*;
    use crate::graph::GraphOptions;
    use crate::vault::VaultIndex;

    #[test]
    fn force_graph_converges_and_stays_finite() {
        let sample = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("sample-vault");
        let vault = VaultIndex::scan(&sample).unwrap();
        let mut graph = ForceGraph::from_vault(&vault, GraphOptions::default(), None, None, None);

        assert!(!graph.nodes.is_empty());
        assert!(!graph.edges.is_empty());

        for _ in 0..400 {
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
}
