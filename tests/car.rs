//! Differential checks against a history-suffix Dijkstra independent of CCH and its automaton.
use multimodal_matsim_router::car::{Link, Request, Router, TimeBins, Workspace, matsim::Network};
use std::{
    cmp::Reverse,
    collections::{BinaryHeap, HashMap},
    time::Duration,
};

fn link(from: u32, to: u32, s: f32) -> Link {
    Link {
        from,
        to,
        free_flow_s: s,
    }
}
fn us(x: f32) -> u64 {
    (f64::from(x) * 1e6).round().max(1.) as u64
}

// State stores the last k actual links, even if none is a restriction prefix.
fn reference(links: &[Link], bans: &[Vec<u32>], costs: &[f32], from: u32, to: u32) -> Option<u64> {
    let keep = bans.iter().map(Vec::len).max().unwrap_or(2) - 1;
    let mut q = BinaryHeap::from([Reverse((0u64, vec![from]))]);
    let mut dist = HashMap::from([(vec![from], 0)]);
    while let Some(Reverse((cost, path))) = q.pop() {
        let l = *path.last().unwrap();
        if l == to {
            return Some(cost);
        }
        if cost > dist[&path] {
            continue;
        }
        for (i, e) in links.iter().enumerate() {
            if e.from != links[l as usize].to {
                continue;
            }
            let mut p = path.clone();
            p.push(i as u32);
            if bans.iter().any(|rule| p.ends_with(rule)) {
                continue;
            }
            if p.len() > keep {
                p.remove(0);
            }
            let d = cost + us(costs[i]);
            if d < *dist.get(&p).unwrap_or(&u64::MAX) {
                dist.insert(p.clone(), d);
                q.push(Reverse((d, p)));
            }
        }
    }
    None
}

#[test]
fn overlapping_bans_and_unpacked_paths_match_dijkstra() {
    let mut seed = 431u64;
    let mut draw = |n: u32| {
        seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1);
        (seed >> 32) as u32 % n
    };
    let mut workspace = Workspace::default();
    for _ in 0..14 {
        let mut links: Vec<_> = (0..7).map(|i| link(i, (i + 1) % 7, 1.)).collect();
        links.extend((0..7).map(|_| link(draw(8), draw(8), 1. + draw(300) as f32 / 100.)));
        let mut bans = vec![
            vec![0, 1, 2, 3],
            vec![1, 2, 3, 4],
            vec![3, 4, 5],
            vec![5, 6],
        ];
        for _ in 0..10 {
            let mut path = vec![draw(links.len() as u32)];
            for _ in 0..1 + draw(3) {
                let target = links[*path.last().unwrap() as usize].to;
                let next: Vec<_> = links
                    .iter()
                    .enumerate()
                    .filter(|(_, l)| l.from == target)
                    .map(|(i, _)| i as u32)
                    .collect();
                if next.is_empty() {
                    break;
                }
                path.push(next[draw(next.len() as u32) as usize]);
            }
            if path.len() > 1 {
                bans.push(path);
            }
        }
        let mut router = Router::new(&links, &bans, TimeBins::default()).unwrap();
        router
            .set_weights(
                1,
                links
                    .iter()
                    .map(|_| 0.01 + draw(1000) as f32 / 100.)
                    .collect(),
            )
            .unwrap();
        for bin in [0, 1] {
            let costs = router.weights(bin).unwrap().to_vec();
            let view = router.prepare(bin).unwrap();
            for from in 0..links.len() as u32 {
                for to in 0..links.len() as u32 {
                    let expected = reference(&links, &bans, &costs, from, to);
                    let path = view.route(from, to, &mut workspace).unwrap();
                    assert_eq!(
                        path.as_ref().map(|p| p.travel_us),
                        expected,
                        "{from}->{to} {bans:?}"
                    );
                    if let Some(p) = path {
                        assert_eq!(p.links[0], from);
                        assert_eq!(p.links.last(), Some(&to));
                        assert!(
                            p.links
                                .windows(2)
                                .all(|w| links[w[0] as usize].to == links[w[1] as usize].from)
                        );
                        assert!(
                            !bans
                                .iter()
                                .any(|b| p.links.windows(b.len()).any(|w| w == b))
                        );
                        assert_eq!(
                            p.travel_us,
                            p.links
                                .iter()
                                .skip(1)
                                .map(|&i| us(costs[i as usize]))
                                .sum::<u64>()
                        );
                    }
                }
            }
        }
    }
}

#[test]
fn boundaries_updates_invalid_weights_and_batch_order() {
    let bins = TimeBins::default();
    assert_eq!(bins.count(), 49);
    use multimodal_matsim_router::car::departure;
    assert_eq!(bins.bin(departure("23:59:59.999999999").unwrap()), 47);
    assert_eq!(bins.bin(departure("24:00:00").unwrap()), 48);
    assert_eq!(bins.bin(departure("12345:00:00").unwrap()), 48);
    assert!(departure("23:60:00").is_err());
    for (secs, bin) in [
        (0, 0),
        (1799, 0),
        (1800, 1),
        (86399, 47),
        (86400, 48),
        (999999, 48),
    ] {
        assert_eq!(bins.bin(Duration::from_secs(secs)), bin);
    }
    let short = TimeBins {
        width_s: 60,
        end_s: 95,
    };
    assert_eq!(short.count(), 3);
    assert_eq!(short.bin(Duration::from_secs(94)), 1);
    assert_eq!(short.bin(Duration::from_secs(95)), 2);
    assert!(
        TimeBins {
            width_s: 0,
            end_s: 100
        }
        .validate()
        .is_err()
    );
    let links = [
        link(0, 1, 100.),
        link(1, 2, 1.),
        link(1, 2, 2.),
        link(2, 3, 3.),
    ];
    let mut r = Router::new(&links, &[], bins).unwrap();
    let qs = [86400, 0, 1800, 86399, 999999].map(|x| Request {
        from: 0,
        to: 3,
        departure: Duration::from_secs(x),
    });
    assert!(
        r.batch(&qs)
            .unwrap()
            .iter()
            .flatten()
            .all(|p| p.travel_us == 4_000_000)
    );
    r.set_weight(48, 1, 9.).unwrap();
    r.set_weight(1, 1, 5.).unwrap();
    let reference = r.batch(&qs).unwrap();
    for n in [1, 2, 4, 8] {
        let pool = rayon::ThreadPoolBuilder::new()
            .num_threads(n)
            .build()
            .unwrap();
        assert_eq!(pool.install(|| r.batch(&qs)).unwrap(), reference);
    }
    assert_eq!(
        reference
            .iter()
            .flatten()
            .map(|r| r.links[1])
            .collect::<Vec<_>>(),
        [2, 1, 2, 1, 2]
    );
    for invalid in [0., -1., f32::NAN, f32::INFINITY] {
        assert!(r.set_weights(48, vec![invalid; 4]).is_err());
        assert!(r.set_weight(48, 0, invalid).is_err());
    }
    assert!(r.prepare(49).is_err());
    assert!(r.set_weight(0, 4, 1.).is_err());
    assert_eq!(r.batch(&qs).unwrap(), reference);
    r.set_weight(48, 1, 0.5).unwrap();
    assert_eq!(
        r.batch(&qs).unwrap()[0].as_ref().unwrap().travel_us,
        3_500_000
    );
    assert!(Router::new(&links, &[vec![0, 3]], bins).is_err());
}

#[test]
fn matsim_car_filter_and_sequence_history() {
    let file = tempfile::NamedTempFile::new().unwrap();
    std::fs::write(file.path(),r#"<network><nodes><node id="0"/><node id="1"/><node id="2"/><node id="3"/></nodes><links>
    <link id="o" from="0" to="1" length="100" freespeed="10"><attributes><attribute name="disallowedNextLinks">{"car":[["via","dest"]],"truck":[["alt"]]}</attribute></attributes></link>
    <link id="pt" from="1" to="2" length="1" freespeed="100" modes="bus,pt"/>
    <link id="via" from="1" to="2" length="10" freespeed="10" modes="bike, car"/>
    <link id="alt" from="1" to="2" length="20" freespeed="10"/>
    <link id="dest" from="2" to="3" length="30" freespeed="10"/>
    </links></network>"#).unwrap();
    let n = Network::read(file.path()).unwrap();
    assert!(n.id("pt").is_err());
    let mut router = n.router(TimeBins::default()).unwrap();
    let view = router.prepare(0).unwrap();
    let mut w = Workspace::default();
    assert_eq!(view.route(0, 3, &mut w).unwrap().unwrap().links, [0, 2, 3]);
    assert_eq!(view.route(1, 3, &mut w).unwrap().unwrap().links, [1, 3]);
    assert_eq!(view.route(0, 1, &mut w).unwrap().unwrap().links, [0, 1]);
    assert!(view.route(3, 0, &mut w).unwrap().is_none());
    assert!(view.route(0, 4, &mut w).is_err());
}

#[test]
fn router_outlives_borrowed_host_rows_and_restrictions() {
    // No Clone, no link names, no MATSim file. Destroy the host input before
    // asking for a single route or customizing the second metric.
    struct Road(u32, u32, f32, f32);
    let mut router = {
        let roads = vec![
            Road(10, 20, 90., 10.),
            Road(20, 30, 10., 10.),
            Road(20, 30, 20., 10.),
            Road(30, 40, 30., 10.),
            Road(20, 30, 50., 10.),
        ];
        let rules = vec![vec![0, 1, 3]];
        Router::from_rows(&roads, &rules, TimeBins::default(), |r| {
            link(r.0, r.1, r.2 / r.3)
        })
        .unwrap()
    };
    assert_eq!(router.weights(0).unwrap(), &[9., 1., 2., 3., 5.]);
    assert!(std::ptr::eq(
        router.weights(0).unwrap(),
        router.weights(48).unwrap()
    ));
    router.set_weight(48, 2, 10.).unwrap();
    let mut w = Workspace::default();
    for (bin, via, seconds) in [(0, 2, 5), (48, 4, 8), (0, 2, 5)] {
        let view = router.prepare(bin).unwrap();
        let path = view.route(0, 3, &mut w).unwrap().unwrap();
        assert_eq!(path.links, [0, via, 3]);
        assert_eq!(path.travel_us, seconds * 1_000_000);
        assert_eq!(view.route(1, 3, &mut w).unwrap().unwrap().links, [1, 3]);
    }
}
