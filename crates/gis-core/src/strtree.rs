//! Cache-friendly static 2D STR-tree (Sort-Tile-Recursive R-Tree).
//!
//! Zero external dependencies and zero RNG (100% deterministic and Windows Server
//! 2012 R2 compatible). Accelerates spatial filter, spatial join, clip, and
//! overlap topology checks from O(N*M) to O((N + M) log M).

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct BBox {
    pub min_x: f64,
    pub min_y: f64,
    pub max_x: f64,
    pub max_y: f64,
}

impl BBox {
    #[inline]
    pub fn new(min_x: f64, min_y: f64, max_x: f64, max_y: f64) -> Self {
        Self {
            min_x,
            min_y,
            max_x,
            max_y,
        }
    }

    #[inline]
    pub fn empty() -> Self {
        Self {
            min_x: f64::INFINITY,
            min_y: f64::INFINITY,
            max_x: f64::NEG_INFINITY,
            max_y: f64::NEG_INFINITY,
        }
    }

    #[inline]
    pub fn expand(&mut self, other: &BBox) {
        if other.min_x < self.min_x {
            self.min_x = other.min_x;
        }
        if other.min_y < self.min_y {
            self.min_y = other.min_y;
        }
        if other.max_x > self.max_x {
            self.max_x = other.max_x;
        }
        if other.max_y > self.max_y {
            self.max_y = other.max_y;
        }
    }

    #[inline]
    pub fn intersects(&self, other: &BBox) -> bool {
        self.min_x <= other.max_x
            && self.max_x >= other.min_x
            && self.min_y <= other.max_y
            && self.max_y >= other.min_y
    }

    #[inline]
    pub fn expanded_by(&self, distance: f64) -> Self {
        Self {
            min_x: self.min_x - distance,
            min_y: self.min_y - distance,
            max_x: self.max_x + distance,
            max_y: self.max_y + distance,
        }
    }

    #[inline]
    fn center_x(&self) -> f64 {
        0.5 * (self.min_x + self.max_x)
    }

    #[inline]
    fn center_y(&self) -> f64 {
        0.5 * (self.min_y + self.max_y)
    }
}

const NODE_CAPACITY: usize = 16;

#[derive(Debug, Clone)]
enum Node {
    Leaf {
        bbox: BBox,
        items: Vec<(BBox, usize)>,
    },
    Internal {
        bbox: BBox,
        children: Vec<Node>,
    },
}

impl Node {
    #[inline]
    fn bbox(&self) -> BBox {
        match self {
            Node::Leaf { bbox, .. } | Node::Internal { bbox, .. } => *bbox,
        }
    }
}

#[derive(Debug, Clone)]
pub struct StrTree {
    root: Option<Node>,
}

impl StrTree {
    pub fn build(mut items: Vec<(BBox, usize)>) -> Self {
        if items.is_empty() {
            return Self { root: None };
        }
        if items.len() <= NODE_CAPACITY {
            let mut bbox = BBox::empty();
            for (b, _) in &items {
                bbox.expand(b);
            }
            return Self {
                root: Some(Node::Leaf { bbox, items }),
            };
        }

        // Pack into leaves using Sort-Tile-Recursive partitioning.
        let mut nodes = pack_leaves(&mut items);
        while nodes.len() > 1 {
            nodes = pack_internal(nodes);
        }
        Self {
            root: nodes.into_iter().next(),
        }
    }

    pub fn query(&self, query_bbox: &BBox, out: &mut Vec<usize>) {
        if let Some(ref root) = self.root {
            query_node(root, query_bbox, out);
        }
    }
}

fn pack_leaves(items: &mut [(BBox, usize)]) -> Vec<Node> {
    let n = items.len();
    let num_leaves = n.div_ceil(NODE_CAPACITY);
    let slices = (num_leaves as f64).sqrt().ceil().max(1.0) as usize;
    let slice_size = slices * NODE_CAPACITY;

    items.sort_by(|a, b| a.0.center_x().total_cmp(&b.0.center_x()));

    let mut leaves = Vec::with_capacity(num_leaves);
    for slice in items.chunks_mut(slice_size) {
        slice.sort_by(|a, b| a.0.center_y().total_cmp(&b.0.center_y()));
        for chunk in slice.chunks(NODE_CAPACITY) {
            let mut bbox = BBox::empty();
            for (b, _) in chunk {
                bbox.expand(b);
            }
            leaves.push(Node::Leaf {
                bbox,
                items: chunk.to_vec(),
            });
        }
    }
    leaves
}

fn pack_internal(mut nodes: Vec<Node>) -> Vec<Node> {
    let n = nodes.len();
    let num_parents = n.div_ceil(NODE_CAPACITY);
    let slices = (num_parents as f64).sqrt().ceil().max(1.0) as usize;
    let slice_size = slices * NODE_CAPACITY;

    nodes.sort_by(|a, b| a.bbox().center_x().total_cmp(&b.bbox().center_x()));

    let mut parents = Vec::with_capacity(num_parents);
    let mut start = 0;
    while start < nodes.len() {
        let end = (start + slice_size).min(nodes.len());
        nodes[start..end].sort_by(|a, b| a.bbox().center_y().total_cmp(&b.bbox().center_y()));
        start = end;
    }

    let mut iter = nodes.into_iter();
    loop {
        let mut children = Vec::with_capacity(NODE_CAPACITY);
        let mut bbox = BBox::empty();
        for _ in 0..NODE_CAPACITY {
            if let Some(child) = iter.next() {
                bbox.expand(&child.bbox());
                children.push(child);
            } else {
                break;
            }
        }
        if children.is_empty() {
            break;
        }
        parents.push(Node::Internal { bbox, children });
    }
    parents
}

fn query_node(node: &Node, query_bbox: &BBox, out: &mut Vec<usize>) {
    if !node.bbox().intersects(query_bbox) {
        return;
    }
    match node {
        Node::Leaf { items, .. } => {
            for (b, idx) in items {
                if b.intersects(query_bbox) {
                    out.push(*idx);
                }
            }
        }
        Node::Internal { children, .. } => {
            for child in children {
                query_node(child, query_bbox, out);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn strtree_matches_brute_force() {
        let mut items = Vec::new();
        for i in 0..500usize {
            let x = (i % 25) as f64 * 10.0;
            let y = (i / 25) as f64 * 10.0;
            items.push((BBox::new(x, y, x + 5.0, y + 5.0), i));
        }
        let tree = StrTree::build(items.clone());
        let q = BBox::new(32.0, 42.0, 78.0, 98.0);
        let mut got = Vec::new();
        tree.query(&q, &mut got);
        got.sort_unstable();

        let expected: Vec<usize> = items
            .iter()
            .filter(|(b, _)| b.intersects(&q))
            .map(|(_, idx)| *idx)
            .collect();
        assert_eq!(got, expected);
    }
}
