//! Exercise the typed PT entry point as a host with an existing Rayon pool.
use multimodal_matsim_router::{
    engine::Engine as LegacyEngine,
    pt::{Format, Router, time},
};
use std::{path::Path, sync::Arc};

#[test]
fn external_pool_coordinate_stop_queries_and_legacy_api_agree() {
    let pool = Arc::new(
        rayon::ThreadPoolBuilder::new()
            .num_threads(2)
            .build()
            .unwrap(),
    );
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("examples/interop/matsim_config.xml");
    let router = Router::open(
        &path,
        Format::Auto,
        serde_json::Value::Null,
        Some(pool.clone()),
    )
    .unwrap();
    assert_eq!(router.config().execution.threads, 2);
    assert_eq!(router.config().preprocessing.default_transfer_seconds, 12.);
    let engine: &LegacyEngine = router.engine();
    let query = engine.query(router.config(), "A", "B", "07:59:00").unwrap();
    let stop = engine.batch(&[query]).pop().unwrap().unwrap().unwrap();
    assert_eq!(stop.arrival, time::parse_time("08:10:00").unwrap());
    pool.scope(|s| {
        for _ in 0..8 {
            s.spawn(|_| {
                let trip = router
                    .route_coordinates([0., 0.], [1000., 0.], stop.departure)
                    .unwrap()
                    .unwrap();
                assert_eq!(trip.journey.boardings, stop.boardings);
                assert_eq!(trip.journey.arrival, stop.arrival + trip.egress.duration);
            });
        }
    });
    assert!(
        router
            .route_coordinates([0., 0.], [1000., 0.], time::NEVER)
            .is_err()
    );
    drop(router);
    assert_eq!(Arc::strong_count(&pool), 1);
}
