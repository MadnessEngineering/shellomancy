"""Tests for prune_debug_objects.py: python3 -m unittest script/test_prune_debug_objects.py"""

import fcntl
import os
import sys
import tempfile
import unittest
from pathlib import Path

sys.path.insert(0, str(Path(__file__).parent))
import prune_debug_objects as prune  # noqa: E402


class StaleObjectsTest(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.target = Path(self.tmp.name) / "target"
        self.deps = self.target / "debug" / "deps"
        self.deps.mkdir(parents=True)
        (self.target / "debug" / ".cargo-lock").touch()

    def tearDown(self):
        self.tmp.cleanup()

    def touch(self, name: str) -> Path:
        path = self.deps / name
        path.write_bytes(b"x" * 10)
        return path

    def references(self, mapping):
        def read(binary: Path):
            names = mapping[binary.name]
            if names is None:
                raise RuntimeError("not Mach-O")
            return {os.path.realpath(self.deps / name) for name in names}

        return read

    def test_keeps_what_the_binary_names_and_drops_the_rest(self):
        self.touch("warp-aaaa")
        kept = self.touch("warp-aaaa.cgu1.0001.rcgu.o")
        stale = self.touch("warp-aaaa.cgu1.0000.rcgu.o")
        read = self.references({"warp-aaaa": [kept.name]})
        self.assertEqual(list(prune.stale_objects(self.deps, read)), [stale])

    def test_objects_without_a_binary_all_go(self):
        orphans = {self.touch("warp-bbbb.cgu.0.rcgu.o"), self.touch("warp-bbbb.cgu.1.rcgu.o")}
        read = self.references({})
        self.assertEqual(set(prune.stale_objects(self.deps, read)), orphans)

    def test_a_proc_macro_dylib_owns_its_objects(self):
        self.touch("libserde_derive-cccc.dylib")
        kept = self.touch("serde_derive-cccc.cgu.0.rcgu.o")
        read = self.references({"libserde_derive-cccc.dylib": [kept.name]})
        self.assertEqual(list(prune.stale_objects(self.deps, read)), [])

    def test_an_unreadable_binary_keeps_everything(self):
        self.touch("warp-dddd")
        self.touch("warp-dddd.cgu.0.rcgu.o")
        read = self.references({"warp-dddd": None})
        self.assertEqual(list(prune.stale_objects(self.deps, read)), [])

    def test_finds_deps_under_profiles_and_target_triples(self):
        triple_deps = self.target / "aarch64-apple-darwin" / "debug" / "deps"
        triple_deps.mkdir(parents=True)
        (triple_deps.parent / ".cargo-lock").touch()
        self.assertEqual(list(prune.deps_dirs(self.target)), [triple_deps, self.deps])

    def test_a_running_build_is_left_alone(self):
        self.touch("warp-eeee.cgu.0.rcgu.o")
        with open(self.target / "debug" / ".cargo-lock", "a") as held:
            fcntl.flock(held, fcntl.LOCK_EX)
            prune.prune([self.target], dry_run=False)
        self.assertTrue((self.deps / "warp-eeee.cgu.0.rcgu.o").exists())
        prune.prune([self.target], dry_run=False)
        self.assertFalse((self.deps / "warp-eeee.cgu.0.rcgu.o").exists())


@unittest.skipUnless(sys.platform == "darwin", "reads a real Mach-O debug map")
class RealBinaryTest(unittest.TestCase):
    def test_reads_oso_entries_from_a_compiled_binary(self):
        with tempfile.TemporaryDirectory() as tmp:
            source = Path(tmp) / "main.c"
            source.write_text("int main(void) { return 0; }\n")
            obj, binary = Path(tmp) / "main.o", Path(tmp) / "main"
            os.system(f"cc -g -c {source} -o {obj} && cc {obj} -o {binary}")
            self.assertIn(os.path.realpath(obj), prune.referenced_objects(binary))


if __name__ == "__main__":
    unittest.main()
