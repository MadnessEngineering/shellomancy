#!/usr/bin/env python3
"""Deletes the debug object files no binary uses any more.

On macOS a dev build (split-debuginfo = "unpacked", also the platform default) keeps a binary's
debug info in its codegen units' `.rcgu.o` files next to it in `deps/`, and the binary records
their paths (its OSO entries). Each rebuild writes new units and never deletes the old ones, so
`target/debug/deps` grows without bound: 130 GB in this repo by December 2026.

Loose objects only belong to binary crates (a library's go inside its rlib), and they share the
binary's `name-hash` file stem. So for each stem with loose objects, this reads that binary's OSO
entries with `nm` and deletes every object it doesn't name. Objects whose binary is gone (a
failed link, an old test target) all go. A deps dir whose build lock a running cargo holds is
skipped, since its objects may belong to a link in progress.

    script/prune_debug_objects.py [--dry-run] [TARGET_DIR ...]   (default: ./target)
"""

from __future__ import annotations

import argparse
import fcntl
import os
import subprocess
import sys
from collections import defaultdict
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path
from typing import Callable, Iterable, Iterator

OBJECT_SUFFIX = ".rcgu.o"


def deps_dirs(target_dir: Path) -> Iterator[Path]:
    """Every profile's deps dir: target/<profile>/deps and target/<triple>/<profile>/deps."""
    locks = [*target_dir.glob("*/.cargo-lock"), *target_dir.glob("*/*/.cargo-lock")]
    for lock in sorted(locks):
        deps = lock.parent / "deps"
        if deps.is_dir():
            yield deps


def objects_by_stem(deps: Path) -> dict[str, list[Path]]:
    """Loose objects grouped by owning stem: `warp-1a2b.<cgu>.rcgu.o` belongs to `warp-1a2b`."""
    groups: dict[str, list[Path]] = defaultdict(list)
    with os.scandir(deps) as entries:
        for entry in entries:
            if entry.name.endswith(OBJECT_SUFFIX) and entry.is_file(follow_symlinks=False):
                groups[entry.name.split(".", 1)[0]].append(Path(entry.path))
    return groups


def owner(deps: Path, stem: str) -> Path | None:
    """The binary a stem's objects belong to: an executable, or a proc-macro's dylib."""
    for candidate in (deps / stem, deps / f"lib{stem}.dylib"):
        if candidate.is_file():
            return candidate
    return None


def referenced_objects(binary: Path) -> set[str]:
    """The object paths a Mach-O binary's debug map points at."""
    result = subprocess.run(
        ["nm", "-ap", str(binary)], capture_output=True, text=True, check=False
    )
    if result.returncode != 0:
        raise RuntimeError(f"nm failed on {binary}: {result.stderr.strip()}")
    paths = set()
    for line in result.stdout.splitlines():
        _, sep, path = line.partition(" OSO ")
        if sep:
            paths.add(os.path.realpath(path.strip()))
    return paths


def stale_objects(
    deps: Path, read_references: Callable[[Path], set[str]] = referenced_objects
) -> Iterator[Path]:
    """Objects in `deps` that no binary uses. A binary nm can't read keeps all its objects."""
    groups = objects_by_stem(deps)
    owners = {stem: owner(deps, stem) for stem in groups}

    def references(stem: str) -> set[str] | None:
        binary = owners[stem]
        if binary is None:
            return set()
        try:
            return read_references(binary)
        except RuntimeError as error:
            print(f"  keeping {stem}'s objects: {error}", file=sys.stderr)
            return None

    with ThreadPoolExecutor(max_workers=os.cpu_count() or 4) as pool:
        used_by_stem = dict(zip(groups, pool.map(references, groups)))
    for stem, objects in groups.items():
        used = used_by_stem[stem]
        if used is None:
            continue
        for path in objects:
            if os.path.realpath(path) not in used:
                yield path


def build_lock(deps: Path):
    """Takes the profile's cargo build lock without waiting; None while a build holds it."""
    handle = open(deps.parent / ".cargo-lock", "a")
    try:
        fcntl.flock(handle, fcntl.LOCK_EX | fcntl.LOCK_NB)
    except BlockingIOError:
        handle.close()
        return None
    return handle


def human_size(size: int) -> str:
    return f"{size / 1e9:.1f} GB" if size >= 1e9 else f"{size / 1e6:.0f} MB"


def prune(target_dirs: Iterable[Path], dry_run: bool) -> int:
    total_files = total_bytes = 0
    for target_dir in target_dirs:
        for deps in deps_dirs(target_dir):
            lock = build_lock(deps)
            if lock is None:
                print(f"{deps}: a build is running; skipped")
                continue
            try:
                files = size = 0
                for path in stale_objects(deps):
                    try:
                        size += path.stat().st_size
                        if not dry_run:
                            path.unlink()
                        files += 1
                    except FileNotFoundError:
                        pass
            finally:
                lock.close()
            if files:
                verb = "would free" if dry_run else "freed"
                print(f"{deps}: {files} stale objects, {verb} {human_size(size)}")
            total_files += files
            total_bytes += size
    if total_files == 0:
        print("No stale debug objects.")
    return 0


def main(argv: list[str]) -> int:
    parser = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    parser.add_argument("target_dirs", nargs="*", type=Path, default=[Path("target")])
    parser.add_argument("--dry-run", action="store_true", help="report, delete nothing")
    args = parser.parse_args(argv)
    return prune(args.target_dirs, args.dry_run)


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
