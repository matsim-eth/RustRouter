//! Compile legal movements, retaining extra history only for longer turn bans.
use super::Link;
use anyhow::{Result, ensure};
use std::collections::{HashMap, HashSet};

pub(super) struct Graph {
    pub physical: Vec<u32>,
    // Temporary directed movements in CSR. Dropped when contraction finishes.
    first: Vec<u32>,
    head: Vec<u32>,
}

impl Graph {
    pub fn rows(&self) -> impl Iterator<Item = &[u32]> {
        self.first
            .windows(2)
            .map(|p| &self.head[p[0] as usize..p[1] as usize])
    }

    pub fn build(n: usize, link: impl Fn(usize) -> Link, prohibited: &[Vec<u32>]) -> Result<Self> {
        ensure!(
            n > 0 && n < u32::MAX as usize,
            "invalid number of road links"
        );
        let mut outgoing = HashMap::<u32, Vec<u32>>::new();
        let mut physical = Vec::with_capacity(
            n + prohibited
                .iter()
                .map(|p| p.len().saturating_sub(2))
                .sum::<usize>(),
        );
        for i in 0..n {
            outgoing.entry(link(i).from).or_default().push(i as u32);
            physical.push(i as u32);
        }
        let mut banned = HashSet::new();
        let mut extensions = HashMap::new();
        let mut prefixes = Vec::<&[u32]>::new();
        for path in prohibited {
            ensure!(
                path.len() >= 2 && path.iter().all(|&i| (i as usize) < n),
                "invalid car restriction {path:?}"
            );
            ensure!(
                path.windows(2)
                    .all(|pair| link(pair[0] as usize).to == link(pair[1] as usize).from),
                "disconnected car restriction {path:?}"
            );
            let mut state = path[0];
            for (i, &link) in path[1..path.len() - 1].iter().enumerate() {
                ensure!(
                    physical.len() < u32::MAX as usize,
                    "too many restriction states"
                );
                state = *extensions.entry((state, link)).or_insert_with(|| {
                    let id = physical.len() as u32;
                    physical.push(link);
                    prefixes.push(&path[..i + 2]);
                    id
                });
            }
            banned.insert((state, *path.last().unwrap()));
        }
        // A state also matches every shorter restriction prefix that is its suffix.
        // Failure links decrease the matched length, even for overlapping via ways.
        let mut failure = Vec::with_capacity(prefixes.len());
        for prefix in &prefixes {
            let mut fallback = *prefix.last().unwrap();
            'suffix: for start in 1..prefix.len() - 1 {
                let mut state = prefix[start];
                for &l in &prefix[start + 1..] {
                    let Some(&target) = extensions.get(&(state, l)) else {
                        continue 'suffix;
                    };
                    state = target;
                }
                fallback = state;
                break;
            }
            failure.push(fallback);
        }
        let mut first = Vec::with_capacity(physical.len() + 1);
        let mut head = Vec::with_capacity(physical.len());
        first.push(0);
        for (i, &id) in physical.iter().enumerate() {
            if let Some(exits) = outgoing.get(&link(id as usize).to) {
                'turn: for &l in exits {
                    let mut state = i as u32;
                    let mut to = None;
                    loop {
                        if banned.contains(&(state, l)) {
                            continue 'turn;
                        }
                        if to.is_none() {
                            to = extensions.get(&(state, l)).copied();
                        }
                        if (state as usize) < n {
                            break;
                        }
                        state = failure[state as usize - n];
                    }
                    let target = to.unwrap_or(l);
                    // A positive-cost loop returning to the identical history cannot improve a path.
                    if target != i as u32 {
                        head.push(target);
                    }
                }
            }
            first.push(
                u32::try_from(head.len())
                    .map_err(|_| anyhow::anyhow!("too many legal movements"))?,
            );
        }
        Ok(Self {
            physical,
            first,
            head,
        })
    }
}
