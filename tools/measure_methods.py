"""Compare C# method refresh builds on synthetic Windows projects."""
import argparse
from contextlib import closing
from pathlib import Path
import runpy
import shutil
import sqlite3
import tempfile


REPO = Path(__file__).resolve().parents[1]
CLASSES = runpy.run_path(str(REPO / "tools/measure_classes.py"))
TERMS, run, snapshot, require, write, generate, project, record, timed_run = (
    CLASSES[name] for name in
    ("TERMS", "run", "snapshot", "require", "write", "generate", "project", "record", "timed_run")
)
AFTER = CLASSES["BINARY"]
VERSIONS = [("before", AFTER.with_name("dominomap-pre-method-refresh.exe")), ("after", AFTER)]
WARMUPS, REPEATS = CLASSES["WARMUPS"], CLASSES["REPEATS"]
METHOD_COUNT = 64
STATES = {
    "single": ("initial", "edit", "delete"),
    "connected": ("initial", "edit", "delete", "reference"),
    "hub": ("initial", "edit", "delete", "body"),
    "split": ("initial", "body", "rename", "signature", "method-delete"),
}


def hub(root, shape, state="initial"):
    if shape == "split":
        methods = [f"    public void RunHub{i:03}(int id) {{ {'' if i else 'this.BeforeHub();'} }}"
                   for i in range(METHOD_COUNT)]
        methods[0] = {
            "body": "    public void RunHub000(int id) { this.AfterHub(); }",
            "rename": "    public void RunHubRenamed(int id) { this.BeforeHub(); }",
            "signature": "    public void RunHub000(bool id) { this.BeforeHub(); }",
            "method-delete": "",
        }.get(state, methods[0])
    else:
        step = "AfterHub" if state == "body" else "BeforeHub"
        methods = [f"    public void RunShared() {{ this.{step}(); }}"]
    # Keep the declaration locations of every sibling, including the helpers.
    lines = ["namespace StockLookup {", "public class SharedStock {", *methods,
             "    private void BeforeHub() {}", "    private void AfterHub() {}", "}", "}"]
    write(root, "Core/SharedStock.cs", "\n".join(lines) + "\n")


def fixture(root, files, shape):
    targets, projects = generate(root, files, "hub" if shape == "split" else shape)
    if shape == "split":
        hub(root, shape)
        for directory, number in targets:
            caller = f"{directory}/Caller{number}.cs"
            path = root / caller
            source = path.read_text(encoding="utf-8")
            require(source.count("shared.RunShared()") == 1, "Expected one hub call per caller")
            write(root, caller, source.replace("shared.RunShared()",
                                               f"shared.RunHub{(number - 1) % METHOD_COUNT:03}(42)"))
        other, _ = targets[1]
        project(root, "App", ["East", other] if other != "East" else ["East"])
        ui = "App/StockLookup.cs"
        source = (root / ui).read_text(encoding="utf-8")
        require("private Caller1 probe;" in source and "probe.Call1();" in source,
                "Expected a typed probe in the C# fixture")
        write(root, ui, source.replace("private Caller1 probe;",
                                       "private Caller1 probe;\n        private Caller2 sibling;")
              .replace("probe.Call1();", "probe.Call1();\n            sibling.Call2();"))
    elif shape == "hub":
        hub(root, shape)
    return targets, projects


def method_name(shape):
    return "RunHub000" if shape == "split" else "RunShared"


def count_calls(targets, shape):
    if shape == "split":
        return sum((number - 1) % METHOD_COUNT == 0 for _, number in targets)
    return len(targets) if shape == "hub" else 0


def is_edge(edge, method):
    return (edge[5] is not None and edge[5].endswith(f"StockLookup.SharedStock.{method}")
            and edge[11] == "confirmed")


def check_methods(args, output, targets, before, after):
    name = method_name(args.shape)
    trace = output.decode("utf-8")
    require("dbo.LookupStock\tdbo.Anchor\tconfirmed" in trace, "Lost stable SQL probe")
    live_before = [edge for edge in before["edges"] if is_edge(edge, name)]
    live_after = [edge for edge in after["edges"] if is_edge(edge, name)]
    require(len(live_before) == count_calls(targets, args.shape), "Wrong method fan-out")
    if args.shape == "split":
        def siblings(graph):
            return [edge for edge in graph["edges"] if edge[5]
                    and edge[5].rsplit(".", 1)[-1].startswith("RunHub")
                    and edge[5].rsplit(".", 1)[-1][6:].isdigit()
                    and not is_edge(edge, name)]

        stable = siblings(before)
        require(len(stable) == len(targets) - len(live_before) and stable == siblings(after),
                "Sibling confirmed edges or declaration sites changed")
        require("StockLookup.SharedStock.RunHub001\tconfirmed" in trace, "Lost stable method probe")
    else:
        stable = []
    if args.state == "body":
        require(live_before == live_after, "Body edit changed an incoming call")
        require(f"StockLookup.SharedStock.{name}\tconfirmed" in trace
                and "StockLookup.SharedStock.AfterHub\tconfirmed" in trace
                and "StockLookup.SharedStock.BeforeHub\tconfirmed" not in trace,
                "Hub body probe did not change")
        return 1, 0, len(stable) + len(live_after)

    gap = ("No compatible method signature" if args.state == "signature"
           else f"No matching definition for SharedStock.{name}")
    callers = {edge[1] for edge in live_before}
    unresolved = [edge for edge in after["edges"] if edge[1] in callers and edge[4] is None
                  and gap in edge[10] and edge[11] == "unresolved"]
    require(not live_after and len(unresolved) == len(live_before) and gap in trace
            and {edge[1] for edge in unresolved} == callers, "Wrong set of invalidated callers")
    return len(unresolved), len(unresolved), len(stable)


def cache(path):
    summaries = CLASSES["cache"](path)
    with closing(sqlite3.connect(path.as_uri() + "?mode=ro", uri=True)) as connection:
        summaries["csharp_method_calls"] = connection.execute(
            "SELECT hash,calls FROM csharp_method_calls ORDER BY hash"
        ).fetchall()
    require(len(summaries) == 4 and all(summaries.values()), "Missing method or class summaries")
    return summaries


def pairs(args):
    return (None,) if args.single else range(args.start_round, args.end_round)


def order_for(sample):
    return VERSIONS if sample is None or sample % 2 == 0 else VERSIONS[::-1]


def inventory(args, graph, targets, projects, affected=0, changed=0, stable=0):
    return dict(scanned=len(graph["files"]), nodes=len(graph["nodes"]), edges=len(graph["edges"]),
                projects=projects, scenario=f"{args.shape}/{args.state}", affected_links=affected,
                target_callers=count_calls(targets, args.shape), changed_callers=changed,
                stable_callers=stable,
                hub_methods=METHOD_COUNT if args.shape == "split" else int(args.shape == "hub"))


def initial(args, work, root, targets, projects):
    for sample in pairs(args):
        order = order_for(sample)
        with tempfile.TemporaryDirectory(dir=work, prefix="pair-") as temp:
            paths = {name: Path(temp) / f"{name}.sqlite3" for name, _ in order}
            timings = [(name, timed_run(root, paths[name], binary)) for name, binary in order]
            graph = snapshot(paths["before"])
            require(len(graph["files"]) == args.files and graph == snapshot(paths["after"]),
                    "Initial graph differs between versions")
            require(timings[0][1][0] == timings[1][1][0], "Initial trace differs")
            stats = inventory(args, graph, targets, projects)
            for name, timing in timings:
                record(args, "initial", name, sample, timing, order[0][0], stats)
    return 2 * len(pairs(args))


def measure(args, work):
    root = work / "input"
    targets, projects = fixture(root, args.files, args.shape)
    if args.state == "initial":
        return initial(args, work, root, targets, projects)
    baseline = {name: work / f"baseline-{name}.sqlite3" for name, _ in VERSIONS}
    original = [(name, timed_run(root, baseline[name], binary)) for name, binary in VERSIONS]
    before = snapshot(baseline["before"])
    require(before == snapshot(baseline["after"]) and original[0][1][0] == original[1][1][0],
            "Baseline differs between builds")

    method_edit = args.shape == "split" or args.state == "body"
    if method_edit:
        hub(root, args.shape, args.state)
    else:
        CLASSES["mutate"](root, args.files, args.shape, args.state, targets)
    fresh = work / "fresh.sqlite3"
    rebuilt = timed_run(root, fresh)
    expected = snapshot(fresh)
    lost = args.files // 100 if args.state == "delete" else 0
    require(len(expected["files"]) == args.files - lost, "Wrong changed inventory")
    if method_edit:
        affected, changed, stable = check_methods(args, rebuilt[0], targets, before, expected)
    else:
        affected = CLASSES["check_trace"](rebuilt[0], args.files, args.shape, args.state, targets,
                                          before, expected)
        changed, stable = (len(targets), 0) if args.shape == "hub" else (0, 0)
    if args.single:
        stats = inventory(args, before, targets, projects)
        for name, timing in original:
            record(args, "initial", name, None, timing, "before", stats)
    del before
    stats = inventory(args, expected, targets, projects, affected, changed, stable)
    expected_cache = cache(fresh)
    other = {command: run(root, fresh, command)[0] for command in TERMS if command != "trace"}
    for sample in pairs(args):
        order = order_for(sample)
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
            record(args, args.state, name, sample, timing, order[0][0], stats)
    record(args, args.state, "fresh", None, rebuilt, "fresh", stats)
    return 5 if args.single else 2 * len(pairs(args)) + 1


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("files", type=int, choices=(100, 1000, 10000))
    parser.add_argument("--shape", choices=STATES, required=True)
    parser.add_argument("--state", choices=sorted(set().union(*STATES.values())), required=True)
    parser.add_argument("--single", action="store_true")
    parser.add_argument("--start-round", type=int, default=0)
    parser.add_argument("--end-round", type=int, default=WARMUPS + REPEATS)
    args = parser.parse_args()
    if args.state not in STATES[args.shape]:
        parser.error(f"{args.shape} supports {', '.join(STATES[args.shape])}")
    if not 0 <= args.start_round < args.end_round <= WARMUPS + REPEATS:
        parser.error("Expected 0 <= start round < end round <= 16")
    target = REPO / "target"
    require(target.is_dir() and target.resolve() == target, "Expected local target directory")
    for _, binary in VERSIONS:
        require(binary.is_file() and binary.resolve() == binary, f"Missing local build {binary.name}")
    with tempfile.TemporaryDirectory(dir=target, prefix="dominomap-methods-") as scratch:
        work = Path(scratch)
        require(work.resolve().parent == target, "Unexpected scratch location")
        count = measure(args, work)
    print(f"Completed {count} measurements", flush=True)


if __name__ == "__main__":
    main()
