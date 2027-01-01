"""Windows-only synthetic scale probe. Run one configuration at a time under tether."""
import argparse
import ctypes as ct
from ctypes.wintypes import BOOL, DWORD, HANDLE
import json
from pathlib import Path
import shutil
import sqlite3
import statistics
import subprocess
import tempfile
import time

REPO = Path(__file__).resolve().parents[1]
BINARY = REPO / "target/release/dominomap.exe"
FIXTURE = REPO / "tests/fixtures/dynamic/StockLookup.cs"
TERMS = {"trace": "창고 재고 확인", "impact": "Anchor", "find": "창고재고확인"}
WARMUPS, REPEATS = 2, 14


class Counters(ct.Structure):
    _fields_ = [("cb", DWORD), ("faults", DWORD), ("peak", ct.c_size_t),
                ("remaining", ct.c_size_t * 7)]


# Query only our child's retained process handle. This is the process high
# water mark, not a polling sample or an estimate based on the parent.
read_memory = ct.WinDLL("kernel32", use_last_error=True).K32GetProcessMemoryInfo
read_memory.argtypes = [HANDLE, ct.POINTER(Counters), DWORD]
read_memory.restype = BOOL


def require(condition, message):
    if not condition:
        raise RuntimeError(message)


def run(root, db, reader, command, binary=BINARY):
    args = [str(binary), command, TERMS[command], "--details", "--root", str(root),
            "--db", str(db), "--sql-parser", reader]
    start = time.perf_counter_ns()
    with subprocess.Popen(args, cwd=REPO, stdout=subprocess.PIPE, stderr=subprocess.PIPE,
                          creationflags=subprocess.CREATE_NO_WINDOW) as child:
        out, err = child.communicate()
        elapsed = (time.perf_counter_ns() - start) / 1e6
        info = Counters()
        info.cb = ct.sizeof(info)
        if not read_memory(int(child._handle), ct.byref(info), info.cb):
            raise ct.WinError(ct.get_last_error())
        require(info.peak > 0, "No working set measurement")
        require(child.returncode == 0 and not err,
                f"{command} failed ({child.returncode}): {err.decode('utf-8', 'replace')}")
    return out, elapsed, info.peak


def job(index, shape, changed=False):
    # Independently vary bytes, edges, and procedure count at the same file count.
    procs = 4 if shape == "nodes" else 1
    reads = 4 if shape == "dense" else 1
    size = 4096 if shape == "wide" else 512
    sql = []
    for p in range(procs):
        sql.append(f"CREATE PROCEDURE dbo.Job{index:05}_{p} AS\n")
        for r in range(reads):
            bucket = (index + p + r + 4 * changed) % 8
            sql.append(f"SELECT id FROM dbo.Bucket{bucket};\n")
        sql.append("GO\n")
    data = "".join(sql).encode("ascii")
    require(len(data) <= size, "Invalid target size")
    return data.ljust(size, b" ")


def generate(root, files, shape):
    root.mkdir()
    (root / "StockLookup.cs").write_bytes(FIXTURE.read_bytes())
    tables = ["Anchor"] + [f"Bucket{i}" for i in range(8)]
    anchor = "".join(f"CREATE TABLE dbo.{name}(id int);\n" for name in tables)
    anchor += ("GO\nCREATE PROC dbo.LookupStock AS\nSELECT id FROM dbo.Anchor;\n"
               "EXEC dbo.Job00000_0;\nEXEC dbo.Job00001_0;\n")
    (root / "Anchor.sql").write_bytes(anchor.encode("ascii"))
    for i in range(files - 2):
        (root / f"J{i:05}.sql").write_bytes(job(i, shape))


def rows(db, query):
    return list(db.execute(query))


def snapshot(db_path):
    # Ignore storage IDs. Preserve complete identities, nullable destinations,
    # duplicate counts, evidence, state flow, spans, and serialized facts.
    db = sqlite3.connect(db_path.as_uri() + "?mode=ro", uri=True)
    try:
        require(db.execute("PRAGMA integrity_check").fetchall() == [("ok",)], "Corrupt index")
        require(not db.execute("PRAGMA foreign_key_check").fetchall(), "Orphan edge")
        nodes = rows(db, "SELECT kind,name,file,line FROM nodes ORDER BY 1,2,3,4")
        require(len(set(nodes)) == len(nodes), "Non-unique node identity in synthetic data")
        return {
            "files": rows(db, "SELECT path,hash FROM files ORDER BY 1"),
            "contents": rows(db, "SELECT hash,facts,spans FROM contents ORDER BY 1"),
            "nodes": nodes,
            "edges": rows(db, """SELECT a.kind,a.name,a.file,a.line,b.kind,b.name,b.file,b.line,
                       e.file,e.line,e.reason,e.confidence,e.flow FROM edges e
                       JOIN nodes a ON a.id=e.from_id LEFT JOIN nodes b ON b.id=e.to_id
                       ORDER BY 1,2,3,4,5,6,7,8,9,10,11,12,13""")
        }
    finally:
        db.close()


def measure(args, work):
    root = work / "input"
    generate(root, args.files, args.shape)
    db = work / "incremental.sqlite3"
    results = []

    def record(phase, command, times, peaks, graph, evidence=""):
        result = dict(reader=args.reader, shape=args.shape, files=args.files,
                      state=phase, command=command, scanned=len(graph["files"]),
                      bytes=sum((root / f).stat().st_size for f, _ in graph["files"]),
                      nodes=len(graph["nodes"]), edges=len(graph["edges"]),
                      samples=len(times), ms=round(statistics.median(times), 3),
                      peak_mib=round(max(peaks) / 1048576, 3), check=evidence)
        print(json.dumps(result, separators=(",", ":")), flush=True)
        results.append(result)

    def query(command="trace", path=db):
        return run(root, path, args.reader, command)

    first, elapsed, peak = query()
    base = snapshot(db)
    require(len(base["files"]) == args.files, "Input count")
    require(b"dbo.Job00000_0\tdbo.Bucket0\tconfirmed" in first, "Missing edit probe")
    require(b"dbo.Job00001_0\tdbo.Bucket1\tconfirmed" in first, "Missing delete probe")
    record("initial", "trace", [elapsed], [peak], base, "baseline")

    if args.part in ("all", "warm", *TERMS):
        for command in TERMS:
            if args.part in TERMS and args.part != command:
                continue
            samples = [query(command) for _ in range(WARMUPS + REPEATS)]
            require(all(result == samples[0][0] for result, _, _ in samples), "Warm result changed")
            require(TERMS["trace"].encode() in samples[0][0], "Probe label absent")
            observed = samples[WARMUPS:]
            record("warm", command, [t for _, t, _ in observed],
                   [p for _, _, p in observed], base, "stable")
        require(base == snapshot(db), "Warm graph changed")

    for rate in (1, 10):
        if args.part not in ("all", "changes", f"change-{rate}"):
            continue
        count = args.files * rate // 100
        edited = list(range(0, 2 * count, 2))
        deleted = list(range(1, 2 * count, 2))
        for action, indices in (("edit", edited), ("delete", deleted)):
            for i in indices:
                path = root / f"J{i:05}.sql"
                if action == "edit":
                    path.write_bytes(job(i, args.shape, True))
                else:
                    path.unlink()
            phase = f"{action}-{rate}"
            actual, elapsed, peak = query()
            require(b"dbo.Job00000_0\tdbo.Bucket4\tconfirmed" in actual, "Stale edit")
            require((b"Missing procedure dbo.Job00001_0" in actual) == (action == "delete"),
                    "Stale delete")
            graph = snapshot(db)
            require(len(graph["files"]) == args.files - count * (action == "delete"),
                    "Stale file inventory")
            fresh = work / f"{phase}.sqlite3"
            new, total, high = query(path=fresh)
            rebuilt = snapshot(fresh)
            for name, values in graph.items():
                require(values == rebuilt[name], f"Difference in {phase} {name}")
            require(actual == new, "Trace output mismatch")
            for command in ("impact", "find"):
                require(query(command)[0] == query(command, fresh)[0], f"{command} output mismatch")
            record(phase, "trace", [elapsed], [peak], graph, "equal")
            record("rebuild-" + phase, "trace", [total], [high], rebuilt, "equal")
        if rate == 1 and args.part in ("all", "changes"):
            for i in edited + deleted:
                (root / f"J{i:05}.sql").write_bytes(job(i, args.shape))
            require(query()[0] == first and snapshot(db) == base, "Baseline restore failed")
    return len(results)


def compare_pair(args, work):
    """Compare trusted local builds on identical files and check saved evidence."""
    before = BINARY.with_name("dominomap-pre-name-index.exe")
    require(before.is_file() and before.resolve() == before, "Missing local pre-index build")
    root = work / "input"
    generate(root, args.files, args.shape)
    order = [("before", before), ("after", BINARY)]
    if args.part == "after-first":
        order.reverse()
    if args.part == "warm-pair":
        return compare_warm(args, order, root, work / "shared.sqlite3")
    outputs, measurements = [], []
    for version, binary in order:
        db = work / f"{version}.sqlite3"
        out, elapsed, peak = run(root, db, args.reader, "trace", binary)
        outputs.append(out)
        measurements.append(dict(reader=args.reader, shape=args.shape, files=args.files,
                                 version=version, ms=round(elapsed, 3),
                                 peak_mib=round(peak / 1048576, 3)))
    require(outputs[0] == outputs[1], "Trace differs between versions")
    require(snapshot(work / "before.sqlite3") == snapshot(work / "after.sqlite3"),
            "Evidence differs between versions")
    for result in measurements:
        print(json.dumps(result, separators=(",", ":")), flush=True)
    return len(measurements)


def compare_warm(args, order, root, db):
    # Unchanged calls skip graph construction. Alternate executables against
    # the same saved index to control for differences between measurement runs.
    run(root, db, args.reader, "trace")
    initial = snapshot(db)
    for command in TERMS:
        expected = None
        samples = {"before": [], "after": []}
        for i in range(WARMUPS + REPEATS):
            for version, binary in (reversed(order) if i % 2 else order):
                out, elapsed, peak = run(root, db, args.reader, command, binary)
                if expected is None:
                    expected = out
                require(out == expected, f"Warm {command} differs")
                if i >= WARMUPS:
                    samples[version].append((elapsed, peak))
        require(initial == snapshot(db), f"Warm {command} changed the graph")
        for version, trials in samples.items():
            times, peaks = zip(*trials)
            result = dict(reader=args.reader, shape=args.shape, files=args.files,
                          command=command, version=version, samples=len(times),
                          ms=round(statistics.median(times), 3),
                          peak_mib=round(max(peaks) / 1048576, 3), check="stable")
            print(json.dumps(result, separators=(",", ":")), flush=True)
    return 2 * len(TERMS)


def compare_refresh(args, work):
    before = BINARY.with_name("dominomap-pre-refresh.exe")
    require(before.is_file() and before.resolve() == before, "Missing local pre-refresh build")
    root = work / "input"
    generate(root, args.files, args.shape)
    baseline = work / "baseline.sqlite3"
    first, _, _ = run(root, baseline, args.reader, "trace", before)
    versions = [("before", before), ("after", BINARY)]
    records = 0

    def pairs(state, command, original, expected, rebuilt=None):
        nonlocal records
        shared = original if rebuilt is None else work / "incremental.sqlite3"
        for round_number in range(args.start_round, args.end_round):
            order = versions if round_number % 2 == 0 else versions[::-1]
            pair = []
            for version, binary in order:
                if rebuilt is not None:
                    shutil.copyfile(original, shared)
                out, elapsed, peak = run(root, shared, args.reader, command, binary)
                require(out == expected, f"{state} {command} differs for {version} in {round_number}")
                if rebuilt is not None:
                    require(snapshot(shared) == rebuilt,
                            f"{state} graph differs for {version} in {round_number}")
                pair.append(dict(reader=args.reader, shape=args.shape, files=args.files,
                                 state=state, command=command, round=round_number,
                                 warmup=round_number < WARMUPS, first=order[0][0], version=version,
                                 ms=round(elapsed, 3), peak_mib=round(peak / 1048576, 3),
                                 check="equal"))
            for result in pair:
                print(json.dumps(result, separators=(",", ":")), flush=True)
            records += len(pair)

    if args.part == "refresh-warm":
        initial = snapshot(baseline)
        commands = (args.command,) if args.command else TERMS
        for command in commands:
            expected = first if command == "trace" else run(root, baseline, args.reader, command, before)[0]
            pairs("warm", command, baseline, expected)
            require(snapshot(baseline) == initial, f"Warm {command} changed the graph")
        return records

    count = args.files // 100
    for i in range(0, 2 * count, 2):
        (root / f"J{i:05}.sql").write_bytes(job(i, args.shape, True))
    original = baseline
    for action in ("edit", "delete"):
        if action == "delete":
            for i in range(1, 2 * count, 2):
                (root / f"J{i:05}.sql").unlink()
        state = f"{action}-1"
        fresh = work / f"{state}.sqlite3"
        expected, _, _ = run(root, fresh, args.reader, "trace", before)
        require(b"dbo.Job00000_0\tdbo.Bucket4\tconfirmed" in expected, "Missing edited reference")
        require((b"Missing procedure dbo.Job00001_0" in expected) == (action == "delete"),
                "Incorrect removed reference")
        rebuilt = snapshot(fresh)
        require(len(rebuilt["files"]) == args.files - count * (action == "delete"),
                "Wrong input count for changed state")
        pairs(state, "trace", original, expected, rebuilt)
        # Start deletions from the indexed edited state to isolate that transition.
        original = fresh
    return records


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("reader", choices=("legacy", "tree-sitter"))
    parser.add_argument("files", type=int, choices=(100, 1000, 10000))
    parser.add_argument("--shape", choices=("standard", "wide", "dense", "nodes"), default="standard")
    parser.add_argument("--part", choices=("all", "warm", *TERMS, "changes", "change-1", "change-10",
                                          "before-first", "after-first", "warm-pair",
                                          "refresh-warm", "refresh-changes"),
                        default="all")
    parser.add_argument("--start-round", type=int, default=0, help="First paired refresh round")
    parser.add_argument("--end-round", type=int, default=WARMUPS + REPEATS,
                        help="Exclusive paired refresh round limit")
    parser.add_argument("--command", choices=TERMS, help="Measure one command in refresh-warm")
    args = parser.parse_args()
    if not 0 <= args.start_round < args.end_round <= WARMUPS + REPEATS:
        parser.error("Expected 0 <= start round < end round <= 16")
    if args.command and args.part != "refresh-warm":
        parser.error("--command requires --part refresh-warm")
    if args.part not in ("refresh-warm", "refresh-changes") and (
            args.start_round != 0 or args.end_round != WARMUPS + REPEATS):
        parser.error("Round bounds require a paired refresh measurement")
    target = REPO / "target"
    require(target.is_dir() and target.resolve() == target, "Expected local target directory")
    require(BINARY.is_file() and BINARY.resolve() == BINARY, "Build the release binary first")
    with tempfile.TemporaryDirectory(dir=target, prefix="dominomap-scale-") as directory:
        work = Path(directory)
        require(work.resolve().parent == target, "Unexpected scratch location")
        if args.part in ("before-first", "after-first", "warm-pair"):
            count = compare_pair(args, work)
        elif args.part in ("refresh-warm", "refresh-changes"):
            count = compare_refresh(args, work)
        else:
            count = measure(args, work)
    print(f"Completed {count} measurements", flush=True)


if __name__ == "__main__":
    main()
