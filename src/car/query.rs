//! Heap-free elimination-tree search and iterative unpacking to original links.
use super::{
    Route,
    metric::{Edge, INF},
    topology::{NONE, Topology},
};
use anyhow::{Result, ensure};

#[derive(Clone, Copy)]
struct Label {
    cost: [u64; 2],
    prev: [u32; 2],
    seen: bool,
}

const EMPTY: Label = Label {
    cost: [INF; 2],
    prev: [NONE; 2],
    seen: false,
};

/// Keep one reusable workspace per worker. Only ancestors touched by a query are reset.
#[derive(Default)]
pub struct Workspace {
    labels: Vec<Label>,
    order: Vec<u32>,
    path: Vec<u32>,
    stack: Vec<(u32, u32)>,
}

/// Read-only view of one customized departure bin. Safe to share across workers.
pub struct Prepared<'a> {
    pub(super) graph: &'a Topology,
    pub(super) edges: &'a [Edge],
}

impl Workspace {
    fn seed(&mut self, t: &Topology, mut v: u32, side: usize) {
        self.labels[v as usize].cost[side] = 0;
        while !self.labels[v as usize].seen {
            self.labels[v as usize].seen = true;
            self.order.push(v);
            let Some(first) = t.row(v).next() else { break };
            v = t.head[first];
        }
    }
}

impl Prepared<'_> {
    /// Includes both endpoints. Departure is at the downstream end of the first link.
    pub fn route(&self, from: u32, to: u32, w: &mut Workspace) -> Result<Option<Route>> {
        let t = self.graph;
        ensure!(
            (from as usize) < t.rank.len() && (to as usize) < t.rank.len(),
            "unknown car link index"
        );
        if from == to {
            return Ok(Some(Route {
                links: vec![from],
                travel_us: 0,
            }));
        }
        for v in w.order.drain(..) {
            w.labels[v as usize] = EMPTY;
        }
        w.labels.resize(t.link.len(), EMPTY);
        w.seed(t, t.rank[from as usize], 0);
        w.seed(t, t.rank[to as usize], 1);
        if let Some(copies) = t.extra.get(&to) {
            for &v in copies {
                w.seed(t, v, 1);
            }
        }
        // Higher neighbors form a clique. Every upward path is contained in
        // the union of these ancestor chains, including alternate target states.
        w.order.sort_unstable();
        let (mut best, mut meet) = (INF, NONE);
        for &v in &w.order {
            let d = w.labels[v as usize].cost;
            let sum = d[0].saturating_add(d[1]);
            if sum < best {
                best = sum;
                meet = v;
            }
            if d[0] >= best && d[1] >= best {
                continue;
            }
            for e in t.row(v) {
                let next = &mut w.labels[t.head[e] as usize];
                let weights = self.edges[e].cost;
                for side in 0..2 {
                    let cand = d[side].saturating_add(weights[side]);
                    if cand < best && cand < next.cost[side] {
                        next.cost[side] = cand;
                        next.prev[side] = v;
                    }
                }
            }
        }
        if meet == NONE {
            return Ok(None);
        }
        w.path.clear();
        let mut x = meet;
        while x != NONE {
            w.path.push(x);
            x = w.labels[x as usize].prev[0];
        }
        w.path.reverse();
        x = w.labels[meet as usize].prev[1];
        while x != NONE {
            w.path.push(x);
            x = w.labels[x as usize].prev[1];
        }
        let mut links = Vec::with_capacity(w.path.len());
        links.push(from);
        for pair in w.path.windows(2) {
            w.stack.push((pair[0], pair[1]));
            while let Some((a, b)) = w.stack.pop() {
                let e = t.edge(a.min(b), a.max(b));
                let mid = self.edges[e].via[usize::from(a > b)];
                if mid == NONE {
                    links.push(t.link[b as usize]);
                } else {
                    w.stack.push((mid, b));
                    w.stack.push((a, mid));
                }
            }
        }
        debug_assert_eq!(links.last(), Some(&to));
        Ok(Some(Route {
            links,
            travel_us: best,
        }))
    }
}
