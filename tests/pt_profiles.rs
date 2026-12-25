//! Validate calibrated itinerary changes and weighted profiles on a hand-computable network.
#[cfg(test)]
mod calibration_tests {
    use cost::{CostModel, Costs, ModeTransfer, SearchOptions};
    use model::*;
    use multimodal_matsim_router::pt::*;
    use weighted::{Endpoint, Query, Workspace};
    #[test]
    fn two_trains_compete_with_one_bus() {
        // All times are milliseconds. Departures at exactly the transfer time are legal.
        let trips = [
            ("bus", 0, 2, 0, 1_000_000),
            ("rail", 0, 1, 0, 300_000),
            ("rail", 1, 2, 300_000, 600_000),
        ]
        .into_iter()
        .enumerate()
        .map(|(i, (mode, from, to, start, end))| RawTrip {
            trip: Trip {
                id: i.to_string(),
                line: i.to_string(),
                mode: mode.to_string(),
                route: String::new(),
                departure: String::new(),
            },
            calls: [(from, start), (to, end)]
                .into_iter()
                .map(|(stop, time)| Call {
                    stop,
                    arrival: time,
                    departure: time,
                    pickup: true,
                    dropoff: true,
                })
                .collect(),
        })
        .collect();
        let stops = (0..3)
            .map(|i| Stop {
                id: i.to_string(),
                name: String::new(),
                x: 1000. * i as f64,
                y: 0.,
                transfer_buffer: 0,
            })
            .collect();
        let timetable = preprocess::prepare(
            RawTimetable {
                coordinates: Coordinates::ProjectedMeters,
                stops,
                trips,
                footpaths: vec![],
            },
            &config::Preprocessing {
                walking_radius_m: 0.,
                default_transfer_seconds: 0.,
                ..Default::default()
            },
        )
        .unwrap();
        let mut query = Query {
            departure: 0,
            max_boardings: 2,
            max_duration: 2_000_000,
            access: vec![Endpoint {
                stop: 0,
                duration: 0,
            }],
            egress: vec![Endpoint {
                stop: 2,
                duration: 0,
            }],
        };
        let mut w = Workspace::default();
        for (kind, expected_seconds, rides) in [
            (0, 600., 2),
            (1, 400., 1),
            (2, 1000., 1),
            (3, 1000., 1),
            (4, 1000., 1),
            (5, 1000., 1),
        ] {
            let mut rates = Costs::default();
            match kind {
                1 => {
                    rates.modes_per_hour.insert("bus".into(), 0.4);
                }
                2 => rates.mode_transfers.push(ModeTransfer {
                    from: "rail".into(),
                    to: "rail".into(),
                    cost: 0.2,
                }),
                3 => rates.transfer_per_travel_hour = 1.,
                4 => rates.transfer_base = 0.2,
                5 => query.max_boardings = 1,
                _ => {}
            }
            let mut baseline = None;
            for event_profiles in [
                cost::EventProfiles::Off,
                cost::EventProfiles::Fine,
                cost::EventProfiles::Compact,
            ] {
                let model = CostModel::with_search_options(
                    &timetable,
                    &rates,
                    SearchOptions {
                        event_profiles,
                        regional_bound_cells: 3,
                        ..Default::default()
                    },
                )
                .unwrap();
                let journey = weighted::route(&timetable, &query, &model, &mut w)
                    .unwrap()
                    .unwrap()
                    .journey;
                assert_eq!(journey.boardings, rides);
                assert!(
                    (journey.generalized_cost.unwrap() * 3600. - expected_seconds).abs() < 1e-7
                );
                if let Some(original) = &baseline {
                    assert_eq!(original, &journey.legs);
                }
                baseline = Some(journey.legs);
            }
        }
    }
}
