//! Car sessions for the existing native protocol. Serialize updates per router, parallelize batches.
use super::{NEXT, StopQuery, envelope};
use anyhow::{Context, Result, anyhow, ensure};
use multimodal_matsim_router::car::{
    self, Router, TimeBins,
    matsim::{LinkNames, Network},
};
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    sync::{Arc, Mutex, OnceLock, RwLock, atomic::Ordering},
};

struct Session {
    net: LinkNames,
    router: Mutex<Router>,
    pool: rayon::ThreadPool,
}
type Registry = RwLock<HashMap<i64, Arc<Session>>>;
fn registry() -> &'static Registry {
    static CARS: OnceLock<Registry> = OnceLock::new();
    CARS.get_or_init(Default::default)
}
fn session(id: i64) -> Result<Arc<Session>> {
    registry()
        .read()
        .map_err(|_| anyhow!("car registry poisoned"))?
        .get(&id)
        .cloned()
        .context("unknown or closed car router")
}

pub(super) fn open(path: &str, bins: TimeBins, threads: usize) -> Result<i64> {
    bins.validate()?;
    ensure!((1..=1024).contains(&threads), "invalid car threads");
    let (engine, net) = Network::read(path.as_ref())?.into_router(bins)?;
    let router = Mutex::new(engine);
    let pool = rayon::ThreadPoolBuilder::new()
        .num_threads(threads)
        .build()?;
    let id = NEXT.fetch_add(1, Ordering::Relaxed);
    ensure!(id > 0, "router handle overflow");
    registry()
        .write()
        .map_err(|_| anyhow!("car registry poisoned"))?
        .insert(id, Arc::new(Session { net, router, pool }));
    Ok(id)
}
pub(super) fn close(id: i64) -> Result<()> {
    registry()
        .write()
        .map_err(|_| anyhow!("car registry poisoned"))?
        .remove(&id);
    Ok(())
}

pub(super) fn update(id: i64, bin: u32, seconds: HashMap<String, f32>) -> Result<Value> {
    let host = session(id)?;
    let mut router = host
        .router
        .lock()
        .map_err(|_| anyhow!("car router poisoned"))?;
    let mut column = router.weights(bin)?.to_vec();
    for (name, time) in seconds {
        column[host.net.id(&name)? as usize] = time;
    }
    router.set_weights(bin, column)?;
    Ok(Value::Null)
}

pub(super) fn batch(id: i64, queries: Vec<StopQuery>) -> Result<Value> {
    let host = session(id)?;
    let parsed: Vec<Result<_>> = queries
        .into_iter()
        .map(|q| {
            Ok(car::Request {
                from: host.net.id(&q.from)?,
                to: host.net.id(&q.to)?,
                departure: car::departure(&q.departure)?,
            })
        })
        .collect();
    let valid: Vec<_> = parsed
        .iter()
        .filter_map(|item| item.as_ref().ok().copied())
        .collect();
    let mut router = host
        .router
        .lock()
        .map_err(|_| anyhow!("car router poisoned"))?;
    let bins = router.bins();
    let engine: &mut Router = &mut router;
    let mut routes = host.pool.install(|| engine.batch(&valid))?.into_iter();
    drop(router);
    Ok(Value::Array(parsed.into_iter().map(|q|envelope(q.map(|query|{
        match routes.next().expect("one route per valid request"){
            None=>Value::Null,
            Some(path)=>json!({"bin":bins.bin(query.departure),"travel_s":path.travel_time().as_secs_f64(),
                "links":path.links.iter().map(|&i|&host.net.names[i as usize]).collect::<Vec<_>>()})
        }
    }))).collect()))
}
