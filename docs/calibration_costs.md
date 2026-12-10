<!-- Explains reusable admissible cost indexes for parameter calibration. -->
# Reusing indexes during cost calibration

`CostModel::with_costs_using_lower_bounds` compiles a lightweight candidate model
using a previously built model as a componentwise lower-bound template. Walking,
every in-vehicle mode rate, and every effective clamped mode-pair transfer cost
must be at least the template values. Cheaper coefficients fail explicitly.
Waiting is free in the relaxed index and therefore imposes no such restriction.

Build the template at the lower limits of a bounded estimation problem. Its
reverse relaxed graph, regional cell potentials, sorted transfers, boarding events,
mode minima and local connection topology remain shared through `Arc`. Mode names
and per-trip mode indices are shared too; new models do not scan all trips.
Actual labels, route costs, waiting costs, dominance rates and direct-walk comparisons
use each candidate's coefficients. The template is immutable and candidates may
be queried concurrently with separate workspaces against its original timetable.

Correctness follows componentwise monotonicity: each relaxed edge and transfer
minimum is no larger than its candidate counterpart, and an infimum of lower
path costs remains a lower bound. Stored f32 potentials retain their downward
rounding. Loose bounds may prune less effectively than candidate-specific indexes;
there is no guaranteed query speedup, but repeated preprocessing is eliminated.
No heuristic route limit or timetable/protocol change is introduced.

Differential tests compare reused and freshly built indexes with independent
exhaustive tiny-network routing over varied mode, walk, wait and transfer costs,
including transfer suffix blocks. They also reject coefficients below the template.

## Bounded retention in long-lived workers

Sparse frontier pools reuse numeric positions for different stops/trips. Keeping
all historical row capacities lets rare large frontiers accumulate at different
positions across queries. `SparseRows::clear` now releases empty row allocations
above 4 KiB. Completed weighted searches also clear transient state and release
reconstruction arenas above 8 MiB. Smaller allocations remain reusable.

These bounds apply only after reconstruction or when clearing dead frontiers;
active exact searches are never truncated. Search results own their reconstructed
legs before buffers are recycled. `Workspace::memory_usage` reports retained
frontier, path and auxiliary allocation sizes for profiling; it excludes the shared
timetable/indexes and allocator overhead. Process RSS may exceed these live-buffer
counts because system allocators can retain freed pages.

Regression tests rotate a large frontier through 64 pool slots and check that its
historical allocation no longer accumulates; another test releases an oversized
path arena. Existing exhaustive weighted-routing tests cover result preservation.

A production replay on 2026-12-10 used the Swiss MATSim snapshot (3,051,624
boarding events), 4,096 seeded survey queries, eight Rayon workers on a Slurm
AMD EPYC 9654 node, and release builds. Six evaluations alternated default and
feasible calibrated coefficients, using the same shared cost floor and allocator
settings (`MALLOC_ARENA_MAX=2`, `MALLOC_TRIM_THRESHOLD_=131072`) in both builds.
All reported per-trip distance/time/transfer/mode metrics matched exactly.
Peak RSS decreased from 12.51 GiB to 5.75 GiB; final retained process RSS decreased
from 12.51 GiB to 4.27 GiB. Summed evaluation wall times were 136.05 s before and
135.19 s after (excluding snapshot startup and inter-evaluation file handling).
This short replay demonstrates reduced retention, not a hard bound on an active
search or a whole-simulation performance claim.
