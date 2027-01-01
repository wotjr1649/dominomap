"""Windows-only paired C# refresh benchmark with generated projects."""
import argparse
from contextlib import closing
import json
from pathlib import Path
import runpy
import shutil
import sqlite3
import tempfile

REPO = Path(__file__).resolve().parents[1]
SCALE = runpy.run_path(str(REPO / "tools/measure_scale.py"))
BINARY = SCALE["BINARY"]
BEFORE = BINARY.with_name("dominomap-pre-csharp-refresh.exe")
VERSIONS = [("before", BEFORE), ("after", BINARY)]
TERMS, require, snapshot = (SCALE[name] for name in ("TERMS", "require", "snapshot"))
WARMUPS, REPEATS = SCALE["WARMUPS"], SCALE["REPEATS"]
STATES = ("cs-edit", "cs-delete", "cs-edit-spread", "cs-delete-spread",
          "project-edit", "project-delete")
READER = "tree-sitter"


def run(root, db, command="trace", binary=BINARY):
    return SCALE["run"](root, db, READER, command, binary)


def write(root, name, source):
    (root / name).write_text(source, encoding="utf-8")


def app(root, both):
    west = '<ProjectReference Include="../West/Lib.csproj" />' if both else ""
    write(root, "App/App.csproj", f"""<Project Sdk="Microsoft.NET.Sdk">
  <ItemGroup>
    <ProjectReference Include="../East/Lib.csproj" />
    {west}
  </ItemGroup>
</Project>
""")


def worker(root, directory, number, changed=False):
    name = f"Worker{number}"
    step = f"{'After' if changed else 'Before'}{number}"
    write(root, f"{directory}/{name}.cs", f"""namespace StockLookup {{
    public class {name} {{
        public void Load{number}() {{ this.{step}(); }}
        private void Before{number}() {{}}
        private void After{number}() {{}}
    }}
}}
""")


def generate(root, files, both):
    root.mkdir()
    for directory in ("App", "East", "West"):
        (root / directory).mkdir()
    app(root, both)
    sdk = '<Project Sdk="Microsoft.NET.Sdk" />\n'
    for directory in ("East", "West"):
        write(root, f"{directory}/Lib.csproj", sdk)
        write(root, f"{directory}/Actions.cs", """namespace StockLookup {
    public class Actions { public void Probe(int id) {} }
}
""")
    write(root, "Anchor.sql", """CREATE TABLE dbo.Anchor(id int);
GO
CREATE PROCEDURE dbo.LookupStock AS SELECT id FROM dbo.Anchor;
""")
    count = files // 100
    # East holds all clustered worker edits. Every worker has a separate
    # surviving caller whose reference is invalidated when the worker goes.
    modules = [(count, "East")]
    remaining = files - 7 - 2 * count
    module_count = min(remaining // 3, max(count, (remaining + 40) // 41))
    remaining -= module_count
    capacity, remainder = divmod(remaining, module_count)
    for i in range(module_count):
        directory = f"Module{i:04}"
        (root / directory).mkdir()
        write(root, f"{directory}/Module.csproj", sdk)
        size = capacity + (i < remainder)
        modules.append((size // 2, directory))
        if size % 2:
            write(root, f"{directory}/Settings.cs", f"namespace Bench {{ class Settings{i} {{}} }}\n")

    changed, number = {}, 0
    for size, directory in modules:
        numbers = []
        for _ in range(size):
            number += 1
            numbers.append(number)
            worker(root, directory, number)
            write(root, f"{directory}/Caller{number}.cs", f"""namespace StockLookup {{
    public class Caller{number} {{
        private Worker{number} worker;
        public void Call{number}() {{ worker.Load{number}(); }}
    }}
}}
""")
        changed[directory] = numbers
    clustered = [("East", n) for n in changed["East"]]
    distributed = [(directory, numbers[0]) for directory, numbers in changed.items()
                   if directory != "East"][:count]
    require(len(clustered) == len(distributed) == count, "Wrong changed file count")
    east_probe, spread_probe = clustered[0][1], distributed[0][1]
    # Connect the distributed probe's project to the UI in every scenario.
    directory, _ = distributed[0]
    manifest = root / "App/App.csproj"
    text = manifest.read_text(encoding="utf-8")
    write(root, "App/App.csproj", text.replace(
        "  </ItemGroup>",
        f'    <ProjectReference Include="../{directory}/Module.csproj" />\n  </ItemGroup>'))
    source = SCALE["FIXTURE"].read_text(encoding="utf-8")
    source = source.replace("private readonly StockAdapter adapter;",
                            f"""private readonly StockAdapter adapter;
        private Actions actions;
        private Caller{east_probe} clustered;
        private Caller{spread_probe} distributed;""")
    source = source.replace("adapter.FillBy(rows);", f"""adapter.FillBy(rows);
            actions.Probe(5);
            clustered.Call{east_probe}();
            distributed.Call{spread_probe}();""")
    write(root, "App/StockLookup.cs", source)
    require(sum(path.is_file() for path in root.rglob("*")) == files, "Wrong generated file count")
    return clustered, distributed


def mutate(root, state, clustered, distributed):
    if state == "project-delete":
        (root / "East/Lib.csproj").unlink()
    elif state == "project-edit":
        path = root / "App/App.csproj"
        text = path.read_text(encoding="utf-8")
        write(root, "App/App.csproj", text.replace(
            "  </ItemGroup>", '    <ProjectReference Include="../West/Lib.csproj" />\n  </ItemGroup>'))
    else:
        for directory, number in distributed if state.endswith("-spread") else clustered:
            if state.startswith("cs-edit"):
                worker(root, directory, number, True)
            else:
                (root / f"{directory}/Worker{number}.cs").unlink()


def check_trace(out, state, clustered, distributed):
    trace = out.decode("utf-8")
    require("dbo.LookupStock\tdbo.Anchor\tconfirmed" in trace, "Lost stable SQL reference")
    if state.startswith("project-"):
        east = "[East/Lib.csproj] StockLookup.Actions.Probe\tinferred"
        west = "[West/Lib.csproj] StockLookup.Actions.Probe\t"
        if state == "project-edit":
            require(east in trace and west + "inferred" in trace, "Missing project ambiguity")
        else:
            require(east not in trace and west + "confirmed" in trace, "Stale project target")
    else:
        _, n = (distributed if state.endswith("-spread") else clustered)[0]
        if state.startswith("cs-edit"):
            require(f"StockLookup.Worker{n}.After{n}\tconfirmed" in trace
                    and f"StockLookup.Worker{n}.Before{n}\tconfirmed" not in trace,
                    "Missing edited C# reference")
        else:
            require(f"No matching definition for Worker{n}.Load{n}" in trace,
                    "Missing unresolved reference after C# deletion")


def cache(path):
    # The previous binary may not have this auxiliary table.
    with closing(sqlite3.connect(path.as_uri() + "?mode=ro", uri=True)) as connection:
        result = connection.execute(
            "SELECT 1 FROM sqlite_schema WHERE type='table' AND name='csharp_constructors'"
        ).fetchone()
        return (connection.execute("SELECT hash,names FROM csharp_constructors ORDER BY hash")
                .fetchall() if result else None)


def record(args, state, version, sample, timing, first):
    _, elapsed, peak = timing
    print(json.dumps(dict(reader=READER, files=args.files, state=state, command="trace",
                          version=version, round=sample, warmup=sample is not None and sample < WARMUPS,
                          ms=round(elapsed, 3), peak_mib=round(peak / 1048576, 3), first=first,
                          check="equal"), separators=(",", ":")), flush=True)


def measure(args, work, state):
    work.mkdir()
    root = work / "input"
    clustered, distributed = generate(root, args.files, state == "project-delete")
    baseline = {version: work / f"baseline-{version}.sqlite3" for version, _ in VERSIONS}
    initial = [(version, run(root, baseline[version], binary=binary))
               for version, binary in VERSIONS]
    require(initial[0][1][0] == initial[1][1][0], "Initial trace differs")
    require(snapshot(baseline["before"]) == snapshot(baseline["after"]), "Initial snapshots differ")
    if args.single and state == STATES[0]:
        for version, timing in initial:
            record(args, "initial", version, None, timing, "before")
    mutate(root, state, clustered, distributed)

    fresh = work / "fresh.sqlite3"
    rebuilt = run(root, fresh)
    check_trace(rebuilt[0], state, clustered, distributed)
    expected = snapshot(fresh)
    lost = 1 if state == "project-delete" else args.files // 100 if state.startswith("cs-delete") else 0
    require(len(expected["files"]) == args.files - lost, "Wrong file inventory")
    expected_cache = cache(fresh)
    require(expected_cache, "Missing constructor name cache in rebuilt database")
    other = {command: run(root, fresh, command)[0] for command in TERMS if command != "trace"}

    for sample in (None,) if args.single else range(args.start_round, args.end_round):
        order = VERSIONS if sample is None or sample % 2 == 0 else VERSIONS[::-1]
        timings = []
        for version, binary in order:
            db = work / "refresh.sqlite3"
            shutil.copyfile(baseline[version], db)
            timing = run(root, db, binary=binary)
            require(timing[0] == rebuilt[0], f"{version} {state}: trace differs from rebuild")
            require(snapshot(db) == expected, f"{version} {state}: snapshot differs from rebuild")
            if version == "after":
                require(cache(db) == expected_cache, f"{state}: C# constructor cache differs from rebuild")
            if sample is None or sample == args.start_round:
                for command, output in other.items():
                    require(run(root, db, command, binary)[0] == output,
                            f"{version} {state}: {command} differs from rebuild")
            timings.append((version, timing))
        for version, timing in timings:
            record(args, state, version, sample, timing, order[0][0])
        if sample is None:
            record(args, state, "fresh", sample, rebuilt, order[0][0])
    return 3 if args.single else 2 * (args.end_round - args.start_round)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("files", type=int, choices=(100, 1000, 10000))
    parser.add_argument("--state", choices=("sweep", *STATES), default="sweep")
    parser.add_argument("--single", action="store_true", help="Run one state of the scale sweep")
    parser.add_argument("--start-round", type=int, default=0)
    parser.add_argument("--end-round", type=int, default=WARMUPS + REPEATS)
    args = parser.parse_args()
    args.single = args.single or args.state == "sweep"
    if not 0 <= args.start_round < args.end_round <= WARMUPS + REPEATS:
        parser.error("Expected 0 <= start round < end round <= 16")
    target = REPO / "target"
    require(target.is_dir() and target.resolve() == target, "Expected local target directory")
    for _, binary in VERSIONS:
        require(binary.is_file() and binary.resolve() == binary, f"Missing local build {binary.name}")
    states = STATES if args.state == "sweep" else (args.state,)
    count = 2 if args.single and STATES[0] in states else 0
    for state in states:
        with tempfile.TemporaryDirectory(dir=target, prefix="dominomap-csharp-") as temp:
            directory = Path(temp)
            require(directory.resolve().parent == target, "Unexpected scratch location")
            count += measure(args, directory / state, state)
    print(f"Completed {count} measurements", flush=True)


if __name__ == "__main__":
    main()
