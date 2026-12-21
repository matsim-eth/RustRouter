//! Compile legal movements, retaining extra history only for longer turn bans.
use super::Link;
use anyhow::{Result, ensure};
use std::collections::{HashMap, HashSet};

pub(super) struct Graph {
    pub physical: Vec<u32>,
    pub next: Vec<Vec<u32>>,
}

impl Graph {
    pub fn build(links: &[Link], prohibited: &[Vec<u32>]) -> Result<Self> {
        let n = links.len();
        ensure!(
            n > 0 && n < u32::MAX as usize,
            "invalid number of road links"
        );
        let mut outgoing = HashMap::<u32, Vec<u32>>::new();
        let mut physical = Vec::with_capacity(n);
        for (i, l) in links.iter().enumerate() {
            outgoing.entry(l.from).or_default().push(i as u32);
            physical.push(i as u32);
        }
        let mut banned = HashSet::new();
        let mut extensions = HashMap::new();
        let mut prefixes = Vec::<Vec<u32>>::new();
        for path in prohibited {
            ensure!(
                path.len() >= 2 && path.iter().all(|&i| (i as usize) < n),
                "invalid car restriction {path:?}"
            );
            ensure!(
                path.windows(2)
                    .all(|pair| links[pair[0] as usize].to == links[pair[1] as usize].from),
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
                    prefixes.push(path[..i + 2].to_vec());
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
        let mut next = Vec::with_capacity(physical.len());
        for (i, &id) in physical.iter().enumerate() {
            let mut row = Vec::new();
            if let Some(exits) = outgoing.get(&links[id as usize].to) {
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
                        row.push(target);
                    }
                }
            }
            next.push(row);
        }
        Ok(Self { physical, next })
    }
}
