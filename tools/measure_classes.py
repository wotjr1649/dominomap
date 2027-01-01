"""Compare class refresh builds on synthetic Windows projects."""
import argparse
from contextlib import closing
import json
from pathlib import Path
import runpy
import shutil
import sqlite3
import tempfile


REPO = Path(__file__).resolve().parents[1]
CSHARP = runpy.run_path(str(REPO / "tools/measure_csharp.py"))
SCALE = CSHARP["SCALE"]
BINARY = CSHARP["BINARY"]
BEFORE = BINARY.with_name("dominomap-pre-class-refresh.exe")
VERSIONS = [("before", BEFORE), ("after", BINARY)]
READER, TERMS, run, snapshot, require, write, worker = (
    CSHARP[name] for name in ("READER", "TERMS", "run", "snapshot", "require", "write", "worker")
)
WARMUPS, REPEATS = SCALE["WARMUPS"], SCALE["REPEATS"]
HUB_NAME = "StockLookup.SharedStock.RunShared"
HUB_GAP = "No matching definition for SharedStock.RunShared"


def project(root, name, references):
    items = "".join(f'    <ProjectReference Include="../{ref}/{ref}.csproj" />\n'
                    for ref in references)
    write(root, f"{name}/{name}.csproj", f"""<Project Sdk="Microsoft.NET.Sdk">
  <ItemGroup>
{items}  </ItemGroup>
</Project>
""")


def hub(root, changed=False):
    method = "RunChanged" if changed else "RunShared"
    write(root, "Core/SharedStock.cs",
          f"namespace StockLookup {{ public class SharedStock {{ public void {method}() {{}} }} }}\n")


def generate(root, files, shape):
    root.mkdir()
    app = root / "App"
    app.mkdir()
    module_count = max(3, files // 40)
    if shape == "single":
        modules = ["App"]
        project(root, "App", [])
        fixed = 3
    else:
        middle = [f"Module{i:04}" for i in range(module_count - 2)]
        modules = ["East", *middle, "West"]
        for directory in modules:
            (root / directory).mkdir()
        project(root, "App", [modules[0]])
        # Each module is reachable via the direct-reference chain. West is
        # already in it when the reference benchmark adds App's direct edge.
        for i, directory in enumerate(modules):
            refs = modules[i + 1:i + 2]
            project(root, directory, [*refs, "Core"] if shape == "hub" else refs)
        fixed = 3 + len(modules)
        if shape == "hub":
            (root / "Core").mkdir()
            project(root, "Core", [])
            hub(root)
            fixed += 2
        else:
            for directory in ("East", "West"):
                write(root, f"{directory}/Actions.cs",
                      "namespace StockLookup { public class Actions { public void Probe(int id) {} } }\n")
            fixed += 2

    write(root, "Anchor.sql", """CREATE TABLE dbo.Anchor(id int);
GO
CREATE PROCEDURE dbo.LookupStock AS SELECT id FROM dbo.Anchor;
""")
    pair_count, remainder = divmod(files - fixed, 2)
    if remainder:
        write(root, "App/Settings.cs", "namespace StockLookup { class Settings {} }\n")
    targets = []
    for number in range(1, pair_count + 1):
        i = (number - 1) % len(modules)
        caller = modules[i]
        target = modules[min(i + 1, len(modules) - 1)] if shape == "connected" else caller
        worker(root, target, number)
        fields = "private SharedStock shared;" if shape == "hub" else ""
        call = "shared.RunShared();" if shape == "hub" else ""
        write(root, f"{caller}/Caller{number}.cs", f"""namespace StockLookup {{
    public class Caller{number} {{
        private Worker{number} worker;
        {fields}
        public void Call{number}() {{ worker.Load{number}(); {call} }}
    }}
}}
""")
        targets.append((target, number))
    require(len(targets) >= files // 100, "Too few workers")
    require(sum(path.is_file() for path in root.rglob("*")) + 1 == files, "Wrong generated file count")
    source = SCALE["FIXTURE"].read_text(encoding="utf-8")
    actions = "private Actions actions;" if shape == "connected" else ""
    probe = "actions.Probe(5);" if shape == "connected" else ""
    source = source.replace("private readonly StockAdapter adapter;",
                            f"private readonly StockAdapter adapter;\n        private Caller1 probe;\n        {actions}")
    source = source.replace("adapter.FillBy(rows);", f"adapter.FillBy(rows);\n            probe.Call1();\n            {probe}")
    write(root, "App/StockLookup.cs", source)
    return targets, len(modules) + (shape != "single") + (shape == "hub")


def mutate(root, files, shape, state, targets):
    if state == "reference":
        project(root, "App", ["East", "West"])
        return
    count = files // 100
    if shape == "hub":
        if state == "edit":
            hub(root, True)
        else:
            (root / "Core/SharedStock.cs").unlink()
        count -= 1
    for directory, number in targets[:count]:
        if state == "edit":
            worker(root, directory, number, True)
        else:
            (root / f"{directory}/Worker{number}.cs").unlink()


def hub_links(graph):
    live = missing = 0
    for edge in graph["edges"]:
        if edge[5] and edge[5].endswith(HUB_NAME) and edge[11] == "confirmed":
            live += 1
        elif edge[4] is None and HUB_GAP in edge[10] and edge[11] == "unresolved":
            missing += 1
    return live, missing


def check_trace(output, files, shape, state, targets, before, after):
    trace = output.decode("utf-8")
    require("dbo.LookupStock\tdbo.Anchor\tconfirmed" in trace, "Lost SQL probe")
    if state == "reference":
        for directory in ("East", "West"):
            require(f"[{directory}/{directory}.csproj] StockLookup.Actions.Probe\tinferred" in trace,
                    "Missing project ambiguity")
        return 2
    count = files // 100
    affected = count
    if shape == "hub":
        pairs = len(targets)
        require(hub_links(before) == (pairs, 0) and hub_links(after) == (0, pairs),
                "Hub reference multiplicity changed incorrectly")
        require(HUB_GAP in trace, "Hub gap missing from trace")
        count -= 1
        affected = count + pairs
    if count:
        if state == "edit":
            require("StockLookup.Worker1.After1\tconfirmed" in trace
                    and "StockLookup.Worker1.Before1\tconfirmed" not in trace, "Worker edit missing")
        else:
            require("No matching definition for Worker1.Load1" in trace, "Worker deletion missing")
    return affected


def cache(path):
    with closing(sqlite3.connect(path.as_uri() + "?mode=ro", uri=True)) as connection:
        data = {}
        for table, column in (("csharp_constructors", "names"), ("csharp_classes", "links"),
                              ("csharp_signatures", "signatures")):
            present = connection.execute(
                "SELECT 1 FROM sqlite_schema WHERE type='table' AND name=?", [table]
            ).fetchone()
            if present:
                data[table] = connection.execute(
                    f"SELECT hash,{column} FROM {table} ORDER BY hash"
                ).fetchall()
        return data


def timed_run(root, db, binary=BINARY):
    return (*run(root, db, binary=binary), db.stat().st_size)


def record(args, state, version, sample, timing, first, inventory):
    _, elapsed, peak, db_bytes = timing
    print(json.dumps(dict(reader=READER, shape=args.shape, files=args.files, state=state,
                          command="trace", version=version, round=sample,
                          warmup=sample is not None and sample < WARMUPS,
                          ms=round(elapsed, 3), peak_mib=round(peak / 1048576, 3), db_bytes=db_bytes,
                          first=first, check="equal", **inventory), separators=(",", ":")), flush=True)


def measure_initial(args, work, root, projects):
    rounds = (None,) if args.single else range(args.start_round, args.end_round)
    for sample in rounds:
        order = VERSIONS if sample is None or sample % 2 == 0 else VERSIONS[::-1]
        with tempfile.TemporaryDirectory(dir=work, prefix="pair-") as pair:
            paths = {name: Path(pair) / f"{name}.sqlite3" for name, _ in order}
            timings = [(name, timed_run(root, paths[name], binary)) for name, binary in order]
            require(timings[0][1][0] == timings[1][1][0], "Initial trace differs")
            graph = snapshot(paths["before"])
            require(graph == snapshot(paths["after"]), "Initial snapshots differ")
            require(len(graph["files"]) == args.files, "Wrong initial inventory")
            inventory = dict(scanned=args.files, projects=projects, nodes=len(graph["nodes"]),
                             edges=len(graph["edges"]), affected_links=0)
            for name, timing in timings:
                record(args, "initial", name, sample, timing, order[0][0], inventory)
    return 2 * len(rounds)


def measure(args, work):
    root = work / "input"
    targets, projects = generate(root, args.files, args.shape)
    if args.state == "initial":
        return measure_initial(args, work, root, projects)
    baseline = {name: work / f"baseline-{name}.sqlite3" for name, _ in VERSIONS}
    initial = [(name, timed_run(root, baseline[name], binary)) for name, binary in VERSIONS]
    before = snapshot(baseline["before"])
    require(initial[0][1][0] == initial[1][1][0], "Initial trace differs")
    require(before == snapshot(baseline["after"]), "Initial snapshots differ")

    mutate(root, args.files, args.shape, args.state, targets)
    fresh = work / "fresh.sqlite3"
    rebuilt = timed_run(root, fresh)
    expected = snapshot(fresh)
    lost = args.files // 100 if args.state == "delete" else 0
    require(len(expected["files"]) == args.files - lost, "Wrong changed inventory")
    affected = check_trace(rebuilt[0], args.files, args.shape, args.state, targets, before, expected)
    inventory = dict(scanned=len(expected["files"]), projects=projects,
                     nodes=len(expected["nodes"]), edges=len(expected["edges"]), affected_links=affected)
    if args.single:
        original = dict(scanned=args.files, projects=projects, nodes=len(before["nodes"]),
                        edges=len(before["edges"]), affected_links=0)
        for name, time in initial:
            record(args, "initial", name, None, time, "before", original)
    del before
    expected_cache = cache(fresh)
    require(len(expected_cache) == 3 and all(expected_cache.values()),
            "Missing class, constructor, or signature summaries")
    other = {command: run(root, fresh, command)[0] for command in TERMS if command != "trace"}

    rounds = (None,) if args.single else range(args.start_round, args.end_round)
    for sample in rounds:
        order = VERSIONS if sample is None or sample % 2 == 0 else VERSIONS[::-1]
        timings = []
        for name, binary in order:
            db = work / "refresh.sqlite3"
            shutil.copyfile(baseline[name], db)
            timing = timed_run(root, db, binary)
            require(timing[0] == rebuilt[0], f"{name}: trace differs from rebuild")
            require(snapshot(db) == expected, f"{name}: graph differs from rebuild")
            if name == "after":
                require(cache(db) == expected_cache, "C# caches differ from rebuild")
            if sample is None or sample == args.start_round:
                for command, output in other.items():
                    require(run(root, db, command, binary)[0] == output,
                            f"{name}: {command} differs from rebuild")
            timings.append((name, timing))
        for name, timing in timings:
            record(args, args.state, name, sample, timing, order[0][0], inventory)
    record(args, args.state, "fresh", None, rebuilt, "fresh", inventory)
    return 5 if args.single else 2 * len(rounds) + 1


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("files", type=int, choices=(100, 1000, 10000))
    parser.add_argument("--shape", choices=("single", "connected", "hub"), required=True)
    parser.add_argument("--state", choices=("initial", "edit", "delete", "reference"), required=True)
    parser.add_argument("--single", action="store_true", help="One paired round and initial observations")
    parser.add_argument("--start-round", type=int, default=0)
    parser.add_argument("--end-round", type=int, default=WARMUPS + REPEATS)
    args = parser.parse_args()
    if args.state == "reference" and args.shape != "connected":
        parser.error("The reference state requires the connected shape")
    if not 0 <= args.start_round < args.end_round <= WARMUPS + REPEATS:
        parser.error("Expected 0 <= start round < end round <= 16")
    target = REPO / "target"
    require(target.is_dir() and target.resolve() == target, "Expected local target directory")
    for _, binary in VERSIONS:
        require(binary.is_file() and binary.resolve() == binary, f"Missing local build {binary.name}")
    with tempfile.TemporaryDirectory(dir=target, prefix="dominomap-classes-") as scratch:
        work = Path(scratch)
        require(work.resolve().parent == target, "Unexpected scratch location")
        count = measure(args, work)
    print(f"Completed {count} measurements", flush=True)


if __name__ == "__main__":
    main()
