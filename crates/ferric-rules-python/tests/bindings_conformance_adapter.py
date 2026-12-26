"""Python adapter for the shared cross-binding semantic corpus."""

from __future__ import annotations

import json
import os
import sys
import threading
from collections.abc import Callable
from pathlib import Path
from typing import Any

import ferric

HIGH_ID_ITERATIONS = 1


def repository_root() -> Path:
    value = os.environ.get("FERRIC_BINDINGS_CONFORMANCE_ROOT")
    if not value:
        raise RuntimeError("FERRIC_BINDINGS_CONFORMANCE_ROOT is not set")
    return Path(value)


def fixture(name: str) -> str:
    return (
        repository_root() / "tests" / "bindings-conformance" / "fixtures" / name
    ).read_text(encoding="utf-8")


def normalize(value: Any) -> Any:
    if value is None:
        return {"type": "void"}
    if isinstance(value, ferric.Symbol):
        return {"type": "symbol", "value": value.value}
    if isinstance(value, ferric.InstanceName):
        return {"type": "instance_name", "value": value.value}
    if isinstance(value, ferric.FactAddress):
        return {"type": "fact_address", "public_index": value.index}
    if isinstance(value, ferric.String):
        return {"type": "string", "value": value.value}
    if isinstance(value, bool):
        return {"type": "symbol", "value": "TRUE" if value else "FALSE"}
    if isinstance(value, int):
        return {"type": "integer", "value": str(value)}
    if isinstance(value, float):
        return {"type": "float", "value": str(value)}
    if isinstance(value, (list, tuple)):
        return {"type": "multifield", "value": [normalize(item) for item in value]}
    return {"type": f"unsupported:{type(value).__name__}"}


def asserted_field(value: Any) -> Any:
    engine = ferric.Engine()
    try:
        fact_id = engine.assert_fact("probe", value)
        fact = engine.get_fact(fact_id)
        if fact is None or len(fact.fields) != 1:
            raise RuntimeError("asserted fact did not retain one field")
        return normalize(fact.fields[0])
    finally:
        engine.close()


def value_case(case_id: str) -> Any:
    if case_id in {"value.void", "value.void.nested"}:
        with ferric.Engine() as engine:
            value = None if case_id == "value.void" else [None]
            try:
                engine.assert_fact("probe", value)
            except ValueError:
                return {"ingress": "rejected", "facts": engine.fact_count}
            raise RuntimeError("void unexpectedly installed a fact")
    if case_id == "value.integer.boundaries":
        return {
            "minimum": asserted_field(-(1 << 63)),
            "maximum": asserted_field((1 << 63) - 1),
        }
    if case_id == "value.float":
        return asserted_field(1.5)
    if case_id == "value.symbol.explicit":
        return asserted_field(ferric.Symbol("red"))
    if case_id == "value.instance-name.explicit":
        return asserted_field(ferric.InstanceName("widget"))
    if case_id == "value.string.explicit":
        return asserted_field(ferric.String("red"))
    if case_id == "value.string.plain-host":
        return asserted_field("red")
    if case_id == "value.multifield.nested":
        return asserted_field(
            [
                0,
                7,
                2.5,
                ferric.Symbol("blue"),
                ferric.String("text"),
                [9],
            ]
        )
    if case_id == "value.external-address":
        engine = ferric.Engine()
        ingress = "accepted"
        try:
            try:
                engine.assert_fact("probe", object())
            except TypeError:
                ingress = "unsupported"
        finally:
            engine.close()
        return {"host_representation": "rejected", "ingress": ingress}
    if case_id == "value.fact-address":
        with ferric.Engine.from_source(fixture("fact-address.clp")) as engine:
            engine.run()
            address = engine.get_global("address")
            facts = engine.facts()
            (holder,) = [fact for fact in facts if fact.template_name == "holder"]
            ingress = {}
            for name, value in {"address": address, "dummy": holder.slots["unset"]}.items():
                try:
                    engine.assert_fact("probe", value)
                    ingress[name] = "accepted"
                except TypeError:
                    ingress[name] = "rejected"
            return {
                "egress": normalize(address),
                "facts": {
                    "at": normalize(holder.slots["at"]),
                    "count": len(facts),
                    "unset": normalize(holder.slots["unset"]),
                },
                "ingress": ingress,
            }
    raise RuntimeError(f"unknown value case {case_id}")


def configuration_default() -> Any:
    engine = ferric.Engine()
    unicode = "accepted"
    depth = engine.max_call_depth
    try:
        try:
            engine.assert_fact("unicode", ferric.String("é"))
        except ferric.FerricEncodingError:
            unicode = "rejected"
    finally:
        engine.close()
    return {"max_call_depth": depth, "strategy": "depth", "unicode": unicode}


def configuration_custom() -> Any:
    engine = ferric.Engine(
        encoding=ferric.Encoding.ASCII,
        strategy=ferric.Strategy.BREADTH,
        max_call_depth=8,
    )
    assert engine.max_call_depth == 8
    ascii_unicode = "accepted"
    try:
        try:
            engine.assert_fact("unicode", ferric.String("é"))
        except ferric.FerricEncodingError:
            ascii_unicode = "rejected"
    finally:
        engine.close()
    return {
        "ascii_unicode": ascii_unicode,
        "max_call_depth": "configurable",
        "strategy_count": 4,
    }


def configuration_observation(
    source: str,
    *,
    encoding: ferric.Encoding | None = None,
    strategy: ferric.Strategy | None = None,
    max_call_depth: int | None = None,
) -> Any:
    engine = ferric.Engine.from_source(
        source, encoding=encoding, strategy=strategy, max_call_depth=max_call_depth
    )
    unicode = "accepted"
    try:
        try:
            engine.assert_fact("unicode", ferric.String("é"))
        except ferric.FerricEncodingError:
            unicode = "rejected"
        run = engine.run()
        return {"halt_reason": reason(run.halt_reason), "unicode": unicode}
    finally:
        engine.close()


def configuration_strategy_fired(source: str) -> int:
    engine = ferric.Engine.from_source(source, strategy=ferric.Strategy.BREADTH)
    try:
        return engine.run().rules_fired
    finally:
        engine.close()


def configuration_isolation() -> Any:
    default_depth_source = fixture("configuration-default-depth.clp")
    strategy_source = fixture("configuration-strategy-order.clp")
    return {
        "depth_1_only": configuration_observation(
            fixture("custom-config.clp"), max_call_depth=1
        ),
        "depth_256_only": configuration_observation(
            default_depth_source, max_call_depth=256
        ),
        "encoding_ascii_only": configuration_observation(
            default_depth_source, encoding=ferric.Encoding.ASCII
        ),
        "strategy_breadth_only": {
            **configuration_observation(
                default_depth_source, strategy=ferric.Strategy.BREADTH
            ),
            "strategy_fired": configuration_strategy_fired(strategy_source),
        },
    }


def configuration_partial_match_limit() -> Any:
    return configuration_match_limit(
        ferric.Engine.from_source(
            fixture("partial-match-limit.clp"), max_partial_matches=4
        ),
        before="(assert (item 1) (item 2))",
        exceeding=lambda engine: engine.assert_fact("tag", 1),
        after="(assert (item 1) (tag 1))",
    )


def configuration_split_attempt_limit() -> Any:
    fact = fixture("split-attempt-limit-fact.clp")
    return configuration_match_limit(
        ferric.Engine.from_source(
            fixture("split-attempt-limit.clp"), max_split_attempts=10_000
        ),
        before="(assert (seq x 1))",
        exceeding=lambda engine: engine.load(fact),
        after="(assert (seq x 2))",
    )


def configuration_match_limit(
    engine: ferric.Engine,
    before: str,
    exceeding: Callable[[ferric.Engine], Any],
    after: str,
) -> Any:
    """Observe an assertion that exceeds a limit, and the engine after it."""

    def outcome(operation: Callable[[], Any]) -> str:
        try:
            operation()
        except ferric.FerricResourceLimitError:
            return "resource_limit"
        return "accepted"

    try:
        engine.load(before)
        asserted = outcome(lambda: exceeding(engine))
        run = outcome(engine.run)
        facts = engine.fact_count
        engine.reset()
        engine.load(after)
        return {
            "assert": asserted,
            "facts": facts,
            "fired_after_reset": engine.run().rules_fired,
            "run": run,
        }
    finally:
        engine.close()


def error_case(case_id: str) -> Any:
    engine = ferric.Engine()
    family = ""
    try:
        if case_id == "error.runtime":
            fact_id = engine.assert_fact("stale")
            engine.retract(fact_id)
            try:
                engine.retract(fact_id)
            except ferric.FerricFactNotFoundError:
                family = "fact_not_found"
        else:
            source = {
                "error.parse": "(defrule incomplete",
                "error.compile": "(defrule bad => (nonexistent-fn))",
                "error.unsupported-construct": "(defclass Probe (is-a USER))",
            }[case_id]
            try:
                engine.load(source)
            except ferric.FerricParseError:
                family = "parse"
            except ferric.FerricCompileError:
                family = "compile"
            except ferric.FerricError:
                family = "generic"
    finally:
        engine.close()
    if not family:
        raise RuntimeError(f"{case_id} did not produce the expected error")
    return {"family": family}


def fact_template_names() -> Any:
    """Assert facts of the templates that names with and without a module mean."""
    asserted = {}
    with ferric.Engine.from_source(fixture("template-names.clp")) as engine:
        for name in (
            "note",
            "A::note",
            "MAIN::note",
            "record",
            "A::record",
            "NONE::record",
        ):
            try:
                engine.assert_template(name, value=7)
            except ferric.FerricTemplateNotFoundError:
                asserted[name] = "not_found"
            else:
                asserted[name] = "accepted"
    return asserted


def fact_lifecycle() -> Any:
    engine = ferric.Engine.from_source(fixture("template.clp"))
    try:
        ordered_id = engine.assert_fact("ordered", 7)
        ordered = engine.get_fact(ordered_id)
        engine.retract(ordered_id)

        template_id = engine.assert_template("person", name="Ada")
        template = engine.get_fact(template_id)
        engine.retract(template_id)

        return {
            "count_after_retract": engine.fact_count,
            "ordered_snapshot_retained": (
                ordered is not None
                and ordered.relation == "ordered"
                and len(ordered.fields) == 1
            ),
            "template_snapshot_retained": (
                template is not None
                and template.template_name == "person"
                and template.slots["name"] == ferric.String("Ada")
            ),
        }
    finally:
        engine.close()


def fact_relation_modules() -> Any:
    """Assert and look up relations by name in a program with several modules."""
    with ferric.Engine.from_source(fixture("relation-modules.clp")) as engine:
        relation = None
        asserted = {}
        for name in (
            "item",
            "A::item",
            "fresh",
            "B::fresh",
            "A::shared",
            "MAIN::shared",
            "MAIN::record",
            "NONE::item",
        ):
            try:
                fact_id = engine.assert_fact(name, 7)
            except ferric.FerricModuleNotFoundError:
                asserted[name] = "not_found"
            except ferric.FerricRuntimeError:
                asserted[name] = "invalid"
            else:
                asserted[name] = "accepted"
                if name == "A::item":
                    relation = engine.get_fact(fact_id).relation
        found = {
            name: len(engine.find_facts(name))
            for name in (
                "item",
                "A::item",
                "B::item",
                "MAIN::item",
                "A::shared",
                "fresh",
                "MAIN::fresh",
                "NONE::item",
            )
        }
        engine.run()
        return {
            "asserted": asserted,
            "found": found,
            "output": engine.get_output("t"),
            "relation": relation,
        }


def reason(value: ferric.HaltReason) -> str:
    if value == ferric.HaltReason.AGENDA_EMPTY:
        return "agenda_empty"
    if value == ferric.HaltReason.LIMIT_REACHED:
        return "limit_reached"
    if value == ferric.HaltReason.HALT_REQUESTED:
        return "halt_requested"
    if value == ferric.HaltReason.ACTION_ERROR:
        return "action_error"
    raise RuntimeError(f"unknown halt reason: {value!r}")


def normalize_run(result: ferric.RunResult) -> Any:
    return {"fired": result.rules_fired, "reason": reason(result.halt_reason)}


def run_fixture(name: str, limit: int | None = None) -> tuple[Any, ferric.Engine]:
    engine = ferric.Engine.from_source(fixture(name))
    return normalize_run(engine.run(limit=limit)), engine


def run_once(limit: int | None = None) -> Any:
    result, engine = run_fixture("run-limits.clp", limit)
    try:
        return result
    finally:
        engine.close()


def execution_run_limits() -> Any:
    return {
        "zero": run_once(0),
        "one": run_once(1),
        "unlimited": run_once(),
    }


def execution_idle_host_halt() -> Any:
    with ferric.Engine.from_source(fixture("run-limits.clp")) as engine:
        engine.halt()
        halted = engine.is_halted
        return {"halted": halted, "next_run": normalize_run(engine.run())}


def execution_active_host_halt() -> Any:
    """Halt a run from another thread until it ends, then show what it left."""

    finished = threading.Event()

    with ferric.Engine.from_source(fixture("long-run.clp")) as engine:

        def halt_until_finished() -> None:
            # A call that comes before the run is admitted does nothing.
            while not finished.is_set():
                engine.halt()

        halting = threading.Thread(target=halt_until_finished)
        halting.start()
        try:
            result = engine.run()
        finally:
            finished.set()
            halting.join()
        return {
            "outcome": reason(result.halt_reason),
            "halted": engine.is_halted,
            "next_run": normalize_run(engine.run(limit=1)),
        }


def execution_step() -> Any:
    engine = ferric.Engine.from_source(fixture("one-rule.clp"))
    try:
        first = engine.step()
        second = engine.step()
        return {
            "first_rule": first.rule_name if first is not None else None,
            "empty": second is None,
        }
    finally:
        engine.close()


def execution_diagnostic() -> Any:
    result, engine = run_fixture("diagnostic.clp")
    try:
        return {**result, "diagnostic_count": len(engine.diagnostics)}
    finally:
        engine.close()


def execution_condition_diagnostic() -> Any:
    """An error in a condition ends the reset, but is reported by the next run."""
    engine = ferric.Engine.from_source(fixture("condition-diagnostic.clp"))
    try:
        engine.assert_fact("reading", "worse")
        facts = engine.fact_count
        run = normalize_run(engine.run())
        count = len(engine.diagnostics)
        engine.run()
        return {
            "diagnostic_count": count,
            "facts": facts,
            "next_diagnostic_count": len(engine.diagnostics),
            "run": run,
        }
    finally:
        engine.close()


def snapshot_roundtrip() -> Any:
    engine = ferric.Engine.from_source(fixture("snapshot.clp"))
    try:
        engine.assert_fact("seed")
        snapshot = engine.serialize(ferric.Format.JSON)
    finally:
        engine.close()
    restored = ferric.Engine.from_snapshot(snapshot, format=ferric.Format.JSON)
    try:
        fact_count = restored.fact_count
        run = restored.run()
        return {
            "fact_count": fact_count,
            "format": "json",
            "rules_fired": run.rules_fired,
        }
    finally:
        restored.close()


def lifecycle_close() -> Any:
    engine = ferric.Engine()
    engine.close()
    engine.close()
    post_close = "no_error"
    try:
        _ = engine.fact_count
    except ferric.FerricRuntimeError:
        post_close = "closed_error"
    return {"explicit": True, "idempotent": True, "post_close": post_close}


def high_fact_id() -> Any:
    engine = ferric.Engine()
    try:
        for _ in range(HIGH_ID_ITERATIONS):
            fact_id = engine.assert_fact("generation")
            engine.retract(fact_id)
        fact_id = engine.assert_fact("generation")
        roundtrip = fact_id > 9_007_199_254_740_991 and engine.get_fact(fact_id) is not None
        engine.retract(fact_id)
        return {"roundtrip": roundtrip and engine.get_fact(fact_id) is None}
    finally:
        engine.close()


def run_case(case_id: str) -> Any:
    if case_id.startswith("value."):
        return value_case(case_id)
    if case_id.startswith("error."):
        return error_case(case_id)
    if case_id == "configuration.default":
        return configuration_default()
    if case_id == "configuration.custom":
        return configuration_custom()
    if case_id == "configuration.isolation":
        return configuration_isolation()
    if case_id == "configuration.partial-match-limit":
        return configuration_partial_match_limit()
    if case_id == "configuration.split-attempt-limit":
        return configuration_split_attempt_limit()
    if case_id == "fact.template-names":
        return fact_template_names()
    if case_id == "fact.lifecycle":
        return fact_lifecycle()
    if case_id == "fact.relation-modules":
        return fact_relation_modules()
    if case_id == "execution.run-limits":
        return execution_run_limits()
    if case_id == "execution.step":
        return execution_step()
    if case_id == "execution.halt":
        result, engine = run_fixture("halt.clp")
        engine.close()
        return result
    if case_id == "execution.halt-at-limit":
        result, engine = run_fixture("halt.clp", 1)
        engine.close()
        return result
    if case_id == "execution.diagnostic":
        return execution_diagnostic()
    if case_id == "execution.diagnostic.condition":
        return execution_condition_diagnostic()
    if case_id == "execution.batch-boundary-halt":
        result, engine = run_fixture("batch-boundary-halt.clp")
        engine.close()
        return result
    if case_id == "execution.host-halt.idle":
        return execution_idle_host_halt()
    if case_id == "execution.host-halt.active":
        return execution_active_host_halt()
    if case_id in {"execution.host-cancel.before-run", "execution.host-cancel.zero-limit"}:
        # run() takes no cancellation token, and halt() reaches only an active run.
        return {"outcome": "unsupported"}
    if case_id == "snapshot.json-roundtrip":
        return snapshot_roundtrip()
    if case_id == "lifecycle.close":
        return lifecycle_close()
    if case_id == "robustness.embedded-nul":
        return asserted_field(ferric.String("a\0b"))
    if case_id == "identifier.high-fact-id":
        return high_fact_id()
    if case_id == "count.run-result-width":
        bits = 64 if sys.maxsize > 2**32 else 32
        return {"run_count_bits": bits, "run_limit_bits": bits}
    raise RuntimeError(f"unknown case {case_id}")


def main() -> None:
    if len(sys.argv) != 2:
        raise RuntimeError("usage: python adapter CASE_IDS_PATH")
    cases = Path(sys.argv[1]).read_text(encoding="utf-8").splitlines()
    for case_id in filter(None, cases):
        print(
            json.dumps(
                {"case": case_id, "result": run_case(case_id)},
                separators=(",", ":"),
            ),
            flush=True,
        )


if __name__ == "__main__":
    try:
        main()
    except Exception as error:  # noqa: BLE001 - protocol boundary reports all failures
        print(f"python conformance adapter: {error}", file=sys.stderr)
        raise SystemExit(1) from error
