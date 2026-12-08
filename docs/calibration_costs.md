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
