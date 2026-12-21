"""Calls native bounded coordinate streams through compact owned binary batches."""
from array import array
import ctypes as ct
import threading
import weakref


class _Query(ct.Structure):
    _fields_ = [(key, ct.c_double) for key in (
        "origin_x", "origin_y", "destination_x", "destination_y", "departure")]


class _Journey(ct.Structure):
    _fields_ = [(key, ct.c_uint32) for key in (
        "status", "search_truncated", "departure", "arrival", "boardings",
        "access_stop", "access_duration", "egress_stop", "egress_duration")]
    _fields_ += [("generalized_cost", ct.c_double)]
    _fields_ += [(key, ct.c_uint64) for key in ("leg_offset", "leg_count", "error_offset", "error_length")]
    _fields_ += [("statistics", ct.c_uint64 * 10)]


class _Leg(ct.Structure):
    _fields_ = [(key, ct.c_uint32) for key in ("kind", "from_stop", "to_stop", "trip", "departure", "arrival")]


class _View(ct.Structure):
    _fields_ = [("journeys", ct.POINTER(_Journey)), ("journey_count", ct.c_size_t),
                ("legs", ct.POINTER(_Leg)), ("leg_count", ct.c_size_t),
                ("errors", ct.POINTER(ct.c_ubyte)), ("error_bytes", ct.c_size_t),
                ("error", ct.c_char_p)]


STATISTICS = ("connections_scanned", "connections_pruned", "labels_improved", "boarding_rounds",
              "labels_pruned_by_history", "labels_pruned_by_bound", "transfers_considered",
              "transfers_pruned", "path_nodes", "bound_settled_stops")


def bind(lib):
    """Register the additive binary ABI; older libraries retain the JSON methods."""
    try:
        version = lib.mmr_coordinate_batch_version
    except AttributeError:
        return False
    version.argtypes = []
    version.restype = ct.c_uint32
    if version() != 1:
        return False
    signatures = {
        "mmr_coordinate_stream_open": ([ct.c_int64, ct.POINTER(_Query), ct.c_size_t, ct.c_size_t], ct.c_void_p),
        "mmr_coordinate_stream_error": ([ct.c_void_p], ct.c_char_p),
        "mmr_coordinate_stream_next": ([ct.c_void_p, ct.c_size_t], ct.c_void_p),
        "mmr_coordinate_batch_view": ([ct.c_void_p, ct.POINTER(_View)], ct.c_bool),
        "mmr_coordinate_batch_free": ([ct.c_void_p], None),
        "mmr_coordinate_stream_close": ([ct.c_void_p], None),
    }
    for name, (arguments, result) in signatures.items():
        function = getattr(lib, name)
        function.argtypes, function.restype = arguments, result
    return True


def _positive(value, name):
    if isinstance(value, bool) or not isinstance(value, int) or value < 1:
        raise ValueError(f"{name} must be a positive integer")
    return value


def _seconds(value):
    if not isinstance(value, str):
        return float(value)
    hours, minutes, seconds = value.split(":")
    h, m, s = int(hours), int(minutes), float(seconds)
    if h < 0 or not 0 <= m < 60 or not 0 <= s < 60:
        raise ValueError(f"Invalid service-day time: {value}")
    return h * 3600 + m * 60 + s


def _pack(queries):
    try:
        view = memoryview(queries)
    except TypeError:
        values = array("d")
        for row in queries:
            if isinstance(row, dict):
                origin, destination = row["origin"], row["destination"]
                row = (*origin, *destination, _seconds(row["departure"]))
            if len(row) != 5:
                raise ValueError("Each coordinate request needs origin_x, origin_y, destination_x, destination_y, departure")
            values.extend((*map(float, row[:4]), _seconds(row[4])))
        view = memoryview(values)
    if view.format != "d" or not view.c_contiguous or view.ndim not in (1, 2):
        raise ValueError("Coordinate buffer must be C-contiguous native float64 with five columns")
    if view.ndim == 2 and view.shape[1] != 5 or view.nbytes % ct.sizeof(_Query):
        raise ValueError("Coordinate buffer must have five columns")
    count = view.nbytes // ct.sizeof(_Query)
    storage_type = _Query * count
    storage = storage_type.from_buffer_copy(view) if view.readonly else storage_type.from_buffer(view)
    return storage, count


class CoordinateBatch:
    """Owns one compact result batch, independent of its stream/router lifetime.

    No-path results are None; invalid requests retain their original position.
    Use a context manager or close() to release native storage promptly. Conversion
    to journey dictionaries is lazy: only requested rows are materialized in Python.
    """
    def __init__(self, native, pointer):
        self._native = native
        self._view = _View()
        self._finalizer = weakref.finalize(self, native.lib.mmr_coordinate_batch_free, pointer)
        if not pointer or not native.lib.mmr_coordinate_batch_view(pointer, ct.byref(self._view)):
            self.close()
            raise RuntimeError("Native coordinate batch has no valid view")
        if self._view.error:
            error = self._view.error.decode("utf-8")
            self.close()
            raise ValueError(error)

    def __len__(self):
        self._check()
        return self._view.journey_count

    def _check(self):
        if not self._finalizer.alive:
            raise RuntimeError("Coordinate batch is closed")

    def record(self, index):
        """Return an ordered {ok,result|error} entry matching the JSON batch contract."""
        self._check()
        if not 0 <= index < self._view.journey_count:
            raise IndexError(index)
        row = self._view.journeys[index]
        if row.status == 2:
            address = ct.addressof(self._view.errors.contents) + row.error_offset
            return {"ok": False, "error": ct.string_at(address, row.error_length).decode("utf-8")}
        if row.status == 0:
            return {"ok": True, "result": None}
        legs = []
        for i in range(row.leg_offset, row.leg_offset + row.leg_count):
            leg = self._view.legs[i]
            value = {"kind": "transit" if leg.kind else "walk", "from": leg.from_stop,
                     "to": leg.to_stop, "departure": leg.departure, "arrival": leg.arrival}
            if leg.kind:
                value["trip"] = leg.trip
            legs.append(value)
        journey = {"departure": row.departure, "arrival": row.arrival, "boardings": row.boardings,
                   "generalized_cost": row.generalized_cost,
                   "access": {"stop": row.access_stop, "duration": row.access_duration},
                   "egress": {"stop": row.egress_stop, "duration": row.egress_duration},
                   "legs": legs, "pareto_arrivals": [],
                   "statistics": dict(zip(STATISTICS, row.statistics))}
        if row.search_truncated:
            journey["search_truncated"] = True
        return {"ok": True, "result": journey}

    def journey(self, index):
        """Return one journey or None; raise ValueError for that row's invalid query."""
        record = self.record(index)
        if not record["ok"]:
            raise ValueError(f"Coordinate query {index}: {record['error']}")
        return record["result"]

    def __iter__(self):
        for index in range(len(self)):
            yield self.record(index)

    def close(self):
        self._finalizer()

    def __enter__(self):
        self._check()
        return self

    def __exit__(self, *_):
        self.close()


class CoordinateStream:
    """Owns continuous native scheduling; output batch size does not create a routing barrier."""
    def __init__(self, native, handle, queries, batch_size, max_pending):
        self._native = native
        self.batch_size = _positive(batch_size, "batch_size")
        _positive(max_pending, "max_pending")
        if not native.coordinate_batches:
            raise RuntimeError("Native coordinate batches require client API 3; rebuild mmrouter-ffi")
        storage, count = _pack(queries)
        pointer = native.lib.mmr_coordinate_stream_open(handle, storage, count, max_pending)
        if not pointer:
            raise RuntimeError("Native coordinate stream returned a null handle")
        self._lock = threading.Lock()
        self._finalizer = weakref.finalize(self, native.lib.mmr_coordinate_stream_close, pointer)
        self._pointer = pointer
        error = native.lib.mmr_coordinate_stream_error(pointer)
        if error:
            self.close()
            raise ValueError(error.decode("utf-8"))

    def __iter__(self):
        return self

    def __next__(self):
        with self._lock:
            if not self._finalizer.alive:
                raise StopIteration
            pointer = self._native.lib.mmr_coordinate_stream_next(self._pointer, self.batch_size)
            try:
                batch = CoordinateBatch(self._native, pointer)
            except BaseException:
                self._finalizer()
                raise
            if len(batch):
                return batch
            batch.close()
            self._finalizer()
            raise StopIteration

    def close(self):
        with self._lock:
            self._finalizer()

    def __enter__(self):
        return self

    def __exit__(self, *_):
        self.close()
