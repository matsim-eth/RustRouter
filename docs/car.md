<!-- Describes the native CCH algorithm, configurable link costs and car client. -->
# Car routing

## Start locally

```sh
cargo run --locked --release --bin car-router -- --config examples/car/router.toml route O D 08:00:00
cargo run --locked --release --bin car-router -- --config examples/car/router.toml route O D 24:00:00
```

The [example](../examples/car/router.toml) loads MATSim network XML. Gzipped input is also supported. The direct shortcut is forbidden for this movement. The two legal routes cost 3 and 6 seconds in free flow. At midnight, the configured weight on `signal` changes from 2 to 14 seconds, so the bypass wins.

## Native API

```rust
use multimodal_matsim_router::car::{matsim::Network, TimeBins, Request, departure};
use std::path::Path;

let network = Network::read(Path::new("examples/car/network.xml"))?;
let bins = TimeBins::default();
let mut router = network.router(bins)?;
let q = Request {
    from: network.id("O")?, to: network.id("D")?,
    departure: departure("08:00:00")?,
};
let initial = router.batch(&[q])?;
let bin = bins.bin(q.departure);
router.set_weight(bin, network.id("signal")?, 12.0)?;
let updated = router.batch(&[q])?;
```

For an existing scenario, build directly from the host's rows. The adapter supplies one link value at a time. Construction borrows the slice and the numeric turn rules. It keeps the CCH and the free-flow weights after the borrow ends. Neither the external ID table nor an array of projected road links is needed by the router.

```rust
let router = Router::from_rows(&scenario.links, rules, bins, |road| Link {
    from: road.from.0,
    to: road.to.0,
    free_flow_s: road.length_m / road.speed_mps,
})?;
```

`Router::new` accepts a caller that already owns a slice of `Link`. `Network::into_router` consumes a standalone MATSim import and returns the router with a separate external ID lookup. This releases physical links and turn sequences before the first query. `Network::router` remains available when the host needs the original network.

For a complete bin, clone `weights(bin)?` to a vector, edit the column and call `set_weights`. A replacement is checked before publication. Rust's exclusive mutable borrow prevents changes during a query. `prepare(bin)` returns a read-only view that accepts a reusable `Workspace` per worker. `batch` groups requests by effective cost column, shares that view within a group and restores request order. It runs in the caller's Rayon pool. Missing paths yield `None`. Unknown link IDs and invalid weights fail validation.

## Python

Build the local library with `cargo build --release --locked -p mmrouter-ffi` and install the editable client. The Clearance project supplies a uv manifest for this checkout.

```python
from multimodal_router.car import Router

with Router("examples/car/network.xml", threads=4) as car:
    print(car.route("O", "D", "08:00:00"))
    car.set_weights(16, {"signal": 12.0})
    print(car.route_many([{"from": "O", "to": "D", "departure": "08:00:00"}]))
```

`set_weights` applies a mapping of external IDs to absolute seconds in one atomic column replacement. A session serializes updates and batch calls. A batch uses the session's bounded pool. A single route returns a dictionary or `None`. Batches preserve each result or error. `width_s` and `end_s` keyword arguments use the same defaults as Rust.

## Time, paths and restrictions

- `[travel_time]` defaults to `width_s = 1800` and `end_s = 86400`. There are 48 half-hour windows and one final window starting at 24:00. Time never wraps. A shorter final regular interval is allowed if the cutoff is not divisible by the width. The standalone TOML uses `[[weight]]` with zero-based `bin`, external `link` and absolute `seconds`.
- A route uses a static snapshot selected at trip departure. Crossing a bin boundary leaves that route's weights unchanged. Free-flow cost is length divided by free speed. Weights are finite positive `f32` seconds. Search adds integer microseconds, rounding each input once to the nearest microsecond with a one-microsecond minimum.
- Source and destination are link IDs. The driver departs at the downstream end of the first link. That link supplies restriction history and costs zero. Every successor including the destination is charged. Same-link cost is zero.
- Only car-eligible links and the `car` entries of `disallowedNextLinks` apply. Reversals are allowed when legal. No geometric, lane or turn penalty is inferred. Missing or disconnected restriction references are errors.

## Customizable contraction hierarchy

Each directed link is a state. Extra states represent proper prefixes of multi-link prohibitions. An allowed movement advances to the longest matching suffix. A ban on any matching suffix rejects that transition. A query seeds every state ending in the destination link. This admits legal approaches without losing the incoming approach history.

A deterministic minimum-degree order eliminates the undirected support graph. Each step connects the remaining neighbors into a clique. One upward adjacency structure stores two directional costs and separate intermediate-vertex witnesses. Customization scans lower triangles in increasing pivot order. When a pivot is processed, each of its upward edges already represents the best path through smaller ranks. Relaxing both directions preserves that invariant. Consequently a path can be represented as an upward segment followed by a downward segment.

Every higher neighbor is an ancestor in the elimination tree because higher neighbors form a clique. The query scans the union of source and target ancestor chains in increasing rank. It minimizes the sum of the forward and backward distances and expands the witnesses iteratively to physical links. Strict improvements keep the first equal-cost choice. Results are exact for the quantized departure snapshot.

The router stores one free-flow column and one additional column per edited bin. Switching bins reuses the active shortcut buffer. Each worker stores a four-byte slot per state, with full cost and predecessor labels allocated for the visited ancestor chains only. Grouping requests by bin prevents repeated customization for alternating timestamps. Preprocessing is serial and fill depends on graph structure. Large dense junctions or weak separators can increase memory and triangle work. The tests compare complete path validity and cost with an independent suffix-history Dijkstra on small networks. Run `cargo test --locked --test car` and use the CLI `benchmark --queries 10000` for warm full-path throughput on local inputs.
