//! GPU graph view: Barnes-Hut quadtree force layout (O(N log N)) on a worker
//! thread, grid picking, zoom-based LOD labels, and `gpu_map` layer packing.
//!
//! The UI thread only swaps an `Arc<Snapshot>` published by the worker, so
//! layout iterations never block rendering or interaction.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};

pub use db_core::graph::GRAPH_RUST_NODE_LIMIT;
use db_core::graph::{GraphEdge, QueryResultGraph};
use egui::Color32;

use crate::gpu_map::{color_to_rgba_f32, push_f32, GpuLayerData};

pub const GRAPH_CANVAS_ID: u64 = 0x6772_6170_6800_0001; // "graph" + slot 0
pub const GRAPH_GRID_CELL: f32 = 28.0;

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Vec2 {
    pub x: f32,
    pub y: f32,
}

impl Vec2 {
    fn add(self, other: Self) -> Self {
        Self { x: self.x + other.x, y: self.y + other.y }
    }
    fn sub(self, other: Self) -> Self {
        Self { x: self.x - other.x, y: self.y - other.y }
    }
    fn mul(self, k: f32) -> Self {
        Self { x: self.x * k, y: self.y * k }
    }
    fn len_sq(self) -> f32 {
        self.x * self.x + self.y * self.y
    }
    fn norm(self) -> Option<Self> {
        let len_sq = self.len_sq();
        (len_sq > 1e-8).then(|| self.mul(1.0 / len_sq.sqrt()))
    }
}

/// Spatial hash for O(1)-neighborhood hover/click picking.
#[derive(Default)]
pub struct PickGrid {
    cell: f32,
    cells: HashMap<(i32, i32), Vec<usize>>,
}

impl PickGrid {
    pub fn new(cell: f32) -> Self {
        Self { cell: cell.max(4.0), cells: HashMap::new() }
    }

    pub fn rebuild(&mut self, positions: &[Vec2]) {
        self.cells.clear();
        for (idx, p) in positions.iter().enumerate() {
            let key = (floor_cell(p.x, self.cell), floor_cell(p.y, self.cell));
            self.cells.entry(key).or_default().push(idx);
        }
    }

    pub fn pick(&self, positions: &[Vec2], x: f32, y: f32, radius: f32) -> Option<usize> {
        let span = (radius / self.cell).ceil() as i32;
        let cx = floor_cell(x, self.cell);
        let cy = floor_cell(y, self.cell);
        let r2 = radius * radius;
        let mut best: Option<(f32, usize)> = None;
        for dx in -span..=span {
            for dy in -span..=span {
                if let Some(bucket) = self.cells.get(&(cx + dx, cy + dy)) {
                    for &idx in bucket {
                        let d2 = (positions[idx].x - x).powi(2) + (positions[idx].y - y).powi(2);
                        if d2 <= r2 && best.map_or(true, |(best_d2, _)| d2 < best_d2) {
                            best = Some((d2, idx));
                        }
                    }
                }
            }
        }
        best.map(|(_, idx)| idx)
    }
}

fn floor_cell(value: f32, cell: f32) -> i32 {
    (value / cell).floor() as i32
}

struct QuadNode {
    cx: f32,
    cy: f32,
    half: f32,
    mass: f32,
    com_x: f64,
    com_y: f64,
    body: Option<usize>,
    children: Option<Box<[QuadNode; 4]>>,
}

impl QuadNode {
    fn new(cx: f32, cy: f32, half: f32) -> Self {
        Self { cx, cy, half, mass: 0.0, com_x: 0.0, com_y: 0.0, body: None, children: None }
    }

    fn quadrant(&self, x: f32, y: f32) -> usize {
        usize::from(x >= self.cx) + 2 * usize::from(y >= self.cy)
    }

    fn children_positions(&self) -> [Vec2; 4] {
        let h = self.half * 0.5;
        std::array::from_fn(|q| Vec2 {
            x: self.cx + if q & 1 == 1 { h } else { -h },
            y: self.cy + if q & 2 == 2 { h } else { -h },
        })
    }
}

struct QuadTree {
    root: QuadNode,
}

impl QuadTree {
    fn build(positions: &[Vec2]) -> Self {
        let mut min_x = f32::INFINITY;
        let mut max_x = f32::NEG_INFINITY;
        let mut min_y = f32::INFINITY;
        let mut max_y = f32::NEG_INFINITY;
        for p in positions {
            min_x = min_x.min(p.x);
            max_x = max_x.max(p.x);
            min_y = min_y.min(p.y);
            max_y = max_y.max(p.y);
        }
        let cx = (min_x + max_x) * 0.5;
        let cy = (min_y + max_y) * 0.5;
        let half = ((max_x - min_x).max(max_y - min_y) * 0.5).max(64.0) + 1.0;
        let mut root = QuadNode::new(cx, cy, half);
        for (idx, &p) in positions.iter().enumerate() {
            insert_body(&mut root, idx, p, positions, 0);
        }
        normalize_com(&mut root);
        Self { root }
    }

    fn accumulate_force(&self, pos: Vec2, idx: usize, theta: f32, out: &mut Vec2) {
        let mut stack = vec![&self.root];
        while let Some(node) = stack.pop() {
            if node.mass <= 0.0 {
                continue;
            }
            let com = Vec2 { x: node.com_x as f32, y: node.com_y as f32 };
            let delta = pos.sub(com);
            let dist_sq = delta.len_sq().max(1.0);
            let width = node.half * 2.0;
            let is_leaf = node.children.is_none();
            if is_leaf && node.body == Some(idx) {
                continue;
            }
            if is_leaf || width * width < theta * theta * dist_sq {
                if let Some(dir) = delta.norm() {
                    let strength = node.mass / dist_sq;
                    *out = out.add(dir.mul(strength));
                }
                continue;
            }
            if let Some(children) = &node.children {
                stack.extend(children.iter());
            }
        }
    }
}

fn insert_body(node: &mut QuadNode, idx: usize, pos: Vec2, positions: &[Vec2], depth: usize) {
    node.mass += 1.0;
    node.com_x += pos.x as f64;
    node.com_y += pos.y as f64;
    if node.children.is_none() && node.body.is_none() {
        node.body = Some(idx);
        return;
    }
    if node.children.is_none() {
        let existing = node.body.take().unwrap();
        let centers = node.children_positions();
        let h = node.half * 0.5;
        node.children = Some(Box::new(std::array::from_fn(|q| QuadNode::new(centers[q].x, centers[q].y, h))));
        insert_body(node, existing, positions[existing], positions, depth);
    }
    if depth < 24 {
        let q = node.quadrant(pos.x, pos.y);
        insert_body(&mut node.children.as_mut().unwrap()[q], idx, pos, positions, depth + 1);
    } else {
        node.mass -= 1.0;
        node.com_x -= pos.x as f64;
        node.com_y -= pos.y as f64;
    }
}

fn normalize_com(node: &mut QuadNode) {
    if node.mass > 0.0 {
        node.com_x /= node.mass as f64;
        node.com_y /= node.mass as f64;
    }
    if let Some(children) = node.children.as_mut() {
        for child in children.iter_mut() {
            normalize_com(child);
        }
    }
}

/// Barnes-Hut force simulation state; stepped on a worker thread.
pub struct GraphSimulation {
    pub graph: QueryResultGraph,
    pub positions: Vec<Vec2>,
    velocities: Vec<Vec2>,
    adjacency: Vec<Vec<usize>>,
    theta: f32,
    iteration: usize,
}

impl GraphSimulation {
    pub fn new(graph: QueryResultGraph) -> Self {
        let n = graph.nodes.len().min(GRAPH_RUST_NODE_LIMIT);
        let radius = (n as f32).sqrt() * 22.0 + 40.0;
        let positions: Vec<Vec2> = (0..n)
            .map(|i| {
                let angle = i as f32 * 2.399_963_2; // golden angle for even spread
                let r = radius * ((i as f32 + 1.0) / n.max(1) as f32).sqrt();
                Vec2 { x: r * angle.cos(), y: r * angle.sin() }
            })
            .collect();
        let mut adjacency = vec![Vec::new(); n];
        let index: HashMap<&str, usize> = graph.nodes.iter().enumerate()
            .map(|(i, node)| (node.id.as_str(), i)).collect();
        for edge in &graph.edges {
            if let (Some(&a), Some(&b)) = (index.get(edge.source.as_str()), index.get(edge.target.as_str())) {
                adjacency[a].push(b);
                adjacency[b].push(a);
            }
        }
        Self {
            graph,
            positions,
            velocities: vec![Vec2::default(); n],
            adjacency,
            theta: 0.8,
            iteration: 0,
        }
    }

    pub fn iteration(&self) -> usize {
        self.iteration
    }

    /// One bounded force iteration: Barnes-Hut repulsion + spring attraction + centering.
    pub fn step(&mut self) {
        let n = self.positions.len();
        if n <= 1 {
            self.iteration += 1;
            return;
        }
        let tree = QuadTree::build(&self.positions);
        let repulsion = 1800.0_f32;
        let spring_len = 96.0_f32;
        let mut forces = vec![Vec2::default(); n];
        for i in 0..n {
            let pos = self.positions[i];
            let mut f = Vec2::default();
            tree.accumulate_force(pos, i, self.theta, &mut f);
            f = f.mul(repulsion);
            for &j in &self.adjacency[i] {
                let delta = self.positions[j].sub(pos);
                if let Some(dir) = delta.norm() {
                    let distance = delta.len_sq().sqrt().max(1.0);
                    f = f.add(dir.mul((distance - spring_len) * 0.035));
                }
            }
            f = f.add(pos.mul(-0.012)); // gentle gravity toward origin
            forces[i] = f;
        }
        let cooling = (1.0 - (self.iteration as f32 / 400.0).min(0.85)).max(0.15);
        for i in 0..n {
            self.velocities[i] = self.velocities[i].add(forces[i].mul(0.04)).mul(0.82);
            let step = self.velocities[i].mul(cooling);
            let dx = step.x.clamp(-12.0, 12.0);
            let dy = step.y.clamp(-12.0, 12.0);
            self.positions[i].x += dx;
            self.positions[i].y += dy;
        }
        self.iteration += 1;
    }

    pub fn spawn_worker(sim: Arc<Mutex<Self>>) -> JoinHandle<()> {
        thread::spawn(move || loop {
            let should_sleep = {
                let Ok(mut guard) = sim.lock() else { return };
                if guard.positions.len() <= 1 {
                    return;
                }
                guard.step();
                guard.iteration() >= 400
            };
            if should_sleep {
                thread::park();
                // Unparking happens when the graph is replaced; parked worker exits on drop.
                return;
            }
            thread::yield_now();
        })
    }
}

/// LOD: labels appear only when zoomed in enough for the density of the graph.
pub fn label_visible(zoom: f32, node_count: usize, degree: usize) -> bool {
    if zoom >= 1.35 {
        true
    } else if zoom >= 0.9 {
        node_count <= 60 || degree >= 2
    } else {
        node_count <= 20 && degree >= 3
    }
}

pub fn degree_map(edges: &[GraphEdge]) -> HashMap<String, usize> {
    let mut degrees = HashMap::new();
    for edge in edges {
        *degrees.entry(edge.source.clone()).or_insert(0) += 1;
        *degrees.entry(edge.target.clone()).or_insert(0) += 1;
    }
    degrees
}

/// Packs the current graph positions into the shared `gpu_map` line/point instances.
pub fn gpu_graph_layer(graph: &QueryResultGraph, positions: &[Vec2], zoom: f32) -> GpuLayerData {
    use std::sync::atomic::{AtomicU64, Ordering};
    static LAYOUT_SEQ: AtomicU64 = AtomicU64::new(1);
    let mut data = GpuLayerData::default();
    data.fingerprint = LAYOUT_SEQ.fetch_add(1, Ordering::Relaxed);
    let index: HashMap<&str, usize> = graph.nodes.iter().enumerate()
        .map(|(i, n)| (n.id.as_str(), i)).collect();
    let edge_col = color_to_rgba_f32(Color32::from_rgb(120, 144, 176));
    for edge in &graph.edges {
        if let (Some(&a), Some(&b)) = (index.get(edge.source.as_str()), index.get(edge.target.as_str())) {
            let (pa, pb) = (positions[a], positions[b]);
            push_f32(&mut data.line_instances, pa.x);
            push_f32(&mut data.line_instances, pa.y);
            push_f32(&mut data.line_instances, pb.x);
            push_f32(&mut data.line_instances, pb.y);
            for v in edge_col { push_f32(&mut data.line_instances, v); }
            push_f32(&mut data.line_instances, 1.6);
            data.line_count += 1;
        }
    }
    let node_col = color_to_rgba_f32(Color32::from_rgb(37, 163, 122));
    let selected_col = color_to_rgba_f32(Color32::from_rgb(220, 108, 52));
    for (i, node) in graph.nodes.iter().enumerate() {
        let p = positions[i];
        let col = if node.labels.iter().any(|l| l == "__selected") { selected_col } else { node_col };
        push_f32(&mut data.point_instances, p.x);
        push_f32(&mut data.point_instances, p.y);
        for v in col { push_f32(&mut data.point_instances, v); }
        push_f32(&mut data.point_instances, 7.0 * zoom.clamp(0.6, 1.6));
        push_f32(&mut data.point_instances, 1.5);
        data.point_count += 1;
    }
    data
}

#[cfg(test)]
mod tests {
    use super::*;
    use db_core::graph::GraphNode;
    use serde_json::Map;

    fn sample_graph() -> QueryResultGraph {
        let nodes = (0..30).map(|i| GraphNode {
            id: format!("n{i}"),
            labels: vec!["Place".into()],
            properties: Map::new(),
        }).collect();
        let edges = (1..30).map(|i| GraphEdge {
            id: format!("e{i}"),
            source: format!("n{}", i - 1),
            target: format!("n{i}"),
            kind: "ROUTE".into(),
            properties: Map::new(),
        }).collect();
        QueryResultGraph { nodes, edges, truncated: false }
    }

    #[test]
    fn barnes_hut_iterations_remain_finite_and_grid_picks_nearest_node() {
        let mut sim = GraphSimulation::new(sample_graph());
        for _ in 0..12 { sim.step(); }
        assert_eq!(sim.iteration(), 12);
        assert!(sim.positions.iter().all(|p| p.x.is_finite() && p.y.is_finite()));
        let mut grid = PickGrid::new(GRAPH_GRID_CELL);
        grid.rebuild(&sim.positions);
        let target = sim.positions[7];
        assert_eq!(grid.pick(&sim.positions, target.x, target.y, 12.0), Some(7));
        assert_eq!(grid.pick(&sim.positions, 100_000.0, 100_000.0, 12.0), None);
    }

    #[test]
    fn lod_hides_labels_when_zoomed_out_on_dense_graphs_and_gpu_layer_packs_all_entities() {
        assert!(!label_visible(0.6, 100, 1));
        assert!(label_visible(1.5, 100, 1));
        let graph = sample_graph();
        let sim = GraphSimulation::new(graph.clone());
        let layer = gpu_graph_layer(&graph, &sim.positions, 1.0);
        assert_eq!(layer.point_count as usize, graph.nodes.len());
        assert_eq!(layer.line_count as usize, graph.edges.len());
    }
}
