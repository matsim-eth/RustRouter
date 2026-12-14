//! Verifies worker-workspace reuse across immutable adaptive timetable versions.
use multimodal_matsim_router::{
    config::Preprocessing,
    cost::{CostModel, Costs},
    model::*,
    preprocess,
    weighted::{self, Endpoint, Query, Workspace},
};
use std::sync::Arc;

fn version(delay: u32) -> (Timetable, CostModel) {
    let definitions = [
        ("bus", 0, 1, 100, 700 + delay),
        ("rail", 1, 2, 800, 1400),
        ("rail", 1, 2, 2000, 2600),
    ];
    let table = preprocess::prepare(
        RawTimetable {
            coordinates: Coordinates::ProjectedMeters,
            stops: (0..3)
                .map(|id| Stop {
                    id: id.to_string(),
                    name: String::new(),
                    x: f64::from(id) * 10_000.0,
                    y: 0.0,
                    transfer_buffer: 0,
                })
                .collect(),
            trips: definitions
                .into_iter()
                .enumerate()
                .map(|(id, (mode, from, to, departure, arrival))| RawTrip {
                    trip: Trip {
                        id: id.to_string(),
                        line: mode.into(),
                        route: mode.into(),
                        departure: departure.to_string(),
                        mode: mode.into(),
                    },
                    calls: vec![
                        Call {
                            stop: from,
                            arrival: departure * 1000,
                            departure: departure * 1000,
                            pickup: true,
                            dropoff: true,
                        },
                        Call {
                            stop: to,
                            arrival: arrival * 1000,
                            departure: arrival * 1000,
                            pickup: true,
                            dropoff: true,
                        },
                    ],
                })
                .collect(),
            footpaths: vec![],
        },
        &Preprocessing {
            walking_radius_m: 0.0,
            ..Default::default()
        },
    )
    .unwrap();
    let costs = CostModel::new(
        &table,
        &Costs {
            walk_per_hour: 1.0,
            wait_per_hour: 1.0,
            other_per_hour: 1.0,
            transfer_base: 0.0,
            ..Default::default()
        },
    )
    .unwrap();
    (table, costs)
}

fn arrival(version: &(Timetable, CostModel), workspace: &mut Workspace) -> u32 {
    let query = Query {
        departure: 0,
        max_boardings: 4,
        max_duration: 4_000_000,
        access: vec![Endpoint {
            stop: 0,
            duration: 0,
        }],
        egress: vec![Endpoint {
            stop: 2,
            duration: 0,
        }],
    };
    weighted::route(&version.0, &query, &version.1, workspace)
        .unwrap()
        .unwrap()
        .journey
        .arrival
}

#[test]
fn reused_native_style_workspace_rejects_missed_train_after_update_and_recovers() {
    let original = version(0);
    let delayed = version(300);
    let mut workspace = Workspace::default();
    for _ in 0..128 {
        assert_eq!(arrival(&original, &mut workspace), 1_400_000);
        assert_eq!(arrival(&delayed, &mut workspace), 2_600_000);
        assert_eq!(arrival(&original, &mut workspace), 1_400_000);
    }
}

#[test]
fn immutable_versions_remain_independent_across_concurrent_workers() {
    let original = Arc::new(version(0));
    let delayed = Arc::new(version(300));
    std::thread::scope(|scope| {
        let mut workers = Vec::new();
        for _ in 0..12 {
            let original = original.clone();
            let delayed = delayed.clone();
            workers.push(scope.spawn(move || {
                let mut workspace = Workspace::default();
                for _ in 0..32 {
                    assert_eq!(arrival(&original, &mut workspace), 1_400_000);
                    assert_eq!(arrival(&delayed, &mut workspace), 2_600_000);
                }
            }));
        }
        drop(original);
        drop(delayed);
        for worker in workers {
            worker.join().unwrap();
        }
    });
}
