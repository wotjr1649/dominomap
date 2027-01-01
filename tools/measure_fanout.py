"""Compare high-fan-out C# refresh builds on synthetic Windows projects."""
import argparse
from pathlib import Path
import runpy
import shutil
import tempfile


REPO = Path(__file__).resolve().parents[1]
METHODS = runpy.run_path(str(REPO / "tools/measure_methods.py"))
CLASSES = METHODS["CLASSES"]
TERMS, run, snapshot, require, write, record, timed_run, cache, pairs = (
    METHODS[name] for name in
    ("TERMS", "run", "snapshot", "require", "write", "record", "timed_run", "cache", "pairs")
)
AFTER = METHODS["AFTER"]
VERSIONS = [("before", AFTER.with_name("dominomap-pre-fanout.exe")), ("after", AFTER)]
WARMUPS, REPEATS = METHODS["WARMUPS"], METHODS["REPEATS"]
STATES = {
    "fanout": ("initial", "rename", "method-delete", "signature"),
    "overload": ("initial", "redirect"),
    "hub": ("initial", "edit", "delete"),
}
HUB = "StockLookup.SharedStock.RunShared"
STABLE = "StockLookup.SharedStock.RunStable"


def shared_stock(root, shape, state="initial"):
    declaration = {
        "rename": "    public void RunRenamed(int id) {}",
        "method-delete": "",
        "signature": "    public void RunShared(bool id) {}",
        "redirect": "    public void RunShared(bool id) {}",
    }.get(state, "    public void RunShared(int id) {}")
    overload = "    public void RunShared(long id) {}" if shape == "overload" else ""
    # Fill the deleted declaration's line so sibling sites do not move.
    write(root, "Core/SharedStock.cs", "\n".join([
        "namespace StockLookup {", "public class SharedStock {", declaration, overload,
        "    public void RunStable() {}", "}", "}", "",
    ]))


def fixture(root, files, shape):
    targets, projects = METHODS["fixture"](root, files, "hub")
    if shape != "hub":
        shared_stock(root, shape)
        for directory, number in targets:
            name = f"{directory}/Caller{number}.cs"
            source = (root / name).read_text(encoding="utf-8")
            require(source.count("shared.RunShared();") == 1, "Missing caller in the base fixture")
            write(root, name, source.replace("shared.RunShared();",
                                            "shared.RunShared(42); shared.RunStable();"))
        if files == 10000:
            require(len(targets) == 4872, "Expected 4872 high-fan-out callers")
    return targets, projects


def ends_at(edge, name):
    return edge[5] is not None and edge[5].split("] ", 1)[-1] == name and edge[11] == "confirmed"


def check_fanout(args, output, targets, before, after):
    trace = output.decode("utf-8")
    require("dbo.LookupStock\tdbo.Anchor\tconfirmed" in trace, "Lost stable SQL probe")
    require(f"{STABLE}\tconfirmed" in trace and "Worker1.Load1\tconfirmed" in trace,
            "Lost stable C# probes")
    require(dict(before["files"]).keys() == dict(after["files"]).keys(), "Source inventory changed")
    new_hashes = dict(after["files"])
    require([path for path, digest in before["files"] if digest != new_hashes[path]]
            == ["Core/SharedStock.cs"], "Expected exactly one changed source file")
    initial = HUB + "(int)" if args.shape == "overload" else HUB
    incoming = [edge for edge in before["edges"] if ends_at(edge, initial)]
    expected = {f"{directory}/Caller{number}.cs" for directory, number in targets}
    require(len(incoming) == len(expected) and {edge[2] for edge in incoming} == expected,
            "Incorrect baseline caller population")
    if args.state == "redirect":
        final = HUB + "(long)"
        changed = [edge for edge in after["edges"] if ends_at(edge, final)]
        require(f"{final}\tconfirmed" in trace, "Overload did not resolve to long")
    else:
        gap = ("No compatible method signature" if args.state == "signature"
               else "No matching definition for SharedStock.RunShared")
        changed = [edge for edge in after["edges"] if edge[2] in expected and edge[4] is None
                   and edge[11] == "unresolved" and gap in edge[10]]
        require(gap in trace, "Missing unresolved reference in trace")
    def sites(edges):
        return sorted((edge[:4], edge[8:10]) for edge in edges)

    require(sites(incoming) == sites(changed), "The changed caller sites differ")
    old_edges, new_edges = set(incoming), set(changed)
    untouched = [edge for edge in before["edges"] if edge not in old_edges]
    require(untouched == [edge for edge in after["edges"] if edge not in new_edges],
            "An unrelated edge changed")
    stable = [edge for edge in untouched if ends_at(edge, STABLE)]
    require(len(stable) == len(expected) and {edge[2] for edge in stable} == expected,
            "Incorrect stable sibling caller population")
    return len(changed), len(changed), len(stable)


def order_for(sample):
    return VERSIONS if sample is None or sample % 2 == 0 else VERSIONS[::-1]


def inventory(args, graph, targets, projects, affected=0, changed=0, stable=0):
    return dict(scanned=len(graph["files"]), nodes=len(graph["nodes"]), edges=len(graph["edges"]),
                projects=projects, scenario=f"{args.shape}/{args.state}", affected_links=affected,
                target_callers=len(targets), changed_callers=changed, stable_callers=stable,
                hub_methods={"hub": 1, "fanout": 2, "overload": 3}[args.shape])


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

    if args.shape == "hub":
        CLASSES["mutate"](root, args.files, args.shape, args.state, targets)
    else:
        shared_stock(root, args.shape, args.state)
    fresh = work / "fresh.sqlite3"
    rebuilt = timed_run(root, fresh)
    expected = snapshot(fresh)
    lost = args.files // 100 if args.state == "delete" else 0
    require(len(expected["files"]) == args.files - lost, "Wrong changed inventory")
    if args.shape == "hub":
        affected = CLASSES["check_trace"](rebuilt[0], args.files, args.shape, args.state, targets,
                                          before, expected)
        changed, stable = len(targets), 0
    else:
        affected, changed, stable = check_fanout(args, rebuilt[0], targets, before, expected)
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
    with tempfile.TemporaryDirectory(dir=target, prefix="dominomap-fanout-") as scratch:
        work = Path(scratch)
        require(work.resolve().parent == target, "Unexpected scratch location")
        count = measure(args, work)
    print(f"Completed {count} measurements", flush=True)


if __name__ == "__main__":
    main()
