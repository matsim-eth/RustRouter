//! Bridges MATSim snapshots and numeric queries to shared immutable native routing data.
use crate::boundary;
mod diagnostics;
mod snapshot;
use diagnostics::Diagnostics;
use std::time::Instant;

use anyhow::{Context, Result, anyhow, ensure};
use jni::{
    JNIEnv,
    objects::{JClass, JIntArray, JString},
    sys::{jdouble, jdoubleArray, jint, jlong},
};
use multimodal_matsim_router::{
    cost::CostModel,
    model::Timetable,
    routing::Leg,
    weighted::{self, Endpoint, Query, Workspace},
};
use std::{
    cell::RefCell,
    collections::HashMap,
    sync::{
        Arc, OnceLock, RwLock,
        atomic::{AtomicI64, Ordering},
    },
};

struct Router {
    diagnostics: Arc<Diagnostics>,
    timetable: Timetable,
    costs: CostModel,
    coordinates: Option<(
        multimodal_matsim_router::coordinate_index::CoordinateIndex,
        CoordinateSettings,
    )>,
}
static ROUTERS: OnceLock<RwLock<HashMap<i64, Arc<Router>>>> = OnceLock::new();
static NEXT: AtomicI64 = AtomicI64::new(1);
thread_local! { static WORKSPACE: RefCell<Workspace> = RefCell::default(); }
fn routers() -> &'static RwLock<HashMap<i64, Arc<Router>>> {
    ROUTERS.get_or_init(Default::default)
}

// SAFETY: These names and system ABI correspond exactly to NativePtRouter's static native methods.
#[unsafe(no_mangle)]
pub extern "system" fn Java_org_eqasim_switzerland_ch_1cmdp_routing_rustRouting_NativePtRouter_open(
    mut env: JNIEnv,
    _: JClass,
    file: JString,
    costs: JString,
) -> jlong {
    boundary(&mut env, |env| {
        let file: String = env.get_string(&file)?.into();
        let costs: String = env.get_string(&costs)?.into();
        let loading = Instant::now();
        eprintln!("[RustPT] opening native timetable");
        let timetable = snapshot::read(&file)?;
        eprintln!(
            "[RustPT] snapshot ready elapsed_ms={} stops={} trips={} connections={}",
            loading.elapsed().as_millis(),
            timetable.stops.len(),
            timetable.trips.len(),
            timetable.connections.len()
        );
        let mut value: serde_json::Value =
            serde_json::from_str(&costs).context("invalid MATSim routing costs")?;
        let search = value
            .as_object_mut()
            .and_then(|v| v.remove("_search"))
            .map(serde_json::from_value)
            .transpose()
            .context("invalid MATSim search options")?
            .unwrap_or_default();
        let coordinates = value
            .as_object_mut()
            .and_then(|v| v.remove("_coordinates"))
            .map(serde_json::from_value::<CoordinateSettings>)
            .transpose()?;
        let coordinates = coordinates
            .map(|mut c| {
                c.policy.validate()?;
                let index = multimodal_matsim_router::coordinate_index::CoordinateIndex::new(
                    &timetable,
                    std::mem::take(&mut c.access),
                    std::mem::take(&mut c.egress),
                )?;
                Ok::<_, anyhow::Error>((index, c))
            })
            .transpose()?;
        let settings = serde_json::from_value(value).context("invalid MATSim routing costs")?;
        let costs = CostModel::with_search_options(&timetable, &settings, search)?;
        let id = NEXT.fetch_add(1, Ordering::Relaxed);
        ensure!(id > 0, "native router handle overflow");
        eprintln!(
            "[RustPT] router ready handle={id} elapsed_ms={} coordinates={}",
            loading.elapsed().as_millis(),
            coordinates.is_some()
        );
        routers()
            .write()
            .map_err(|_| anyhow!("router registry poisoned"))?
            .insert(
                id,
                Arc::new(Router {
                    diagnostics: Diagnostics::start(id),
                    timetable,
                    costs,
                    coordinates,
                }),
            );
        Ok(id)
    })
}

fn endpoints(env: &JNIEnv, array: JIntArray) -> Result<Vec<Endpoint>> {
    let length = env.get_array_length(&array)? as usize;
    ensure!(
        length.is_multiple_of(2),
        "endpoint array must contain stop/duration pairs"
    );
    let mut values = vec![0; length];
    env.get_int_array_region(&array, 0, &mut values)?;
    values
        .as_chunks::<2>()
        .0
        .iter()
        .map(|v| {
            ensure!(v[0] >= 0 && v[1] >= 0, "negative endpoint");
            Ok(Endpoint {
                stop: v[0] as u32,
                duration: v[1] as u32,
            })
        })
        .collect()
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_org_eqasim_switzerland_ch_1cmdp_routing_rustRouting_NativePtRouter_route(
    mut env: JNIEnv,
    _: JClass,
    handle: jlong,
    departure: jlong,
    boardings: jint,
    duration: jlong,
    access: JIntArray,
    egress: JIntArray,
) -> jdoubleArray {
    boundary(&mut env, |env| {
        let router = routers()
            .read()
            .map_err(|_| anyhow!("router registry poisoned"))?
            .get(&handle)
            .cloned()
            .context("native PT router is closed")?;
        let query = Query {
            departure: departure.try_into()?,
            max_boardings: boardings.try_into()?,
            max_duration: duration.try_into()?,
            access: endpoints(env, access)?,
            egress: endpoints(env, egress)?,
        };
        let mut log = router.diagnostics.query();
        let result = WORKSPACE.with(|w| {
            let mut workspace = w.borrow_mut();
            let result = weighted::route(&router.timetable, &query, &router.costs, &mut workspace);
            if log.sample_workspace() {
                log.workspace(workspace.memory_usage().total_bytes);
            }
            result
        })?;
        log.success(result.is_some());
        let output = encode(result, &[])?;
        let array = env.new_double_array(output.len().try_into()?)?;
        env.set_double_array_region(&array, 0, &output)?;
        Ok(array.into_raw())
    })
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_org_eqasim_switzerland_ch_1cmdp_routing_rustRouting_NativePtRouter_close(
    mut env: JNIEnv,
    _: JClass,
    handle: jlong,
) {
    boundary(&mut env, |_| {
        // An in-flight query holds its own Arc; closing cannot free memory under that query.
        if let Some(router) = routers()
            .write()
            .map_err(|_| anyhow!("router registry poisoned"))?
            .remove(&handle)
        {
            router.diagnostics.summary("closed");
        }
        Ok(())
    });
}

fn encode(result: Option<weighted::ResultJourney>, header: &[f64]) -> Result<Vec<f64>> {
    // Write the optional coordinate header and leg payload in a single allocation.
    let payload = result.as_ref().map_or(0, |r| 5 + 6 * r.journey.legs.len());
    let mut output = Vec::with_capacity(header.len() + payload);
    output.extend_from_slice(header);
    if let Some(result) = result {
        output.extend([
            result
                .journey
                .generalized_cost
                .context("missing weighted cost")?,
            result.access.stop as f64,
            result.access.duration as f64,
            result.egress.stop as f64,
            result.egress.duration as f64,
        ]);
        for leg in result.journey.legs {
            let values = match leg {
                Leg::Walk {
                    from,
                    to,
                    departure,
                    arrival,
                } => [
                    0.,
                    -1.,
                    from as f64,
                    to as f64,
                    departure as f64,
                    arrival as f64,
                ],
                Leg::Transit {
                    trip,
                    from,
                    to,
                    departure,
                    arrival,
                } => [
                    1.,
                    trip as f64,
                    from as f64,
                    to as f64,
                    departure as f64,
                    arrival as f64,
                ],
            };
            output.extend(values);
        }
    }

    Ok(output)
}

#[derive(serde::Deserialize)]
struct CoordinateSettings {
    #[serde(default = "multimodal_matsim_router::coordinate_routing::Policy::legacy")]
    policy: multimodal_matsim_router::coordinate_routing::Policy,
    radius: f64,
    extension: f64,
    speed: f64,
    direct_factor: f64,
    walk_per_second: f64,
    access: Vec<f64>,
    egress: Vec<f64>,
}
#[unsafe(no_mangle)]
pub extern "system" fn Java_org_eqasim_switzerland_ch_1cmdp_routing_rustRouting_NativePtRouter_coordinateProtocolVersion(
    _: JNIEnv,
    _: JClass,
) -> jint {
    1
}

struct CoordinateCall {
    handle: jlong,
    departure: jlong,
    boardings: jint,
    duration: jlong,
    origin: [f64; 2],
    destination: [f64; 2],
}
fn coordinate_call(env: &mut JNIEnv, call: CoordinateCall, detailed: bool) -> jdoubleArray {
    boundary(env, |env| {
        let router = routers()
            .read()
            .map_err(|_| anyhow!("router registry poisoned"))?
            .get(&call.handle)
            .cloned()
            .context("native PT router is closed")?;
        let (index, c) = router
            .coordinates
            .as_ref()
            .context("coordinate settings missing")?;
        let query = multimodal_matsim_router::coordinate_routing::Request {
            origin: call.origin,
            destination: call.destination,
            departure: call.departure.try_into()?,
            max_boardings: call.boardings.try_into()?,
            max_duration: call.duration.try_into()?,
            radius: c.radius,
            extension: c.extension,
            speed: c.speed,
            walk_per_second: c.walk_per_second,
            direct_factor: c.direct_factor,
        };
        let mut log = router.diagnostics.query();
        let outcome = WORKSPACE.with(|w| {
            let mut workspace = w.borrow_mut();
            let outcome = multimodal_matsim_router::coordinate_routing::route(
                &router.timetable,
                index,
                &router.costs,
                &query,
                c.policy,
                &mut workspace,
            );
            if log.sample_workspace() {
                log.workspace(workspace.memory_usage().total_bytes);
            }
            outcome
        })?;
        log.success(outcome.journey.is_some());
        let truncated = outcome.journey.as_ref().is_some_and(|r| r.search_truncated);
        let header = [outcome.attempts as f64, f64::from(truncated)];
        let output = encode(outcome.journey, &header[..if detailed { 2 } else { 1 }])?;
        let array = env.new_double_array(output.len().try_into()?)?;
        env.set_double_array_region(&array, 0, &output)?;
        Ok(array.into_raw())
    })
}
// Legacy coordinate ABI remains unchanged. New clients can request explicit truncation metadata.
#[unsafe(no_mangle)]
pub extern "system" fn Java_org_eqasim_switzerland_ch_1cmdp_routing_rustRouting_NativePtRouter_routeCoordinates(
    mut env: JNIEnv,
    _: JClass,
    handle: jlong,
    departure: jlong,
    boardings: jint,
    duration: jlong,
    ox: jdouble,
    oy: jdouble,
    dx: jdouble,
    dy: jdouble,
) -> jdoubleArray {
    coordinate_call(
        &mut env,
        CoordinateCall {
            handle,
            departure,
            boardings,
            duration,
            origin: [ox, oy],
            destination: [dx, dy],
        },
        false,
    )
}
#[unsafe(no_mangle)]
pub extern "system" fn Java_org_eqasim_switzerland_ch_1cmdp_routing_rustRouting_NativePtRouter_coordinatePolicyVersion(
    _: JNIEnv,
    _: JClass,
) -> jint {
    1
}
#[unsafe(no_mangle)]
pub extern "system" fn Java_org_eqasim_switzerland_ch_1cmdp_routing_rustRouting_NativePtRouter_routeCoordinatesDetailed(
    mut env: JNIEnv,
    _: JClass,
    handle: jlong,
    departure: jlong,
    boardings: jint,
    duration: jlong,
    ox: jdouble,
    oy: jdouble,
    dx: jdouble,
    dy: jdouble,
) -> jdoubleArray {
    coordinate_call(
        &mut env,
        CoordinateCall {
            handle,
            departure,
            boardings,
            duration,
            origin: [ox, oy],
            destination: [dx, dy],
        },
        true,
    )
}
