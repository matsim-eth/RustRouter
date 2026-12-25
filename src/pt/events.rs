//! Shared reverse departure graph. No cost estimates are reused across cost models.
use super::regional_bounds::floor;
use super::{
    cost::{CostModel, EventProfiles},
    model::Timetable,
};
use anyhow::{Result, ensure};
use rayon::prelude::*;
const NONE: u32 = u32::MAX;
struct Edge {
    next: u32,
    cost: f32,
}
struct Row {
    stay: Edge,
    later: Edge,
    first_edge: u32,
    ride: f32,
}
#[derive(Default)]
struct Graph {
    rows: Vec<Row>,
    edges: Vec<Edge>,
}
#[derive(Default)]
pub(crate) struct Events {
    cells: Vec<Column>,
}
// The coarse format stores a downward-rounded cost, not a travel time.
// Reserve the last code for unreachable states. Large finite values saturate.
enum Column {
    Compact(Box<[u8]>),
    Fine(Box<[u16]>),
}
impl Column {
    fn encode(costs: Vec<f64>, format: EventProfiles) -> Self {
        match format {
            EventProfiles::Compact => Self::Compact(
                costs
                    .into_iter()
                    .map(|v| {
                        if v.is_infinite() {
                            u8::MAX
                        } else {
                            ((v * 16.) as u8).min(u8::MAX - 1)
                        }
                    })
                    .collect(),
            ),
            EventProfiles::Fine => Self::Fine(
                costs
                    .into_iter()
                    .map(|v| {
                        if v.is_infinite() {
                            u16::MAX
                        } else {
                            ((v * 4096.) as u16).min(u16::MAX - 1)
                        }
                    })
                    .collect(),
            ),
            EventProfiles::Off => unreachable!("profiles disabled"),
        }
    }
    fn lower(&self, id: usize) -> f64 {
        match self {
            Self::Compact(row) => match row[id] {
                u8::MAX => f64::INFINITY,
                b => f64::from(b) / 16.,
            },
            Self::Fine(row) => match row[id] {
                u16::MAX => f64::INFINITY,
                b => f64::from(b) / 4096.,
            },
        }
    }
}
impl Events {
    pub fn enabled(&self) -> bool {
        !self.cells.is_empty()
    }
    pub fn allocated_bytes(&self) -> usize {
        self.cells.capacity() * size_of::<Column>()
            + self
                .cells
                .iter()
                .map(|c| match c {
                    Column::Fine(v) => size_of_val(&v[..]),
                    Column::Compact(v) => v.len(),
                })
                .sum::<usize>()
    }
    pub fn build(t: &Timetable, m: &CostModel) -> Result<Self> {
        let format = m.search.event_profiles;
        if format == EventProfiles::Off || t.connections.is_empty() {
            return Ok(Self::default());
        }
        let Some(region) = &m.index.regional else {
            return Ok(Self::default());
        };
        let count = m.search.regional_bound_cells.min(t.stops.len());
        let graph = Graph::new(t, m)?;
        // Bound temporary reverse scans even in a wide host pool. One sweep
        // needs two f64s per connection plus the terminal walking costs.
        let scratch = t
            .connections
            .len()
            .saturating_mul(16)
            .saturating_add(t.stops.len().saturating_mul(8));
        let parallelism = ((512usize << 20) / scratch.max(1)).clamp(1, count);
        let cells = (0..count)
            .into_par_iter()
            .with_min_len(count.div_ceil(parallelism))
            .map(|cell| {
                let mut terminal = vec![f64::INFINITY; t.stops.len()];
                for (i, cost) in terminal.iter_mut().enumerate() {
                    if region.cell(i as u32) == cell {
                        *cost = 0.;
                        continue;
                    }
                    for e in t.walking_from(i as u32) {
                        if region.cell(e.to) == cell {
                            *cost = cost.min(e.duration as f64 * m.walk);
                        }
                    }
                }
                Column::encode(graph.reverse(t, &terminal), format)
            })
            .collect();
        Ok(Self { cells })
    }
    #[inline]
    pub fn lower(&self, id: usize, targets: &[(usize, f64)]) -> f64 {
        targets
            .iter()
            .map(|&(cell, walk)| self.cells[cell].lower(id) + walk)
            .fold(f64::INFINITY, f64::min)
    }
}
impl Graph {
    fn new(t: &Timetable, m: &CostModel) -> Result<Self> {
        ensure!(
            t.connections.len() < NONE as usize,
            "too many connections for PT profiles"
        );
        let len = t.connections.len();
        let mut next_trip = vec![NONE; t.trips.len()];
        let mut next_stop = vec![NONE; t.stops.len()];
        let mut edges = Vec::new();
        let mut rows = Vec::with_capacity(len);
        // Stop-specific waiting slope. Reduce it when waiting through a vehicle's
        // dwell could otherwise make the residual ride charge negative.
        let mut waits = vec![m.wait; t.stops.len()];

        for c in &t.connections {
            let rate = m.rates[m.trip_modes[c.trip as usize]];
            if c.pickup && c.departure > c.boarding_arrival {
                let r = rate
                    + (c.arrival - c.departure) as f64 * rate
                        / (c.departure - c.boarding_arrival) as f64;
                waits[c.from as usize] = waits[c.from as usize].min(r);
            }
        }

        for (i, c) in t.connections.iter().enumerate().rev() {
            let wait = waits[c.from as usize];
            let mode = m.trip_modes[c.trip as usize];
            let rate = m.rates[mode];
            let stay = std::mem::replace(&mut next_trip[c.trip as usize], i as u32);
            let later = if c.pickup {
                std::mem::replace(&mut next_stop[c.from as usize], i as u32)
            } else {
                NONE
            };
            let offset = edges.len();
            if c.dropoff {
                for e in m.index.transfers(c.to as usize) {
                    let ready = c.arrival.saturating_add(e.duration);
                    let Some(j) = m.index.local.first_boarding(t, e.to as usize, ready) else {
                        continue;
                    };
                    let penalty = if m.dynamic {
                        0.0
                    } else {
                        m.index.minimum_change(e.to, mode)
                    };

                    let wait = waits[e.to as usize];
                    let cost = e.duration as f64 * m.walk
                        + penalty
                        + (t.connections[j as usize].departure - ready) as f64 * wait;
                    edges.push(Edge {
                        next: j,
                        cost: floor(cost),
                    });
                }
            }
            rows.push(Row {
                stay: Edge {
                    next: stay,
                    cost: floor(if stay != NONE {
                        (t.connections[stay as usize].arrival - c.arrival) as f64 * rate
                    } else {
                        f64::INFINITY
                    }),
                },
                later: Edge {
                    next: later,
                    cost: floor(if later != NONE {
                        (t.connections[later as usize].departure - c.departure) as f64 * wait
                    } else {
                        f64::INFINITY
                    }),
                },
                first_edge: u32::try_from(offset)?,
                ride: floor(
                    (c.arrival - c.departure) as f64 * rate
                        - (c.departure - c.boarding_arrival) as f64 * (wait - rate).max(0.),
                ),
            });
        }
        rows.reverse();
        Ok(Self { rows, edges })
    }
    // after[i] is the cheapest relaxed continuation on arrival. board[i]
    // allows the passenger to skip this departure for a later one.
    fn reverse(&self, t: &Timetable, final_walk: &[f64]) -> Vec<f64> {
        let end = t.connections.len();
        let mut after = vec![f64::INFINITY; end];
        let mut board = vec![f64::INFINITY; end];
        // For equal departure times a zero-time transfer may point backwards.
        // Relax the whole group, falling back to an optimistic zero after 11 passes.
        let mut hi = end;
        while hi > 0 {
            let mut lo = hi - 1;
            while lo > 0 && t.connections[lo - 1].departure == t.connections[hi - 1].departure {
                lo -= 1;
            }
            let mut step = 0;
            loop {
                let mut changed = false;
                let mut repeat = false;
                for i in (lo..hi).rev() {
                    let row = &self.rows[i];
                    let c = t.connections[i];
                    let mut best = if c.dropoff {
                        final_walk[c.to as usize]
                    } else {
                        f64::INFINITY
                    };
                    if (row.stay.next as usize) < end {
                        best = best.min(row.stay.cost as f64 + after[row.stay.next as usize]);
                    }
                    let limit = if i == 0 {
                        self.edges.len()
                    } else {
                        self.rows[i - 1].first_edge as usize
                    };
                    for e in &self.edges[row.first_edge as usize..limit] {
                        if (e.next as usize) < end {
                            if e.next as usize <= i {
                                repeat = true;
                            }
                            let tail = if step > 10 && e.next as usize <= i {
                                0.0
                            } else {
                                board[e.next as usize]
                            };
                            best = best.min(e.cost as f64 + tail);
                        }
                    }
                    changed |= after[i] != best;
                    after[i] = best;
                    if c.pickup {
                        let mut price = row.ride as f64 + best;
                        if (row.later.next as usize) < end {
                            price =
                                price.min(row.later.cost as f64 + board[row.later.next as usize]);
                        }
                        changed |= board[i] != price;
                        board[i] = price;
                    }
                }
                if !repeat || !changed || step > 10 {
                    break;
                }
                step += 1;
            }
            hi = lo;
        }
        after
    }
}
