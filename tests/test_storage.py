import tempfile
import unittest
from pathlib import Path

from recordplayer.catalog import manual
from recordplayer.storage import Records


class RecordsTest(unittest.TestCase):
    def test_played_records_survive_a_restart(self):
        with tempfile.TemporaryDirectory() as d:
            home = Path(d)
            a, b = manual("Björk - Post"), manual("Untitled")
            self.assertEqual((a["artist"], a["title"], b["artist"]), ("Björk", "Post", ""))
            records = Records(home)
            for album in (a, b, a):
                records.played(album)
            again = Records(home)
            self.assertEqual([(r["title"], r["plays"]) for r in again.list()],
                             [("Post", 2), ("Untitled", 1)])
            again.remove(a["id"])
            self.assertEqual(len(Records(home).list()), 1)

    def test_unreadable_file_is_kept(self):
        with tempfile.TemporaryDirectory() as d:
            (Path(d) / "records.json").write_text("{broken")
            self.assertEqual(Records(Path(d)).list(), [])
            self.assertEqual((Path(d) / "records.bad").read_text(), "{broken")


if __name__ == "__main__":
    unittest.main()
