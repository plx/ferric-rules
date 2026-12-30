"""Contract tests for the shared cross-binding conformance corpus."""

from pathlib import Path

import pytest
from typer.testing import CliRunner

import ferric_tools.bindings_conformance as conformance
from ferric_tools._paths import repo_root
from ferric_tools.bindings_conformance import (
    REQUIRED_BINDINGS,
    REQUIRED_SEMANTICS,
    Case,
    Corpus,
    CorpusError,
    Deviation,
    _parse_adapter_output,
    compare_observations,
    load_corpus,
    parse_adapters,
    run_adapter,
    select_bindings,
)

ROOT = repo_root()
CORPUS = ROOT / "tests" / "bindings-conformance" / "corpus.json"
TRACKING_ISSUE = "https://github.com/plx/ferric-rules/issues/112"


def test_corpus_covers_every_binding_and_required_semantic() -> None:
    corpus = load_corpus(CORPUS)

    assert set(corpus.bindings) == set(REQUIRED_BINDINGS)
    assert {case.semantic for case in corpus.cases} >= set(REQUIRED_SEMANTICS)


def test_every_deviation_is_versioned_and_explained() -> None:
    corpus = load_corpus(CORPUS)

    for case in corpus.cases:
        for binding, deviation in case.deviations.items():
            assert binding in REQUIRED_BINDINGS
            assert deviation.rationale
            assert deviation.since
            assert deviation.tracking_issue.startswith(
                "https://github.com/plx/ferric-rules/issues/"
            )


def test_case_ids_are_unique_and_all_adapters_are_required() -> None:
    corpus = load_corpus(CORPUS)
    case_ids = [case.id for case in corpus.cases]

    assert len(case_ids) == len(set(case_ids))
    assert all(case.required_bindings == frozenset(REQUIRED_BINDINGS) for case in corpus.cases)


def test_configuration_isolation_uses_behavioral_observations() -> None:
    corpus = load_corpus(CORPUS)
    case = next(case for case in corpus.cases if case.id == "configuration.isolation")

    assert case.semantic == "configuration.isolation"
    assert case.required_bindings == frozenset(REQUIRED_BINDINGS)
    assert not case.deviations
    assert case.canonical["encoding_ascii_only"] == {
        "halt_reason": "action_error",
        "unicode": "rejected",
    }
    assert case.canonical["strategy_breadth_only"] == {
        "halt_reason": "action_error",
        "strategy_fired": 2,
        "unicode": "accepted",
    }
    assert case.canonical["depth_256_only"] == {
        "halt_reason": "action_error",
        "unicode": "accepted",
    }


def test_unknown_semantic_drift_fails() -> None:
    corpus = _single_case_corpus()

    failures, accepted = compare_observations(corpus, {"rust": {"probe": {"value": 2}}})

    assert failures == ['probe/rust: expected canonical {"value": 1}, got {"value": 2}']
    assert accepted == []


def test_exact_deviation_is_accepted_but_a_stale_deviation_fails() -> None:
    deviation = Deviation(
        expected={"value": 2},
        rationale="Known binding behavior.",
        since="1.0.0",
        tracking_issue=TRACKING_ISSUE,
    )
    corpus = _single_case_corpus(deviation)

    failures, accepted = compare_observations(corpus, {"rust": {"probe": {"value": 2}}})
    assert failures == []
    assert accepted == [f"probe/rust (1.0.0, {TRACKING_ISSUE})"]

    failures, accepted = compare_observations(corpus, {"rust": {"probe": {"value": 1}}})
    assert failures == ["probe/rust: now matches canonical; remove the stale deviation"]
    assert accepted == []


def test_adapter_protocol_rejects_missing_duplicate_and_unknown_cases() -> None:
    with pytest.raises(CorpusError, match="omitted cases"):
        _parse_adapter_output("rust", "", {"probe"})
    with pytest.raises(CorpusError, match="duplicate case"):
        _parse_adapter_output(
            "rust",
            "\n".join(
                [
                    '{"case":"probe","result":1}',
                    '{"case":"probe","result":1}',
                ]
            ),
            {"probe"},
        )
    with pytest.raises(CorpusError, match="unknown case"):
        _parse_adapter_output("rust", '{"case":"surprise","result":1}', {"probe"})


def test_only_swift_is_left_out_and_only_off_macos() -> None:
    corpus = load_corpus(CORPUS)

    selected, omitted = select_bindings(corpus, None, "linux")
    assert selected == ("rust", "c", "go", "node", "python")
    assert omitted == ("swift",)

    selected, omitted = select_bindings(corpus, None, "darwin")
    assert selected == tuple(REQUIRED_BINDINGS)
    assert omitted == ()


def test_explicit_binding_selection_is_validated() -> None:
    corpus = load_corpus(CORPUS)

    selected, omitted = select_bindings(corpus, ["swift", "rust"], "darwin")
    assert selected == ("rust", "swift")
    assert omitted == ("c", "go", "node", "python")
    with pytest.raises(CorpusError, match=r"unknown bindings \['ruby'\]"):
        select_bindings(corpus, ["rust", "ruby"], "linux")


def test_each_adapter_is_named_once(tmp_path: Path) -> None:
    assert parse_adapters(["c=bin/c"], tmp_path) == {"c": tmp_path / "bin/c"}
    for values in (["c"], ["c="], ["c=one", "c=two"]):
        with pytest.raises(CorpusError, match="--adapter needs one"):
            parse_adapters(values, tmp_path)


def test_a_binding_without_observations_fails_unless_it_is_omitted() -> None:
    corpus = _single_case_corpus()

    with pytest.raises(CorpusError, match=r"no observations for required bindings: \['rust'\]"):
        compare_observations(corpus, {})
    assert compare_observations(corpus, {}, ("rust",)) == ([], [])


def test_a_missing_adapter_fails(tmp_path: Path) -> None:
    case_ids = tmp_path / "case-ids.txt"
    case_ids.write_text("probe\n", encoding="utf-8")

    with pytest.raises(CorpusError, match="cannot start the c adapter"):
        run_adapter("c", tmp_path / "missing-adapter", case_ids, ROOT)


@pytest.mark.parametrize(
    ("platform", "arguments", "exit_code", "expected"),
    [
        ("linux", [], 0, "NOT RUN swift: builds on darwin only"),
        ("darwin", [], 1, "swift is not built"),
        ("darwin", ["--binding", "rust"], 0, "NOT RUN swift: not selected"),
        ("linux", ["--binding", "swift"], 1, "swift is not built"),
        ("linux", ["--binding", "ruby"], 1, "unknown bindings"),
    ],
)
def test_runner_reports_what_it_left_out(
    monkeypatch: pytest.MonkeyPatch,
    platform: str,
    arguments: list[str],
    exit_code: int,
    expected: str,
) -> None:
    corpus = load_corpus(CORPUS)

    def observe(binding: str, *_: object) -> dict[str, object]:
        if binding == "swift":
            raise CorpusError("swift is not built")
        return {
            case.id: case.deviations[binding].expected
            if binding in case.deviations
            else case.canonical
            for case in corpus.cases
        }

    monkeypatch.setattr(conformance.sys, "platform", platform)
    monkeypatch.setattr(conformance, "run_adapter", observe)

    adapters = [f"--adapter={binding}=unused" for binding in REQUIRED_BINDINGS]
    result = CliRunner().invoke(conformance.app, [*arguments, *adapters], env={"COLUMNS": "200"})

    assert result.exit_code == exit_code
    assert expected in result.stderr


def test_a_selected_binding_needs_an_adapter() -> None:
    result = CliRunner().invoke(conformance.app, ["--binding", "c"], env={"COLUMNS": "200"})

    assert result.exit_code == 1
    assert "no --adapter for selected bindings: ['c']" in result.stderr


def _single_case_corpus(deviation: Deviation | None = None) -> Corpus:
    return Corpus(
        schema_version=1,
        suite_version="1.0.0",
        bindings=("rust",),
        cases=(
            Case(
                id="probe",
                semantic="probe",
                canonical={"value": 1},
                deviations={"rust": deviation} if deviation is not None else {},
                required_bindings=frozenset({"rust"}),
            ),
        ),
    )
