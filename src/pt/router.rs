//! Shared native entry point for host applications, with no global handle or protocol.
use super::{
    config::{Config, Input},
    endpoints,
    engine::Engine,
    loading::{self, Format, Settings},
    time,
    weighted::ResultJourney,
};
use anyhow::{Result, ensure};
use std::{path::Path, sync::Arc};

/// One prepared timetable and one served-stop index. Share this across queries.
pub struct Router {
    config: Config,
    engine: Engine,
    settings: Settings,
    endpoints: endpoints::Index,
}

impl Router {
    /// Resolve a local input using the same optional parameter overrides as the clients.
    /// Supplying a pool overrides the input's thread count and avoids nested worker pools.
    pub fn open(
        path: &Path,
        format: Format,
        parameters: serde_json::Value,
        pool: Option<Arc<rayon::ThreadPool>>,
    ) -> Result<Self> {
        let (mut config, settings, matsim) = loading::load(path, format, parameters)?;
        let pool = match pool {
            Some(pool) => {
                config.execution.threads = pool.current_num_threads();
                pool
            }
            None => Arc::new(
                rayon::ThreadPoolBuilder::new()
                    .num_threads(config.execution.threads)
                    .build()?,
            ),
        };
        let options = if let Input::Matsim { path, .. } = &config.input {
            loading::schedule_options(path)?
        } else {
            Default::default()
        };
        let engine = pool.install(|| loading::engine(&config, matsim, &options.0, pool.clone()))?;
        let endpoints = endpoints::Index::new(&engine.timetable, &options.1, &options.2);
        Ok(Self {
            config,
            engine,
            settings,
            endpoints,
        })
    }

    /// Effective routing and timetable settings after loading.
    pub fn config(&self) -> &Config {
        &self.config
    }

    /// Effective stop search and direct walk comparison parameters.
    pub fn settings(&self) -> &Settings {
        &self.settings
    }

    /// Borrow the engine for exact stop queries and ordered batches.
    pub fn engine(&self) -> &Engine {
        &self.engine
    }

    /// Door-to-door routing in timetable coordinates, using service-day milliseconds.
    /// None includes journeys rejected by the direct walking comparison.
    pub fn route_coordinates(
        &self,
        origin: [f64; 2],
        destination: [f64; 2],
        departure: time::Time,
    ) -> Result<Option<ResultJourney>> {
        self.route_coordinates_with_hint(origin, destination, departure, &[])
    }
    /// Use prior rides [first connection, last connection] as an optional
    /// search hint. Both indices are inclusive. Reprice against the current
    /// timetable, stops and costs. Invalid and missed rides are harmless.
    pub fn route_coordinates_with_hint(
        &self,
        origin: [f64; 2],
        destination: [f64; 2],
        departure: time::Time,
        rides: &[[u32; 2]],
    ) -> Result<Option<ResultJourney>> {
        ensure!(departure != time::NEVER, "invalid departure time");
        self.endpoints.route(
            &self.engine,
            &self.config,
            &self.settings,
            origin,
            destination,
            departure,
            rides,
        )
    }
}
