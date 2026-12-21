"""Verify native road batches, turn restrictions, closure and weight isolation."""

from pathlib import Path
import unittest

from multimodal_router.car import Router

NETWORK = Path(__file__).resolve().parents[2] / "examples/car/network.xml"


class CarTests(unittest.TestCase):
    def test_departure_bins_and_updates(self):
        with Router(NETWORK, threads=2) as router:
            result = router.route("O", "D", "23:59:59.999999999")
            self.assertEqual(result, {"links": ["O", "signal", "D"], "bin": 47, "travel_s": 3})
            router.set_weights(48, {"signal": 10})
            after = router.route("O", "D", "24:00:00")
            self.assertEqual(after, {"links": ["O", "bypass", "D"], "bin": 48, "travel_s": 6})
            with self.assertRaises(ValueError):
                router.set_weights(48, {"signal": 1, "bypass": -1})
            self.assertEqual(router.route("O", "D", "30:00:00"), after)
            self.assertEqual(router.route("O", "D", "23:59:59"), result)
            self.assertIsNone(router.route("D", "O", "00:00:00"))
        with self.assertRaises(ValueError):
            router.route("O", "D", "00:00:00")

    def test_custom_bins_and_ordered_errors(self):
        with Router(NETWORK, width_s=1200, end_s=3600) as router:
            batch = router.route_many([
                {"from": start, "to": "D", "departure": "03:00:00"}
                for start in ("missing", "short", "O")
            ])
            self.assertFalse(batch[0]["ok"])
            self.assertEqual(batch[1]["result"]["bin"], 3)
            self.assertEqual(batch[1]["result"]["links"], ["short", "D"])
            self.assertEqual(batch[2]["result"]["links"], ["O", "signal", "D"])
