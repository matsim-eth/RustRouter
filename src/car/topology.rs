//! Metric-independent contraction, with symmetric fill and directed base arcs.
use super::turns::Graph;
use anyhow::{Result, ensure};
use std::{
    cmp::Reverse,
    collections::{BinaryHeap, HashMap},
    ops::Range,
};

pub(super) const NONE: u32 = u32::MAX;

/// One upward CSR. Direction bit 0 is low to high, bit 1 high to low.
pub(super) struct Topology {
    pub first: Vec<u32>,
    pub head: Vec<u32>,
    pub mask: Vec<u8>,
    pub link: Vec<u32>,
    pub rank: Vec<u32>,
    pub extra: HashMap<u32, Vec<u32>>,
}

impl Topology {
    pub fn row(&self, v: u32) -> Range<usize> {
        let i = v as usize;
        self.first[i] as usize..self.first[i + 1] as usize
    }
    pub fn edge(&self, low: u32, high: u32) -> usize {
        let row = self.row(low);
        row.start
            + self.head[row]
                .binary_search(&high)
                .expect("missing fill edge")
    }
    pub fn build(graph: Graph, links: usize) -> Result<Self> {
        let n = graph.physical.len();
        let mut adj = vec![Vec::new(); n];
        for (v, row) in graph.rows().enumerate() {
            for &w in row {
                adj[v].push(w);
                adj[w as usize].push(v as u32);
            }
        }
        for row in &mut adj {
            row.sort_unstable();
            row.dedup();
        }
        // Deterministic minimum live degree, with lazy removal of stale heap keys.
        let mut heap: BinaryHeap<_> = adj
            .iter()
            .enumerate()
            .map(|(i, row)| Reverse((row.len(), i as u32)))
            .collect();
        let mut rank = vec![NONE; n];
        let mut order = Vec::with_capacity(n);
        let mut marks = vec![0usize; n];
        let mut stamp = 0;
        let mut first = Vec::with_capacity(n + 1);
        let mut head = Vec::new();
        first.push(0);
        while let Some(Reverse((degree, v))) = heap.pop() {
            if rank[v as usize] != NONE || adj[v as usize].len() != degree {
                continue;
            }
            rank[v as usize] = order.len() as u32;
            order.push(v);
            let neighbors = std::mem::take(&mut adj[v as usize]);
            ensure!(
                head.len() + neighbors.len() < u32::MAX as usize,
                "CCH fill exceeds u32 arc limit"
            );
            head.extend_from_slice(&neighbors);
            first.push(head.len() as u32);
            // Eliminate v and turn its live neighbors into a clique. The marker
            // array avoids allocating a hash table for every small junction.
            for &x in &neighbors {
                let row = &mut adj[x as usize];
                let old = row.len();
                stamp += 1;
                row.retain(|&y| {
                    marks[y as usize] = stamp;
                    y != v
                });
                for &y in &neighbors {
                    if x != y && marks[y as usize] != stamp {
                        row.push(y);
                    }
                }
                if old != row.len() {
                    heap.push(Reverse((row.len(), x)));
                }
            }
        }
        ensure!(order.len() == n, "incomplete CCH ordering");
        drop(adj);
        drop(heap);
        drop(marks);
        head.shrink_to_fit();
        let mut link = Vec::with_capacity(n);
        let mut extra = HashMap::<u32, Vec<u32>>::new();
        for (i, &v) in order.iter().enumerate() {
            let physical = graph.physical[v as usize];
            link.push(physical);
            if (v as usize) >= links {
                extra.entry(physical).or_default().push(i as u32);
            }
            let row = &mut head[first[i] as usize..first[i + 1] as usize];
            for x in row.iter_mut() {
                *x = rank[*x as usize];
            }
            row.sort_unstable();
        }
        let mut cch = Self {
            first,
            mask: vec![0; head.len()],
            head,
            link,
            rank,
            extra,
        };
        for (v, row) in graph.rows().enumerate() {
            let a = cch.rank[v];
            for &w in row {
                let b = cch.rank[w as usize];
                let e = cch.edge(a.min(b), a.max(b));
                cch.mask[e] |= if a < b { 1 } else { 2 };
            }
        }
        cch.rank.truncate(links);
        Ok(cch)
    }
}
