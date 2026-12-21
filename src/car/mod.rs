//! Link-to-link car routing with exact turn histories and reusable CCH topology.
pub mod matsim;
mod metric;
mod query;
mod topology;
mod turns;

use anyhow::{Context, Result, ensure};
pub use query::{Prepared, Workspace};
use rayon::prelude::*;
use serde::{Deserialize, Serialize};
use std::{cell::RefCell, collections::BTreeMap, time::Duration};

/// Trip departure windows [0,end_s) followed by one unbounded overflow window.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default, deny_unknown_fields)]
pub struct TimeBins {
    pub width_s: u32,
    pub end_s: u32,
}
impl Default for TimeBins {
    fn default() -> Self {
        Self {
            width_s: 1800,
            end_s: 86400,
        }
    }
}
impl TimeBins {
    /// Reject zero widths, invalid boundaries and bin index overflow.
    pub fn validate(self) -> Result<()> {
        ensure!(
            self.width_s > 0 && self.end_s > 0 && self.end_s.div_ceil(self.width_s) < u32::MAX,
            "invalid travel_time width_s or end_s"
        );
        Ok(())
    }
    /// Number of bins including the unbounded final bin. Validate settings first.
    pub fn count(self) -> u32 {
        self.end_s.div_ceil(self.width_s) + 1
    }
    /// Exact boundaries belong to the later window. Service days never wrap.
    pub fn bin(self, departure: Duration) -> u32 {
        if departure.as_secs() >= self.end_s as u64 {
            self.count() - 1
        } else {
            departure.as_secs() as u32 / self.width_s
        }
    }
}

/// Dense link index equals the row position. Nodes need only be unique.
#[derive(Debug, Clone, Copy)]
pub struct Link {
    pub from: u32,
    pub to: u32,
    pub free_flow_s: f32,
}
/// Ordered stop-free road request using dense link IDs.
#[derive(Debug, Clone, Copy)]
pub struct Request {
    pub from: u32,
    pub to: u32,
    pub departure: Duration,
}
/// Unpacked physical links including the origin and destination.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Route {
    pub links: Vec<u32>,
    pub travel_us: u64,
}
impl Route {
    /// Sum of per-link weights rounded to positive integer microseconds.
    pub fn travel_time(&self) -> Duration {
        Duration::from_micros(self.travel_us)
    }
}

/// Metrics are copy-on-write by bin. Only one set of shortcut weights is resident.
pub struct Router {
    graph: topology::Topology,
    bins: TimeBins,
    free: Vec<f32>,
    columns: BTreeMap<u32, Vec<f32>>,
    active: Option<(Option<u32>, Vec<metric::Edge>)>,
}
thread_local! {static SCRATCH:RefCell<Workspace>=RefCell::default();}

impl Router {
    /// Compile topology once. Prohibitions include the incoming link followed by every banned successor.
    pub fn new(links: &[Link], prohibited: &[Vec<u32>], bins: TimeBins) -> Result<Self> {
        Self::from_rows(links, prohibited, bins, |row| *row)
    }

    /// Build directly from a host's dense link slice. Row positions become the physical IDs.
    /// The projection must be stable throughout construction. It returns one small value at a
    /// time, so the builder needs neither a second link array nor a reference to the host
    /// after construction. The free-flow column is the only retained road input.
    pub fn from_rows<T>(
        rows: &[T],
        prohibited: &[Vec<u32>],
        bins: TimeBins,
        project: impl Fn(&T) -> Link,
    ) -> Result<Self> {
        bins.validate()?;
        let movements = turns::Graph::build(rows.len(), |i| project(&rows[i]), prohibited)?;
        let graph = topology::Topology::build(movements, rows.len())?;
        let router = Self {
            graph,
            bins,
            free: rows.iter().map(|row| project(row).free_flow_s).collect(),
            columns: BTreeMap::new(),
            active: None,
        };
        for &s in &router.free {
            router.validate(s)?;
        }
        Ok(router)
    }
    fn validate(&self, seconds: f32) -> Result<()> {
        ensure!(
            seconds.is_finite()
                && seconds > 0.
                && metric::ticks(seconds) < u64::MAX / self.graph.link.len() as u64,
            "invalid link time {seconds} s"
        );
        Ok(())
    }
    /// The windows used for both customization and route queries.
    pub fn bins(&self) -> TimeBins {
        self.bins
    }
    /// Expanded history vertices and upward arcs including fill.
    pub fn size(&self) -> (usize, usize) {
        (self.graph.link.len(), self.graph.head.len())
    }
    /// Borrow the effective f32 seconds column.
    pub fn weights(&self, bin: u32) -> Result<&[f32]> {
        ensure!(bin < self.bins.count(), "unknown time bin {bin}");
        Ok(self.columns.get(&bin).unwrap_or(&self.free))
    }
    /// Replace a complete column atomically. Topology and other windows are unchanged.
    pub fn set_weights(&mut self, bin: u32, column: Vec<f32>) -> Result<()> {
        ensure!(
            bin < self.bins.count() && column.len() == self.free.len(),
            "bad time bin or column length"
        );
        for &s in &column {
            self.validate(s)?;
        }
        if column == self.free {
            self.columns.remove(&bin);
        } else {
            self.columns.insert(bin, column);
        }
        self.invalidate(bin);
        Ok(())
    }
    /// Change one link without copying the whole column on each update.
    pub fn set_weight(&mut self, bin: u32, link: u32, seconds: f32) -> Result<()> {
        ensure!(
            bin < self.bins.count() && (link as usize) < self.free.len(),
            "bad time bin or link ID"
        );
        self.validate(seconds)?;
        self.columns.entry(bin).or_insert_with(|| self.free.clone())[link as usize] = seconds;
        self.invalidate(bin);
        Ok(())
    }
    fn invalidate(&mut self, bin: u32) {
        if matches!(self.active,Some((Some(active),_)) if active==bin) {
            self.active = None;
        }
    }
    /// Customize lazily. All untouched bins share the free-flow customization.
    pub fn prepare(&mut self, bin: u32) -> Result<Prepared<'_>> {
        ensure!(bin < self.bins.count(), "unknown time bin {bin}");
        let key = self.columns.contains_key(&bin).then_some(bin);
        if self.active.as_ref().is_none_or(|(k, _)| *k != key) {
            // Move out the old scratch first. Two full shortcut metrics must never coexist.
            let mut edges = self.active.take().map(|(_, e)| e).unwrap_or_default();
            metric::customize(&self.graph, self.weights(bin)?, &mut edges);
            self.active = Some((key, edges));
        }
        Ok(Prepared {
            graph: &self.graph,
            edges: &self.active.as_ref().unwrap().1,
        })
    }
    /// Group requests by effective metric, process each group in parallel in the
    /// caller's Rayon pool and restore request order. Unreachable routes are None.
    pub fn batch(&mut self, requests: &[Request]) -> Result<Vec<Option<Route>>> {
        let mut groups = BTreeMap::new();
        for (i, q) in requests.iter().enumerate() {
            let b = self.bins.bin(q.departure);
            let key = self.columns.contains_key(&b).then_some(b);
            groups.entry(key).or_insert_with(Vec::new).push(i);
        }
        let mut out = vec![None; requests.len()];
        for indices in groups.into_values() {
            let view = self.prepare(self.bins.bin(requests[indices[0]].departure))?;
            let paths = indices
                .par_iter()
                .map(|&i| {
                    let q = requests[i];
                    SCRATCH.with(|w| view.route(q.from, q.to, &mut w.borrow_mut()))
                })
                .collect::<Result<Vec<_>>>()?;
            for (i, path) in indices.into_iter().zip(paths) {
                out[i] = path;
            }
        }
        Ok(out)
    }
}

/// Parse a non-wrapping service-day clock without rounding across bin boundaries.
pub fn departure(text: &str) -> Result<Duration> {
    let mut tokens = text.split(':');
    let hour: u64 = tokens.next().context("missing hours")?.parse()?;
    let minute: u64 = tokens.next().context("missing minutes")?.parse()?;
    let sec = tokens.next().context("missing seconds")?;
    let (sec, fraction) = sec.split_once('.').unwrap_or((sec, ""));
    let second: u64 = sec.parse()?;
    ensure!(
        tokens.next().is_none()
            && minute < 60
            && second < 60
            && fraction.len() <= 9
            && fraction.bytes().all(|c| c.is_ascii_digit())
            && !text.ends_with('.'),
        "invalid service-day clock {text}"
    );
    let ns = if fraction.is_empty() {
        0
    } else {
        fraction.parse::<u32>()? * 10u32.pow(9 - fraction.len() as u32)
    };
    let seconds = hour
        .checked_mul(3600)
        .and_then(|s| s.checked_add(minute * 60 + second))
        .context("service-day clock out of range")?;
    Ok(Duration::new(seconds, ns))
}
