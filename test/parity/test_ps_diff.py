from unittest import TestCase

from ps_diff import first_difference, same_filled_path


def polygon(points, dash="solidline"):
    lines = tuple(f"{x} {y} " + ("lineto" if i else "moveto")
                  for i, (x, y) in enumerate(points + points[:1]))
    return ("poly1", "", lines, ("black", "1 setlinewidth", dash))


class FilledPaths(TestCase):
    def test_rotation_and_rounded_subdivision(self):
        corners = [(20000, 20000), (30000, 20001), (30000, 40000)]
        split = corners[1:] + corners[:1] + [(21500, 20000.2)]
        for a, b in [(corners, split), (split, corners)]:
            self.assertTrue(same_filled_path(polygon(a), polygon(b)))

    def test_changed_outline_hole_direction_and_dash(self):
        corners = [(20000, 20000), (30000, 20000), (30000, 40000)]
        for extra in [[(21000, 20000.2)], [(26000, 20000), (25000, 20000)],
                      [(26000, 20000), (26000, 21000), (27000, 21000), (26000, 20000)]]:
            self.assertFalse(same_filled_path(polygon(corners), polygon(corners[:1] + extra + corners[1:])))
        self.assertFalse(same_filled_path(polygon(corners), polygon(corners[::-1])))
        self.assertFalse(same_filled_path(polygon(corners), polygon(corners, "dashed")))

    def test_only_exact_neighbor_swaps_in_the_same_ink(self):
        a, b, c = [polygon([(x, 0), (x + 1, 0), (x, 1)]) for x in (1, 4, 7)]
        self.assertIsNone(first_difference([a, b, c], [b, a, c]))
        self.assertEqual(first_difference([a, b, c], [c, b, a]), 0)
        self.assertEqual(first_difference([a, b], [b, c]), 0)
        self.assertEqual(first_difference([a, b], [a]), 1)
        for other in [(*b[:3], ("red", "1 setlinewidth", "solidline")), ("poly0", *b[1:])]:
            self.assertEqual(first_difference([a, other], [other, a]), 0)
