"""Differential/lifetime checks of the binary stream against the scalar coordinate API."""
from array import array
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path
import unittest

from multimodal_router import Router

CONFIG = Path(__file__).resolve().parents[2] / "examples/interop/matsim_config.xml"


class CoordinateBatchTests(unittest.TestCase):
    def test_native_batches_match_scalar_and_preserve_mixed_error_positions(self):
        with Router(CONFIG, threads=2) as router:
            expected = router.route_coordinates((0, 0), (1000, 0), "07:59:00")
            queries = [[0., 0., 1000., 0., 28740.] for _ in range(31)]
            queries[7][0] = float("nan")
            queries[19][4] = -1.
            records = router.route_coordinates_many(queries, batch_size=2, max_pending=3)
            self.assertEqual(len(records), 31)
            for i, row in enumerate(records):
                if i in (7, 19):
                    self.assertFalse(row["ok"])
                else:
                    self.assertEqual(row, {"ok": True, "result": expected})

    def test_buffers_empty_batches_and_batch_lifetime(self):
        with Router(CONFIG, threads=2) as router:
            values = array("d", [0, 0, 1000, 0, 28740] * 7)
            with router.coordinate_batches(values, batch_size=3, max_pending=2) as stream:
                first = next(stream)
                self.assertEqual(len(first), 3)
            router.close()
            self.assertIsNotNone(first.journey(0))
            first.close()
            with self.assertRaisesRegex(RuntimeError, "closed"):
                first.journey(0)
        with Router(CONFIG, threads=2) as router:
            self.assertEqual(router.route_coordinates_many([]), [])
            with self.assertRaisesRegex(ValueError, "positive"):
                router.coordinate_batches(values, batch_size=0)
            with self.assertRaisesRegex(ValueError, "five columns"):
                router.coordinate_batches(array("d", [1, 2]))
            matrix = memoryview(values).cast("B").cast("d", shape=[7, 5]).toreadonly()
            self.assertEqual(len(router.route_coordinates_many(matrix, batch_size=3, max_pending=1)), 7)

    def test_stream_keeps_engine_alive_and_other_streams_make_progress(self):
        with Router(CONFIG, threads=2) as router:
            queries = [[0, 0, 1000, 0, 28740]] * 100
            with router.coordinate_batches(queries, max_pending=3) as first:
                second = router.coordinate_batches(queries[:7], max_pending=2)
                router.close()
                with second:
                    with next(second) as batch:
                        self.assertEqual(len(batch), 7)
                with next(first) as batch:
                    self.assertEqual(len(batch), 100)

    def test_async_views_and_concurrent_batch_calls_share_the_engine(self):
        queries = [{"origin": [0, 0], "destination": [1000, 0], "departure": "07:59:00"}] * 19
        with Router.load(CONFIG, threads=2) as session:
            with ThreadPoolExecutor(max_workers=2) as workers:
                results = list(workers.map(lambda _: session.worker().route_coordinates_many(
                    queries, batch_size=3, max_pending=4), range(4)))
            self.assertTrue(all(result == results[0] for result in results))


if __name__ == "__main__":
    unittest.main()
