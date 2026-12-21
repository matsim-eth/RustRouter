"""Own a native road hierarchy and send ordered requests or atomic weight updates."""

from pathlib import Path
import weakref

from .._client import _Native


class Router:
    """Load a MATSim network once. Link names are strings and times are seconds."""

    def __init__(self, network, *, threads=1, width_s=None, end_s=None, library=None):
        self._native = _Native(library)
        bins = {k: v for k, v in {"width_s": width_s, "end_s": end_s}.items() if v is not None}
        self._handle = self._native.call(0, {
            "op": "car_open", "network": str(Path(network).resolve(strict=True)),
            "threads": threads, "bins": bins,
        })
        self._finalizer = weakref.finalize(self, self._native.call, self._handle, {"op": "close"})

    def route_many(self, queries):
        """Return ordered result/error records for from, to and departure string dictionaries."""
        return self._native.call(self._handle, {"op": "car_batch", "queries": list(queries)})

    def route(self, origin, destination, departure):
        """Return a route with external link IDs, or None for an unreachable pair."""
        item, = self.route_many([{"from": origin, "to": destination, "departure": departure}])
        if not item["ok"]:
            raise ValueError(item["error"])
        return item["result"]

    def set_weights(self, bin_index, seconds):
        """Atomically update a mapping of external link IDs to positive seconds."""
        self._native.call(self._handle, {
            "op": "car_weights", "bin": bin_index, "seconds": dict(seconds),
        })

    def close(self):
        self._finalizer()

    def __enter__(self):
        return self

    def __exit__(self, *_):
        self.close()
