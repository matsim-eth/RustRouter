<!-- Introduces installation and the native-library requirement for the Python client. -->
# RustRouter Python client

To use without Rust, install a platform wheel from
[GitHub Releases](https://github.com/matsim-eth/RustRouter/releases/latest).
It includes the native engine; no library path is required. See
[binary installation](../docs/binary-distribution.md) for supported systems.

Install locally with `python -m pip install -e ./python` from the router checkout. Build native libraries
with `python tools/build.py --test`. For a regular deployed installation, set `MMROUTER_LIBRARY`
to the absolute native-library path or pass `library=` (Windows: `multimodal_router.dll`,
Linux: `libmultimodal_router.so`; macOS: `.dylib`).
Editable/source checkouts automatically find their own `target/release` library. The installed
standalone package can instead use `MMROUTER_LIBRARY` or `library=` as an explicit deployment artifact.

```python
from multimodal_router import Router

with Router.load("examples/interop/matsim_config.xml") as router:
    # Continue other application work while loading runs.
    router.wait()  # Optional: the first query also waits for startup.
    print(router.route("A", "B", "07:59:00"))
```

The asynchronous `load` and `start` aliases auto-detect router TOML, MATSim config XML, MATSim
schedule XML/XML.gz, GTFS directories/ZIP and binary `.mmrt` files. Loading failures are raised by
`wait()` or the first route; `ready` is nonblocking. Closing a session while it loads arranges
cleanup when startup finishes. The synchronous `Router(...)` constructor remains available.

```python
with Router.load("schedule.xml.gz", format="matsim", threads=12,
                 parameters={"routing":{"objective":"generalized_cost",
                                        "costs":{"wait_per_hour":2}}}) as router:
    print(router.route("origin_stop", "destination_stop", "08:00:00"))

with Router.load("examples/interop/gtfs", format="gtfs",
                 service_date="2026-11-05", threads=12) as router:
    print(router.route("A", "B", "07:59:00"))
```

Partial `parameters` merge into imported/default `preprocessing`, `routing`, `execution` and
`cache` sections. `stop_search` controls `search_radius_m`, `extension_radius_m`,
`direct_walk_factor`, `distance_factor` and `transfer_walk_margin_s`. Coordinates use the input
declaration (projected metres for MATSim, lon/lat for GTFS); raw MATSim input can specify
`coordinates="geographic"`. GTFS always requires a service date. GTFS mode-specific utility keys
use feed `route_type` strings (e.g. `"3"` for bus) in `routing.costs.modes_per_hour`.

For concurrent calls, share the session or create a lightweight `router.worker()` view for each
caller. Both reuse one timetable and cost model; native workspace storage follows the calling
thread. `route_many` uses a bounded Rust batch pool. Do not load a new engine per worker.
`route_coordinates(origin_xy, destination_xy, time)` also supports indexed stop searches with
up to five expansions. Successful None means no useful PT itinerary; walking-only output remains
an application concern. Coordinate queries use the weighted objective, like `weighted_many`.

See [the short parallel example](examples/async_routing.py). No separate process/server is needed;
memory is shared between threads in the same process. Separate Python processes load separate engines.

## Native coordinate batches

Client API 3 adds binary, native-parallel coordinate batches. No Python executor,
per-trip JSON request or additional routing pool is needed:

```python
from multimodal_router import Router

queries = [
    {"origin": [2683000, 1248000], "destination": [2685000, 1249000], "departure": "08:00:00"},
    {"origin": [2685000, 1249000], "destination": [2683000, 1248000], "departure": "25:30:00"},
]
with Router("scenario/config.xml", threads=8) as router:
    single = router.route_coordinates(queries[0]["origin"], queries[0]["destination"], "08:00:00")
    multiple = router.route_coordinates_many(queries)
    with router.coordinate_batches(queries, batch_size=2048, max_pending=32768) as stream:
        for batch in stream:
            with batch:
                for record in batch:
                    # Ordered {ok: True, result: journey_or_None} or {ok: False, error: ...}.
                    print(record)
```

For large demand, pass a C-contiguous native float64 array with columns
`origin_x, origin_y, destination_x, destination_y, departure_seconds`. A standard
`array('d')` containing flattened five-value rows also works. Numeric clocks support
overnight services and round upwards to a millisecond. No NumPy dependency is
required. Read-only buffers may require a temporary copy; the native stream owns
one numeric input copy (40 bytes/request). Results and reconstruction storage are
bounded by `max_pending` plus the current output batch, not total demand.

`batch_size` controls output only: slow queries do not introduce a routing barrier
between output batches. A lightweight native coordinator feeds the engine's
existing `execution.threads` pool, with at most one active query per worker.
`max_pending` bounds the ordered-result window. Invalid numeric requests keep their
positions; malformed buffer shapes fail before routing. Each batch owns its
native storage independently and lazily materializes journey dictionaries.

Closing a stream cancels queued work and waits for active searches. A stream can
finish after its Router is closed; it retains the engine until its work ends.
Concurrent streams share the same pool and cannot park its workers behind an
undrained consumer. Single-call and existing JSON/Java APIs remain compatible.
See [the native coordinate API](../docs/native_coordinate_batches.md).

One immutable native engine is shared across concurrent callers. Batches use a bounded Rust pool;
the GIL is released during native calls. No-path is None; invalid queries raise ValueError.
Batch results preserve order and per-query errors. Use metadata(include_entities=True) once to map
journey stop/trip indices back to original IDs. Full lifecycle/protocol/deployment documentation
and examples are in `docs/interop.md` in the router repository.
