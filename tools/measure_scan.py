"""Compare parallel source scanning builds on synthetic Windows inputs."""
import argparse
import hashlib
import json
from pathlib import Path
import runpy
import shutil
import tempfile


REPO = Path(__file__).resolve().parents[1]
FANOUT = runpy.run_path(str(REPO / "tools/measure_fanout.py"))
CLASSES = FANOUT["CLASSES"]
SCALE = CLASSES["SCALE"]
TERMS, require, run, snapshot = (SCALE[name] for name in ("TERMS", "require", "run", "snapshot"))
WARMUPS, REPEATS = SCALE["WARMUPS"], SCALE["REPEATS"]
AFTER = SCALE["BINARY"]
BEFORE = AFTER.with_name("dominomap-pre-parallel.exe")
BEFORE_SHA256 = "b002f12f3dcb266e7cdfe2c4461068c880b34d9c496efccef7529da738db2223"
VERSIONS = [("before", BEFORE), ("after", AFTER)]
READER = "tree-sitter"
SHAPES = ("nodes", "nodes-50k", "csharp")
STATES = ("warm", "edit-1", "delete-1", "initial")


def digest(path):
    return hashlib.sha256(path.read_bytes()).hexdigest()


def builds():
    return {version: digest(binary) for version, binary in VERSIONS}


def source(index, shape, changed=False):
    data = SCALE["job"](index, "nodes", changed)
    return data.ljust(50 * 1024, b" ") if shape == "nodes-50k" else data


def fixture(root, files, shape):
    if shape == "csharp":
        return FANOUT["fixture"](root, files, "fanout")[0]
    SCALE["generate"](root, files, "nodes")
    if shape == "nodes-50k":
        for i in range(files - 2):
            (root / f"J{i:05}.sql").write_bytes(source(i, shape))
    return None


def mutate(root, files, shape, state, targets):
    action = state.split("-")[0]
    if shape == "csharp":
        # Any shape but "hub" edits or deletes 1% of the worker files.
        CLASSES["mutate"](root, files, "single", action, targets)
        return
    count = files // 100
    for i in range(0 if action == "edit" else 1, 2 * count, 2):
        path = root / f"J{i:05}.sql"
        if action == "edit":
            path.write_bytes(source(i, shape, True))
        else:
            path.unlink()


def probe(shape, state):
    if shape == "csharp":
        return (b"StockLookup.Worker1.After1\tconfirmed" if state == "edit-1"
                else b"No matching definition for Worker1.Load1")
    return (b"dbo.Job00000_0\tdbo.Bucket4\tconfirmed" if state == "edit-1"
            else b"Missing procedure dbo.Job00001_0")


def rounds(args):
    return (None,) if args.single else range(args.start_round, args.end_round)


def order_for(sample):
    return VERSIONS if sample is None or sample % 2 == 0 else VERSIONS[::-1]


def pair(args, root, sample, state, command, database, check):
    """Run both builds once. `database` supplies each build's index file."""
    order = order_for(sample)
    results = []
    for version, binary in order:
        db = database(version)
        out, elapsed, peak = run(root, db, READER, command, binary)
        check(version, out, db)
        results.append(dict(
            reader=READER, shape=args.shape, files=args.files, state=state, command=command,
            version=version, round=sample, warmup=sample is not None and sample < WARMUPS,
            first=order[0][0], ms=round(elapsed, 3), peak_mib=round(peak / 1048576, 3),
            db_bytes=db.stat().st_size, check="equal",
            before_sha256=args.builds["before"], after_sha256=args.builds["after"]))
    require(results[0]["db_bytes"] == results[1]["db_bytes"], f"{state}: database sizes differ")
    for result in results:
        print(json.dumps(result, separators=(",", ":")), flush=True)
    return len(results)


def initial(args, work, root):
    # Opening a freshly written file costs more the first time. Do that here, so a
    # run without warmup rounds does not charge it to whichever build goes first.
    for path in root.rglob("*"):
        if path.is_file():
            path.read_bytes()
    count = 0
    for sample in rounds(args):
        with tempfile.TemporaryDirectory(dir=work, prefix="pair-") as temp:
            seen = {}

            def check(version, out, db):
                seen[version] = (out, snapshot(db))
                require(len(seen[version][1]["files"]) == args.files, "Wrong initial inventory")

            count += pair(args, root, sample, "initial", "trace",
                          lambda version: Path(temp) / f"{version}.sqlite3", check)
            require(seen["before"] == seen["after"], "Initial analysis differs between builds")
    return count


def measure(args, work):
    root = work / "input"
    targets = fixture(root, args.files, args.shape)
    if args.state == "initial":
        return initial(args, work, root)
    baseline = {version: work / f"baseline-{version}.sqlite3" for version, _ in VERSIONS}
    first = {version: run(root, baseline[version], READER, "trace", binary)[0]
             for version, binary in VERSIONS}
    base = snapshot(baseline["before"])
    require(len(base["files"]) == args.files, "Wrong initial inventory")
    require(first["before"] == first["after"] and base == snapshot(baseline["after"]),
            "Baseline differs between builds")
    require(baseline["before"].stat().st_size == baseline["after"].stat().st_size,
            "Baseline database sizes differ")

    count = 0
    if args.state == "warm":
        # Both builds query the index saved by the earlier build, which must stay valid.
        shared = baseline["before"]
        for command in (args.command,) if args.command else TERMS:
            expected = run(root, shared, READER, command, BEFORE)[0]

            def check(version, out, db):
                require(out == expected, f"warm {command} differs for {version}")

            for sample in rounds(args):
                count += pair(args, root, sample, "warm", command, lambda _: shared, check)
            require(snapshot(shared) == base, f"Warm {command} changed the graph")
        return count

    mutate(root, args.files, args.shape, args.state, targets)
    fresh = {version: work / f"fresh-{version}.sqlite3" for version, _ in VERSIONS}
    rebuilt = {version: run(root, fresh[version], READER, "trace", binary)[0]
               for version, binary in VERSIONS}
    expected = snapshot(fresh["before"])
    lost = args.files // 100 if args.state == "delete-1" else 0
    require(len(expected["files"]) == args.files - lost, "Wrong changed inventory")
    require(probe(args.shape, args.state) in rebuilt["before"], "Change is not visible")
    require(rebuilt["before"] == rebuilt["after"] and expected == snapshot(fresh["after"]),
            "Fresh analysis differs between builds")
    other = {command: run(root, fresh["before"], READER, command, BEFORE)[0]
             for command in TERMS if command != "trace"}
    shared = work / "incremental.sqlite3"

    def database(version):
        shutil.copyfile(baseline[version], shared)
        return shared

    for sample in rounds(args):
        def check(version, out, db):
            require(out == rebuilt["before"], f"{args.state}: {version} trace differs from rebuild")
            require(snapshot(db) == expected, f"{args.state}: {version} graph differs from rebuild")
            if sample is None or sample == args.start_round:
                for command, output in other.items():
                    binary = dict(VERSIONS)[version]
                    require(run(root, db, READER, command, binary)[0] == output,
                            f"{args.state}: {version} {command} differs from rebuild")

        count += pair(args, root, sample, args.state, "trace", database, check)
    return count


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("files", type=int, choices=(100, 1000, 10000))
    parser.add_argument("--shape", choices=SHAPES, required=True)
    parser.add_argument("--state", choices=STATES, required=True)
    parser.add_argument("--command", choices=TERMS, help="Measure one command in the warm state")
    parser.add_argument("--single", action="store_true", help="One pair without warmups")
    parser.add_argument("--start-round", type=int, default=0)
    parser.add_argument("--end-round", type=int, default=WARMUPS + REPEATS)
    args = parser.parse_args()
    if args.command and args.state != "warm":
        parser.error("--command requires --state warm")
    if not 0 <= args.start_round < args.end_round <= WARMUPS + REPEATS:
        parser.error("Expected 0 <= start round < end round <= 16")
    target = REPO / "target"
    require(target.is_dir() and target.resolve() == target, "Expected local target directory")
    for _, binary in VERSIONS:
        require(binary.is_file() and binary.resolve() == binary, f"Missing local build {binary.name}")
    args.builds = builds()
    require(args.builds["before"] == BEFORE_SHA256, "Unexpected earlier build")
    with tempfile.TemporaryDirectory(dir=target, prefix="dominomap-scan-") as scratch:
        work = Path(scratch)
        require(work.resolve().parent == target, "Unexpected scratch location")
        count = measure(args, work)
    require(builds() == args.builds, "A build changed during the run")
    print(f"Completed {count} measurements", flush=True)


if __name__ == "__main__":
    main()
