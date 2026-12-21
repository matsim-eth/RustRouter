<!-- Documents the additive binary coordinate-stream ABI and its bounded scheduler. -->
# Native coordinate batches

The Python `Router.coordinate_batches` API uses the additive C coordinate ABI 1
in client API 3. Existing JSON protocol 1, stop-ID batch operations and MATSim JNI
snapshots/entry points retain their contracts. `route_coordinates_many` collects
ordered records for small workloads; `coordinate_batches` retains bounded output
for large ones. A Router loads the timetable/cost/coordinate indices once.

## Ownership and scheduling

`mmr_coordinate_stream_open` copies the five-double request rows once. The native
stream owns these inputs and an `Arc` lease on the engine. This is an owned input
copy, not zero-copy/mmap. The request array costs 40 bytes/query. A coordinator
thread sends at most `execution.threads` active requests to the existing engine
pool. Each native worker reuses its thread-local search workspace. No additional
query pool, Python executor or per-query JSON round trip is introduced.

Completed results remain associated with input positions. The coordinator grants
new work only while submitted positions are within `max_pending` of the consumed
prefix. An out-of-order result cannot grow the reorder buffer beyond this window.
The caller may fetch any positive output batch size without draining all routing
work. Result storage is bounded by the window plus held output batches. Keeping
every output batch alive is the caller's choice and uses proportional memory.

Only one active query per worker is injected at a time. Submitting a whole large
backlog into Rayon can strand expensive queries behind worker-local queues.
The coordinator runs outside the worker pool, so concurrent streams remain fair
and workers never block waiting for consumer credits. Closing cancels unstarted
requests and waits for running searches. The coordinator retains the engine until
workers release their leases; a worker never destroys its own pool.

## Binary results

`bridges/router-ffi/router.h` is the C contract. `mmr_coordinate_batch_version()`
returns 1. Query coordinates use the declared timetable CRS; input departure
seconds round upwards to milliseconds and may exceed 24 hours. Result clocks,
durations and statistics match the scalar coordinate API. No search settings,
heuristics, routing costs, transfer policy or reconstruction are changed.

Each batch owns a fixed-width journey array, flat leg array and UTF-8 error bytes.
Status 0 means no useful PT journey, 1 is a journey, and 2 is an invalid request.
Leg offsets/counts and error offsets/lengths belong to their original request row.
Walking legs have kind 0 and transit legs kind 1. Stop/trip indices map through
`metadata(include_entities=True)`, loaded once when external IDs are needed.
Generalized cost and the `search_truncated` flag retain their scalar meanings.

`mmr_coordinate_batch_view` borrows storage until `mmr_coordinate_batch_free`.
Do not free individual pointers. A batch can outlive its stream or engine.
Stream handles require exclusive access during next/close; the Python client
serializes these operations. Python contexts/finalizers release each allocation
once. Stream startup and fatal batch errors are distinct from per-row failures.

## Validation

Rust and Python regression tests compare binary results to scalar JSON journeys,
including statistics, mixed row errors, empty input, windows smaller than output
batches, early cancellation, engine close during streaming, and independent
streams sharing a pool. National performance comparisons should use identical
input order, coefficients, rounding and coordinate-search policy; hash complete
journeys as well as comparing availability. Report loading separately, and never
describe summed query-wall time as CPU utilization.

A 21 December 2026 Euler comparison used 65,536 seeded national Swiss synthetic
trip requests, 48 allocated AMD EPYC 9654 CPUs, release builds, the same final
timetable and calibrated costs, and a 32,768-request window. Timings included
complete Python journey construction and checksum verification, excluding loading:

| Interface | Seconds | Useful PT journeys |
|---|---:|---:|
| Previously optimized Python worker queue | 38.86 | 58,980 |
| Native coordinator and binary batches | 41.08 | 58,980 |

The complete ordered payloads, including legs and diagnostics, had the identical
SHA-256 `4a3cecd0128e8894330dccb51708976013dfdda0b7900eeba2b807bdb056b4f8`.
This single paired measurement demonstrates parity of results, not a speedup.
Native batching removes Python per-request Futures/JSON and offers a reusable,
bounded interface; the expensive native searches still dominate this workload.
