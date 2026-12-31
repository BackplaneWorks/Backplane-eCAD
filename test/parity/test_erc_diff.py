from collections import Counter
from unittest import TestCase

from erc_diff import matches_bus_rules


class BusOracle(TestCase):
    def test_only_bus_findings_can_come_from_the_newer_release(self):
        bus = ("bus_to_bus_conflict", "error", False, (("Label A", 1, 2),))
        pin = ("power_pin_not_driven", "error", False, (("GND", 3, 4),))
        old = {"/": Counter([bus, bus, pin])}
        new = {"/": Counter([bus])}
        native = {"/": Counter([bus, pin])}
        self.assertTrue(matches_bus_rules(old, native, new))
        self.assertFalse(matches_bus_rules(old, new, new))
        self.assertFalse(matches_bus_rules(old, native, old))
        self.assertFalse(matches_bus_rules(old, native, {"/child": new["/"]}))
        self.assertFalse(matches_bus_rules(old, {"/": Counter([pin])}, new))
