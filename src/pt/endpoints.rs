//! Indexes served stops once and constructs request-local walking endpoints with bounded retries.
use crate::pt::loading::{self, Settings};
use crate::pt::{
    config::Config,
    engine::Engine,
    model::Timetable,
    time,
    weighted::{ResultJourney, Workspace},
};
use anyhow::Result;
use std::cell::RefCell;
thread_local! {static WORKSPACE:RefCell<Workspace>=RefCell::default();}
pub struct Index {
    spatial: crate::pt::coordinate_index::CoordinateIndex,
}
impl Index {
    pub fn new(t: &Timetable, a: &loading::StopTimes, e: &loading::StopTimes) -> Self {
        Self {
            spatial: crate::pt::coordinate_index::CoordinateIndex::new(
                t,
                t.stops
                    .iter()
                    .map(|s| a.get(&s.id).copied().unwrap_or(0.))
                    .collect(),
                t.stops
                    .iter()
                    .map(|s| e.get(&s.id).copied().unwrap_or(0.))
                    .collect(),
            )
            .expect("validated stop durations"),
        }
    }
    #[allow(clippy::too_many_arguments)]
    pub fn route(
        &self,
        engine: &Engine,
        config: &Config,
        settings: &Settings,
        origin: [f64; 2],
        destination: [f64; 2],
        departure: time::Time,
        rides: &[[u32; 2]],
    ) -> Result<Option<ResultJourney>> {
        let q = crate::pt::coordinate_routing::Request {
            origin,
            destination,
            departure,
            max_boardings: config.routing.max_boardings,
            max_duration: time::seconds(config.routing.max_duration_seconds)?,
            radius: settings.search_radius_m,
            extension: settings.extension_radius_m,
            speed: config.preprocessing.walking_speed_m_s,
            walk_per_second: config.routing.costs.walk_per_hour / 3600.,
            direct_factor: settings.direct_walk_factor,
        };
        let costs = engine.cost_model()?;
        WORKSPACE.with(|w| {
            Ok(crate::pt::coordinate_routing::route_seeded(
                &engine.timetable,
                &self.spatial,
                costs,
                &q,
                settings.policy,
                &mut w.borrow_mut(),
                rides,
            )?
            .journey)
        })
    }
}
