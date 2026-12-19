import unittest

from recordplayer.catalog import find_track


class FindTrackTest(unittest.TestCase):
    def test_matches_despite_version_suffixes(self):
        tracks = [{"title": t} for t in
                  ("Breathe (In the Air)", "Time - 2011 Remaster", "Cómo Me Quieres", "Us")]
        for heard, expected in (
            ("Breathe (In the Air) [2023 Remaster]", 0),
            ("Time", 1),
            ("Cómo me quieres", 2),
            ("Use Somebody", None),
            ("Money", None),
            ("(Untitled)", None),
        ):
            with self.subTest(heard=heard):
                self.assertEqual(find_track(heard, tracks), expected)


if __name__ == "__main__":
    unittest.main()
