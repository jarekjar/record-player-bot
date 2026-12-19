import unittest

import numpy as np

from recordplayer.catalog import find_track
from recordplayer.song_id import has_music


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


class HasMusicTest(unittest.TestCase):
    def test_hum_is_not_music(self):
        t = np.arange(48000 * 4) / 48000
        noise = np.random.default_rng(1).normal(0, 1e-4, len(t))
        hum = 0.03 * np.sin(2 * np.pi * 60 * t) + 0.0003 * np.sin(2 * np.pi * 420 * t) + noise
        self.assertFalse(has_music(hum))
        self.assertTrue(has_music(hum + 0.01 * np.sin(2 * np.pi * 880 * t)))


if __name__ == "__main__":
    unittest.main()
