//! Defines explicit disutility coefficients and compiles string modes into compact routing indices.
use crate::{model::Timetable, time::Time};
use anyhow::{Result, ensure};
use serde::{Deserialize, Serialize};
use std::{collections::BTreeMap, sync::Arc};

/// Independent exact accelerations; disabling them provides a reference search for differential tests.
#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct SearchOptions {
    pub local_connections: bool,
    pub network_partition: bool,
    pub transfer_blocks: bool,
    pub local_bounds: bool,
    pub local_bound_settlements: usize,
    pub temporal_pruning: bool,
    pub regional_bound_cells: usize,
    pub destination_bounds: bool,
    pub cross_round_dominance: bool,
    pub sorted_transfers: bool,
    pub boarding_index: bool,
}
impl Default for SearchOptions {
    fn default() -> Self {
        Self {
            local_connections: true,
            network_partition: true,
            transfer_blocks: false,
            local_bounds: true,
            local_bound_settlements: 1024,
            temporal_pruning: true,
            regional_bound_cells: 128,
            destination_bounds: true,
            cross_round_dominance: true,
            sorted_transfers: true,
            boarding_index: true,
        }
    }
}
impl SearchOptions {
    pub fn disabled() -> Self {
        Self {
            local_connections: false,
            network_partition: false,
            transfer_blocks: false,
            local_bounds: false,
            local_bound_settlements: 0,
            temporal_pruning: false,
            regional_bound_cells: 0,
            destination_bounds: false,
            cross_round_dominance: false,
            sorted_transfers: false,
            boarding_index: false,
        }
    }
}

/// Positive disutility units (the negative of MATSim utility); time rates are per hour.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Costs {
    pub walk_per_hour: f64,
    pub wait_per_hour: f64,
    pub other_per_hour: f64,
    pub modes_per_hour: BTreeMap<String, f64>,
    pub transfer_base: f64,
    pub transfer_per_travel_hour: f64,
    pub transfer_min: f64,
    pub transfer_max: f64,
    pub mode_transfers: Vec<ModeTransfer>,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ModeTransfer {
    pub from: String,
    pub to: String,
    pub cost: f64,
}
impl Default for Costs {
    fn default() -> Self {
        Self {
            walk_per_hour: 1.0,
            wait_per_hour: 1.0,
            other_per_hour: 1.0,
            modes_per_hour: BTreeMap::new(),
            transfer_base: 0.0,
            transfer_per_travel_hour: 0.0,
            transfer_min: 0.0,
            transfer_max: f64::INFINITY,
            mode_transfers: Vec::new(),
        }
    }
}
impl Costs {
    pub fn validate(&self) -> Result<()> {
        for rate in [
            self.walk_per_hour,
            self.wait_per_hour,
            self.other_per_hour,
            self.transfer_per_travel_hour,
        ]
        .into_iter()
        .chain(self.modes_per_hour.values().copied())
        {
            ensure!(
                rate.is_finite() && rate >= 0.0,
                "cost rates must be finite and nonnegative"
            );
        }
        ensure!(
            self.transfer_base.is_finite(),
            "transfer_base must be finite"
        );
        ensure!(
            !self.transfer_min.is_nan()
                && !self.transfer_max.is_nan()
                && self.transfer_min <= self.transfer_max,
            "invalid transfer bounds"
        );
        ensure!(
            self.mode_transfers.is_empty() || self.transfer_per_travel_hour == 0.0,
            "SwissRailRaptor forbids time-dependent and mode-specific transfer penalties together"
        );
        let mut pairs = std::collections::HashSet::new();
        for p in &self.mode_transfers {
            ensure!(
                !p.from.is_empty()
                    && !p.to.is_empty()
                    && p.cost.is_finite()
                    && pairs.insert((&p.from, &p.to)),
                "invalid/duplicate mode transfer"
            );
        }
        // Nonnegative increments are needed for bounded-cost pruning and cycle dominance.
        for value in std::iter::once(self.transfer_base).chain(
            self.mode_transfers
                .iter()
                .map(|p| self.transfer_base + p.cost),
        ) {
            let clamped = value.clamp(self.transfer_min, self.transfer_max);
            ensure!(
                clamped.is_finite() && clamped >= 0.0,
                "effective transfer penalties must be finite and nonnegative"
            );
        }
        Ok(())
    }
}

/// Immutable compiled coefficients shared by every query worker.
pub struct CostModel {
    pub(crate) index: Arc<crate::search_index::SearchIndex>,
    pub(crate) search: SearchOptions,
    pub(crate) walk: f64,
    pub(crate) wait: f64,
    pub(crate) max_time_rate: f64,
    pub(crate) min_time_rate: f64,
    pub(crate) trip_modes: Arc<[usize]>,
    mode_names: Arc<[String]>,
    pub(crate) rates: Vec<f64>,
    pub(crate) transfers: Vec<f64>,
    pub(crate) dynamic: bool,
    settings: Costs,
}
impl CostModel {
    pub fn new(t: &Timetable, settings: &Costs) -> Result<Self> {
        Self::with_search_options(t, settings, SearchOptions::default())
    }
    pub fn with_search_options(
        t: &Timetable,
        settings: &Costs,
        search: SearchOptions,
    ) -> Result<Self> {
        settings.validate()?;
        ensure!(
            search.regional_bound_cells <= 1024,
            "regional_bound_cells must be between 0 and 1024"
        );
        let mut modes = BTreeMap::new();
        let mut rates = Vec::new();
        let trip_modes: Vec<usize> = t
            .trips
            .iter()
            .map(|trip| {
                let next = modes.len();
                *modes.entry(trip.mode.clone()).or_insert_with(|| {
                    rates.push(
                        settings
                            .modes_per_hour
                            .get(&trip.mode)
                            .copied()
                            .unwrap_or(settings.other_per_hour)
                            / 3_600_000.0,
                    );
                    next
                })
            })
            .collect();
        let mut transfers = vec![
            settings
                .transfer_base
                .clamp(settings.transfer_min, settings.transfer_max);
            modes.len() * modes.len()
        ];
        for p in &settings.mode_transfers {
            if let (Some(&from), Some(&to)) = (modes.get(&p.from), modes.get(&p.to)) {
                transfers[from * modes.len() + to] = (settings.transfer_base + p.cost)
                    .clamp(settings.transfer_min, settings.transfer_max);
            }
        }
        let walk = settings.walk_per_hour / 3_600_000.0;
        let wait = settings.wait_per_hour / 3_600_000.0;
        let index = crate::search_index::SearchIndex::new(
            t,
            walk,
            &trip_modes,
            &rates,
            &transfers,
            &search,
        );
        let mut mode_names = vec![String::new(); modes.len()];
        for (name, index) in modes {
            mode_names[index] = name;
        }
        Ok(Self {
            index: Arc::new(index),
            search,
            walk,
            wait,
            max_time_rate: rates.iter().copied().fold(wait, f64::max),
            min_time_rate: rates.iter().copied().fold(wait.min(walk), f64::min),
            trip_modes: trip_modes.into(),
            mode_names: mode_names.into(),
            rates,
            transfers,
            dynamic: settings.transfer_per_travel_hour > 0.0,
            settings: settings.clone(),
        })
    }
    /// Compile new costs while sharing this model's optimistic search indexes.
    ///
    /// The template's walking, per-mode travel and effective mode-pair transfer
    /// costs must be componentwise lower bounds on the requested costs. Free
    /// waiting in the relaxed graph makes its waiting coefficient irrelevant.
    /// Every path potential and transfer/boarding minimum therefore remains
    /// admissible. Actual route costs and dominance use the new coefficients.
    ///
    /// This creates no timetable/index copies and does not mutate the template;
    /// different candidate models may be queried concurrently against the same
    /// timetable used to construct the template. Cheaper costs are rejected.
    pub fn with_costs_using_lower_bounds(&self, settings: &Costs) -> Result<Self> {
        settings.validate()?;
        let walk = settings.walk_per_hour / 3_600_000.0;
        let wait = settings.wait_per_hour / 3_600_000.0;
        let rates: Vec<_> = self
            .mode_names
            .iter()
            .map(|name| {
                settings
                    .modes_per_hour
                    .get(name)
                    .copied()
                    .unwrap_or(settings.other_per_hour)
                    / 3_600_000.0
            })
            .collect();
        let modes: BTreeMap<_, _> = self
            .mode_names
            .iter()
            .enumerate()
            .map(|(index, name)| (name.as_str(), index))
            .collect();
        let mut transfers = vec![
            settings
                .transfer_base
                .clamp(settings.transfer_min, settings.transfer_max);
            rates.len() * rates.len()
        ];
        for penalty in &settings.mode_transfers {
            if let (Some(&from), Some(&to)) = (
                modes.get(penalty.from.as_str()),
                modes.get(penalty.to.as_str()),
            ) {
                transfers[from * rates.len() + to] = (settings.transfer_base + penalty.cost)
                    .clamp(settings.transfer_min, settings.transfer_max);
            }
        }
        ensure!(
            walk >= self.walk,
            "walking cost is below the shared index lower bound"
        );
        ensure!(
            rates
                .iter()
                .zip(&self.rates)
                .all(|(new, floor)| new >= floor),
            "in-vehicle cost is below a shared index lower bound"
        );
        ensure!(
            transfers
                .iter()
                .zip(&self.transfers)
                .all(|(new, floor)| new >= floor),
            "transfer cost is below a shared index lower bound"
        );
        Ok(Self {
            index: Arc::clone(&self.index),
            search: self.search,
            trip_modes: Arc::clone(&self.trip_modes),
            mode_names: Arc::clone(&self.mode_names),
            walk,
            wait,
            max_time_rate: rates.iter().copied().fold(wait, f64::max),
            min_time_rate: rates.iter().copied().fold(wait.min(walk), f64::min),
            rates,
            transfers,
            dynamic: settings.transfer_per_travel_hour > 0.0,
            settings: settings.clone(),
        })
    }
    pub fn index_summary(&self) -> crate::search_index::IndexSummary {
        self.index.summary()
    }
    pub(crate) fn transfer(&self, from: usize, to: usize) -> f64 {
        self.transfers[from * self.rates.len() + to]
    }
    pub(crate) fn total_dynamic_penalty(&self, transfers: usize, first: Time, last: Time) -> f64 {
        if !self.dynamic {
            return 0.0;
        }
        transfers as f64
            * (self.settings.transfer_base
                + self.settings.transfer_per_travel_hour * last.saturating_sub(first) as f64
                    / 3_600_000.0)
                .clamp(self.settings.transfer_min, self.settings.transfer_max)
    }
}
