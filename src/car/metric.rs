//! Basic CCH customization. Every directed improvement records a lower witness.
use super::topology::{NONE, Topology};

pub(super) const INF: u64 = u64::MAX;
#[derive(Clone, Copy)]
pub(super) struct Edge {
    pub cost: [u64; 2],
    pub via: [u32; 2],
}
pub(super) fn ticks(seconds: f32) -> u64 {
    (f64::from(seconds) * 1_000_000.).round().max(1.) as u64
}

pub(super) fn customize(t: &Topology, seconds: &[f32], edges: &mut Vec<Edge>) {
    let base: Vec<_> = seconds.iter().copied().map(ticks).collect();
    edges.clear();
    edges.resize(
        t.head.len(),
        Edge {
            cost: [INF; 2],
            via: [NONE; 2],
        },
    );
    for low in 0..t.link.len() {
        for e in t.row(low as u32) {
            let high = t.head[e] as usize;
            if t.mask[e] & 1 != 0 {
                edges[e].cost[0] = base[t.link[high] as usize];
            }
            if t.mask[e] & 2 != 0 {
                edges[e].cost[1] = base[t.link[low] as usize];
            }
        }
    }
    // At pivot x the two upward edges x-y and x-z already include
    // all paths with internal ranks below x. Scan the y-z row in order.
    for x in 0..t.link.len() as u32 {
        let row = t.row(x);
        for xy in row.clone() {
            let mut yz = t.first[t.head[xy] as usize] as usize;
            let left = edges[xy].cost;
            for xz in xy + 1..row.end {
                while t.head[yz] < t.head[xz] {
                    yz += 1;
                }
                debug_assert_eq!(t.head[yz], t.head[xz]);
                let right = edges[xz].cost;
                let dest = &mut edges[yz];
                let f = left[1].saturating_add(right[0]);
                let b = right[1].saturating_add(left[0]);
                if f < dest.cost[0] {
                    dest.cost[0] = f;
                    dest.via[0] = x;
                }
                if b < dest.cost[1] {
                    dest.cost[1] = b;
                    dest.via[1] = x;
                }
                yz += 1;
            }
        }
    }
}
