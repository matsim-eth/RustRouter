//! Streams ordered coordinate journeys through a bounded native scheduling window.
use super::{Service, engines};
use anyhow::{Context, Result, anyhow, ensure};
use multimodal_matsim_router::{time, weighted::ResultJourney};
use std::{
    collections::BTreeMap,
    panic::{AssertUnwindSafe, catch_unwind},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    thread::JoinHandle,
};

/// Native-coordinate request. Clocks are service-day seconds, including >24h;
/// fractional values round upwards to the next millisecond, as native durations do.
#[derive(Clone, Copy, Debug)]
#[repr(C)]
pub struct Query {
    pub origin_x: f64,
    pub origin_y: f64,
    pub destination_x: f64,
    pub destination_y: f64,
    pub departure: f64,
}
pub type Item = Result<Option<ResultJourney>>;
enum Event {
    Complete(usize, Item),
    Consumed,
    Stop,
}

/// Uses the engine's persistent pool and one lightweight coordination thread.
/// Only one active query per worker is dispatched; completed results use a
/// bounded window. No pool worker waits for consumer credits or owns a private
/// backlog, so independent streams can always make progress on the same engine.
pub struct Stream {
    count: usize,
    emitted: usize,
    control: mpsc::Sender<Event>,
    results: mpsc::Receiver<(usize, Item)>,
    pending: BTreeMap<usize, Item>,
    cancelled: Arc<AtomicBool>,
    coordinator: Option<JoinHandle<()>>,
}
impl Stream {
    /// Own numeric input once; invalid rows remain ordered per-request errors.
    pub fn open(id: i64, queries: Vec<Query>, max_pending: usize) -> Result<Self> {
        ensure!(max_pending > 0, "max_pending must be positive");
        let service = engines()
            .read()
            .map_err(|_| anyhow!("engine registry poisoned"))?
            .get(&id)
            .cloned()
            .context("router is closed or handle is unknown")?;
        service.engine.cost_model()?;
        let count = queries.len();
        let window = max_pending.min(count).max(1);
        let (control, events) = mpsc::channel();
        let (output, results) = mpsc::sync_channel(window);
        let cancelled = Arc::new(AtomicBool::new(false));
        let thread_cancelled = Arc::clone(&cancelled);
        let thread_control = control.clone();
        let coordinator = std::thread::Builder::new()
            .name("mmrouter-coordinates".into())
            .spawn(move || {
                coordinate(
                    service,
                    Arc::new(queries),
                    window,
                    thread_control,
                    events,
                    output,
                    thread_cancelled,
                );
            })
            .context("starting coordinate coordinator")?;
        Ok(Self {
            count,
            emitted: 0,
            control,
            results,
            pending: BTreeMap::new(),
            cancelled,
            coordinator: Some(coordinator),
        })
    }
    /// Fetch up to `count` ordered output rows while Rust keeps the pool occupied.
    pub fn next_batch(&mut self, count: usize) -> Result<Vec<Item>> {
        ensure!(count > 0, "batch size must be positive");
        let mut rows = Vec::with_capacity(count.min(self.count - self.emitted));
        while rows.len() < count && self.emitted < self.count {
            let result = loop {
                if let Some(result) = self.pending.remove(&self.emitted) {
                    break result;
                }
                let (index, result) = self
                    .results
                    .recv()
                    .context("native coordinate workers stopped")?;
                if index == self.emitted {
                    break result;
                }
                self.pending.insert(index, result);
            };
            self.emitted += 1;
            // End-of-stream credits need not be received after the coordinator exits.
            let _ = self.control.send(Event::Consumed);
            rows.push(result);
        }
        Ok(rows)
    }
}
impl Drop for Stream {
    fn drop(&mut self) {
        self.cancelled.store(true, Ordering::Release);
        let _ = self.control.send(Event::Stop);
        if let Some(thread) = self.coordinator.take() {
            let _ = thread.join();
        }
    }
}
fn coordinate(
    service: Arc<Service>,
    queries: Arc<Vec<Query>>,
    window: usize,
    control: mpsc::Sender<Event>,
    events: mpsc::Receiver<Event>,
    output: mpsc::SyncSender<(usize, Item)>,
    cancelled: Arc<AtomicBool>,
) {
    let mut next = 0;
    let mut consumed = 0;
    let mut active = 0;
    loop {
        while !cancelled.load(Ordering::Acquire)
            && next < queries.len()
            && next < consumed + window
            && active < service.config.execution.threads
        {
            let index = next;
            next += 1;
            active += 1;
            let engine = Arc::clone(&service);
            let requests = Arc::clone(&queries);
            let sender = control.clone();
            let cancel = Arc::clone(&cancelled);
            service.engine.spawn_query(move || {
                let result = if cancel.load(Ordering::Acquire) {
                    Err(anyhow!("coordinate stream closed"))
                } else {
                    catch_unwind(AssertUnwindSafe(|| {
                        let q = requests[index];
                        engine.endpoints.route_at(
                            &engine.engine,
                            &engine.config,
                            &engine.settings,
                            [q.origin_x, q.origin_y],
                            [q.destination_x, q.destination_y],
                            time::seconds(q.departure)?,
                        )
                    }))
                    .unwrap_or_else(|_| Err(anyhow!("native coordinate query panicked")))
                };
                // The coordinator owns the engine until every completed message arrives;
                // a pool worker must never be its own pool's last owner.
                drop(engine);
                drop(requests);
                let _ = sender.send(Event::Complete(index, result));
            });
        }
        if active == 0 && (next == queries.len() || cancelled.load(Ordering::Acquire)) {
            break;
        }
        match events.recv() {
            Ok(Event::Complete(index, result)) => {
                active -= 1;
                // At most `window` results are outstanding, so this send never
                // blocks a full native pool behind an undrained consumer.
                if !cancelled.load(Ordering::Acquire) && output.send((index, result)).is_err() {
                    cancelled.store(true, Ordering::Release);
                }
            }
            Ok(Event::Consumed) => consumed += 1,
            Ok(Event::Stop) | Err(_) => cancelled.store(true, Ordering::Release),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn handle() -> i64 {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../examples/interop/router.toml");
        crate::open_input(
            path.to_str().unwrap(),
            "auto",
            serde_json::json!({"execution":{"threads":2}}),
        )
        .unwrap()
    }
    fn query() -> Query {
        Query {
            origin_x: 0.,
            origin_y: 0.,
            destination_x: 1000.,
            destination_y: 0.,
            departure: 28740.,
        }
    }
    #[test]
    fn ordered_stream_matches_scalar_including_errors_and_survives_engine_close() {
        let id = handle();
        let expected:serde_json::Value=serde_json::from_str(&crate::request(id,
            r#"{"op":"route_coordinates","origin":[0,0],"destination":[1000,0],"departure":"07:59:00"}"#)).unwrap();
        let mut queries = vec![query(); 31];
        queries[7].origin_x = f64::NAN;
        queries[19].departure = -1.;
        let mut stream = Stream::open(id, queries, 3).unwrap();
        crate::close(id).unwrap();
        let mut rows = Vec::new();
        loop {
            let part = stream.next_batch(2).unwrap();
            if part.is_empty() {
                break;
            }
            rows.extend(part);
        }
        assert_eq!(rows.len(), 31);
        for (i, row) in rows.into_iter().enumerate() {
            if i == 7 || i == 19 {
                assert!(row.is_err());
            } else {
                assert_eq!(
                    serde_json::to_value(row.unwrap()).unwrap(),
                    expected["result"]
                );
            }
        }
        assert!(stream.pending.len() <= 3);
    }
    #[test]
    fn concurrent_streams_do_not_park_the_pool_behind_an_undrained_consumer() {
        let id = handle();
        let first = Stream::open(id, vec![query(); 1000], 3).unwrap();
        let mut second = Stream::open(id, vec![query(); 11], 4).unwrap();
        assert_eq!(second.next_batch(11).unwrap().len(), 11);
        drop(first);
        drop(second);
        crate::close(id).unwrap();
    }
    #[test]
    fn empty_invalid_and_early_close_are_well_defined() {
        let id = handle();
        assert!(Stream::open(id, vec![], 0).is_err());
        assert!(Stream::open(-1, vec![], 3).is_err());
        let mut empty = Stream::open(id, vec![], 3).unwrap();
        assert!(empty.next_batch(0).is_err());
        assert!(empty.next_batch(2).unwrap().is_empty());
        drop(empty);
        drop(Stream::open(id, vec![query(); 10000], 3).unwrap());
        crate::close(id).unwrap();
    }
}
