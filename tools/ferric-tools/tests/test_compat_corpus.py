"""Guard against vacuous, partial, and noisy CLIPS reference captures."""

import subprocess
from pathlib import Path
from types import SimpleNamespace

import pytest

from ferric_tools.compat import corpus
from ferric_tools.compat.corpus import (
    ReferenceFailure,
    batch_source,
    extract_load_error,
    extract_output,
    extract_runs,
    run_reference,
)
from ferric_tools.compat.reference import DockerRuntime


def test_preserves_exact_output_including_significant_whitespace():
    assert (
        extract_output("Defining defrule: go +j\nBEGIN\n a  b\n\nEND\n", "", "BEGIN", "END")
        == " a  b\n\n"
    )


@pytest.mark.parametrize("stdout", ["", "BEGIN\nx\n", "END\n", "BEGIN\nBEGIN\nx\nEND\n"])
def test_requires_complete_unique_frame(stdout):
    with pytest.raises(ReferenceFailure):
        extract_output(stdout, "", "BEGIN", "END")


def test_rejects_clips_diagnostics_even_on_successful_process_exit():
    with pytest.raises(ReferenceFailure, match="stderr"):
        extract_output("BEGIN\nEND\n", "[ARGACCES5] wrong type", "BEGIN", "END")
    with pytest.raises(ReferenceFailure, match="diagnostic"):
        extract_output("[PRNTUTIL2] syntax\nBEGIN\nEND\n", "", "BEGIN", "END")
    with pytest.raises(ReferenceFailure, match="runtime diagnostic"):
        extract_output("BEGIN\n[PRNTUTIL7] divide by zero\nEND\n", "", "BEGIN", "END")


def test_scanner_notices_are_output_not_protocol_failures():
    notice = "[SCANNER1] WARNING: Over or underflow of long long integer.\n"
    assert extract_output(f"BEGIN\n{notice}x\nEND\n", "", "BEGIN", "END") == notice + "x\n"
    with pytest.raises(ReferenceFailure, match="runtime diagnostic"):
        extract_output("BEGIN\n[SCANNER1] other\nEND\n", "", "BEGIN", "END")


def test_source_integer_overflow_notice_is_allowed_only_before_output_frame():
    notice = "[SCANNER1] WARNING: Over or underflow of long long integer.\n"
    assert extract_output(f"{notice}{notice}BEGIN\nclamped\nEND\n", "", "BEGIN", "END") == (
        "clamped\n"
    )
    assert extract_output(f"{notice}BEGIN\n{notice}clamped\nEND\n", "", "BEGIN", "END") == (
        notice + "clamped\n"
    )
    with pytest.raises(ReferenceFailure, match="load/protocol diagnostic"):
        extract_output(f"BEGIN\nclamped\nEND\n{notice}", "", "BEGIN", "END")


@pytest.mark.parametrize(
    "notice",
    [
        "[SCANNER1] other\n",
        "[SCANNER1] WARNING: Over or underflow of long long integer. extra\n",
        "\n[SCANNER1] Encountered End-Of-File while scanning a string\n",
    ],
)
def test_other_source_scanner_notices_remain_protocol_failures(notice):
    with pytest.raises(ReferenceFailure, match="load/protocol diagnostic"):
        extract_output(f"{notice}BEGIN\nvalue\nEND\n", "", "BEGIN", "END")


@pytest.mark.parametrize(
    "redefinition",
    [
        "Redefining deffunction: APP::value",
        "Redefining defglobal: value",
        "Redefining deftemplate: value",
        "Redefining defgeneric: value",
        "Redefining defrule: value",
        "Redefining defrule: APP::value =j+j",
        "Method #12 redefined.",
    ],
)
def test_construct_redefinition_warnings_are_allowed_only_during_load(redefinition):
    warning = f"[CSTRCPSR1] WARNING: {redefinition}\n"
    assert extract_output(f"{warning}BEGIN\nnew\nEND\n", "", "BEGIN", "END") == "new\n"
    with pytest.raises(ReferenceFailure, match="load/protocol diagnostic"):
        extract_output(f"BEGIN\nnew\nEND\n{warning}", "", "BEGIN", "END")
    with pytest.raises(ReferenceFailure, match="runtime diagnostic"):
        extract_output(f"BEGIN\n{warning}new\nEND\n", "", "BEGIN", "END")


@pytest.mark.parametrize(
    "warning",
    [
        "[CSTRCPSR1] WARNING: Redefining deftemplate: value extra\n",
        "[CSTRCPSR1] WARNING: Redefining defrule: value =j+j extra\n",
        "[CSTRCPSR1] WARNING: Redefining defglobal: value extra\n",
        "[CSTRCPSR1] WARNING: Redefining deffacts: value\n",
        "[CSTRCPSR1] WARNING: Redefining deffunction: value extra\n",
        "prefix [CSTRCPSR1] WARNING: Redefining deffunction: value\n",
        "[CSTRCPSR1] WARNING: Redefining deffunction: \n",
        "[CSTRCPSR1] WARNING: Method #value redefined.\n",
        "[CSTRCPSR1] WARNING: Method #1 redefined. extra\n",
    ],
)
def test_other_redefinition_warning_shapes_remain_protocol_failures(warning):
    with pytest.raises(ReferenceFailure, match="load/protocol diagnostic"):
        extract_output(f"{warning}BEGIN\nvalue\nEND\n", "", "BEGIN", "END")


def test_literal_bracket_text_inside_output_is_not_a_diagnostic():
    assert extract_output("BEGIN\n[USER123]\nEND\n", "", "BEGIN", "END") == "[USER123]\n"


def test_run_error_cases_require_a_runtime_diagnostic():
    output = "BEGIN\nfirst\n[PRCCODE4] Execution halted.\nEND\n"
    assert (
        extract_output(output, "", "BEGIN", "END", "run") == "first\n[PRCCODE4] Execution halted.\n"
    )
    with pytest.raises(ReferenceFailure, match="expected a CLIPS runtime diagnostic"):
        extract_output("BEGIN\nfirst\nEND\n", "", "BEGIN", "END", "run")
    # Each run step is its own command line: CLIPS drops the rest of a line.
    source = batch_source("tests/clips_compat/corpus/a.clp", "BEGIN", "END", 1, "run")
    assert "(run 1000)\n" in source
    assert all(line.count("(") - line.count(")") == 0 for line in source.splitlines())


def test_load_error_cases_capture_the_rejection_diagnostic():
    source = batch_source("tests/clips_compat/corpus/a.clp", "BEGIN", "END", 1, "load")
    assert '(load* "tests/clips_compat/corpus/a.clp")' in source
    assert "(run" not in source
    diagnostic = "[PRNTUTIL1] Unable to find deftemplate ghost.\n"
    assert extract_load_error(f"BEGIN\n{diagnostic}END\n", "", "BEGIN", "END") == diagnostic
    with pytest.raises(ReferenceFailure, match="loaded a program"):
        extract_load_error("BEGIN\nBEGIN_ACCEPTED\nEND\n", "", "BEGIN", "END")
    with pytest.raises(ReferenceFailure, match="without a diagnostic"):
        extract_load_error("BEGIN\nEND\n", "", "BEGIN", "END")


def test_batch_checks_load_and_bounds_each_reset_run():
    source = batch_source("tests/clips_compat/corpus/facts/one.clp", "BEGIN", "END", 2)
    assert source.startswith('(if (load "tests/clips_compat/corpus/facts/one.clp") then')
    assert source.count("(reset)") == 2
    assert source.count("(watch statistics) (run 1000) (unwatch statistics)") == 2
    for index in range(2):
        assert f'"BEGIN_RUN_{index}"' in source
        assert f'"END_RUN_{index}"' in source
    assert source.endswith("(exit)\n")


def test_commands_run_one_by_one_after_the_runs_or_the_load():
    commands = ["(defrule r =>)", "(printout t (/ 1 0) crlf)"]
    path = "tests/clips_compat/corpus/a.clp"
    source = batch_source(path, "BEGIN", "END", 1, commands=commands)
    assert source.splitlines()[-8:] == [
        '(printout t "BEGIN_COMMAND_0" crlf)',
        commands[0],
        '(printout t "END_COMMAND_0" crlf)',
        '(printout t "BEGIN_COMMAND_1" crlf)',
        commands[1],
        '(printout t "END_COMMAND_1" crlf)',
        '(printout t "END" crlf)',
        "(exit)",
    ]
    assert source.index('"END_RUN_0"') < source.index('"BEGIN_COMMAND_0"')
    assert all(line.count("(") - line.count(")") == 0 for line in source.splitlines())
    only_commands = batch_source(path, "BEGIN", "END", 0, commands=commands)
    assert "(reset)" not in only_commands and "(run" not in only_commands


@pytest.mark.parametrize(
    "resets,error,commands,message",
    [
        (0, None, [], "resets"),
        (4, None, ["(facts)"], "resets"),
        (1, "load", ["(facts)"], "no commands"),
        (1, None, ["(facts)\n(exit)"], "one parenthesized line"),
        (1, None, ["facts"], "one parenthesized line"),
        (1, None, [""], "one parenthesized line"),
        (1, None, [7], "one parenthesized line"),
    ],
)
def test_rejects_commands_outside_the_contract(resets, error, commands, message):
    with pytest.raises(ReferenceFailure, match=message):
        batch_source("a.clp", "BEGIN", "END", resets, error, commands)


@pytest.mark.parametrize("commands", [[], "(facts)", {"a": 1}])
def test_rejects_malformed_command_lists_without_starting_reference(tmp_path, commands):
    with pytest.raises(ReferenceFailure, match="nonempty list"):
        run_reference(tmp_path, {"path": "a.clp", "commands": commands}, "unused", 1)


def framed_command(output, index=0):
    return f"BEGIN_COMMAND_{index}\n{output}END_COMMAND_{index}\n"


def test_command_output_follows_the_runs_unchanged():
    output = framed_run("run\n") + framed_command("no newline") + framed_command("\n x\n", 1)
    assert extract_runs(output, "BEGIN", "END", 1, 2) == "run\nno newline\n x\n"
    assert extract_runs(framed_command(""), "BEGIN", "END", 0, 1) == ""


@pytest.mark.parametrize(
    "output",
    [
        "",
        "BEGIN_COMMAND_0\nexpected\n",
        "unexpected\n" + framed_command("expected\n"),
        framed_command("expected\n") + "unexpected\n",
        framed_command("expected\n") + framed_command("duplicate\n"),
        framed_command("expected\n", 1),
    ],
)
def test_rejects_missing_or_malformed_command_frames(output):
    with pytest.raises(ReferenceFailure):
        extract_runs(output, "BEGIN", "END", 0, 1)


@pytest.mark.parametrize("path", ['bad"path.clp', "../outside.clp", "x/(exit).clp"])
def test_rejects_path_injection(path):
    with pytest.raises(ReferenceFailure):
        batch_source(path, "BEGIN", "END", 1)


def framed_run(output, count=1, index=0, runtime=""):
    return (
        f"BEGIN_RUN_{index}\n{output}{count} rules fired{runtime}\n"
        "1 mean number of facts (2 maximum).\n"
        "1 mean number of instances (1 maximum).\n"
        "1 mean number of activations (2 maximum).\n"
        f"END_RUN_{index}\n"
    )


def test_statistics_preserve_output_and_handle_multiple_reset_runs():
    output = framed_run(" a  b\n\n", count=999) + framed_run("second\n", index=1)
    assert extract_runs(output, "BEGIN", "END", 2) == " a  b\n\nsecond\n"


def test_statistics_accept_timing_suffix_and_zero_firings():
    output = framed_run("", count=0, runtime="        Run time is 0.01 seconds.")
    assert extract_runs(output, "BEGIN", "END", 1) == ""


@pytest.mark.parametrize("count", [1000, 1001])
def test_reference_cannot_bless_a_truncated_output_prefix(count):
    with pytest.raises(ReferenceFailure, match="firing limit"):
        extract_runs(framed_run("expected prefix\n", count=count), "BEGIN", "END", 1)


@pytest.mark.parametrize(
    "output",
    [
        "BEGIN_RUN_0\nexpected\nEND_RUN_0\n",
        framed_run("missing newline"),
        framed_run("expected\n") + "unexpected\n",
        framed_run("expected\n") + framed_run("duplicate\n"),
        framed_run("expected\n", index=1),
    ],
)
def test_rejects_missing_or_malformed_statistics_protocol(output):
    with pytest.raises(ReferenceFailure):
        extract_runs(output, "BEGIN", "END", 1)


def test_rejects_input_replay_without_starting_reference(tmp_path):
    input_path = tmp_path / "tests/clips_compat/corpus/io/read.in"
    input_path.parent.mkdir(parents=True)
    input_path.write_text("hello\n")
    with pytest.raises(ReferenceFailure, match="exactly one reset"):
        run_reference(tmp_path, {"path": "io/read.clp", "resets": 2}, "unused", 1)


@pytest.mark.parametrize("strategy", ["depth", "random", "LEX", "lex) (exit", 2, True])
def test_rejects_unknown_strategy_without_starting_reference(tmp_path, monkeypatch, strategy):
    def unexpected_run(*args, **kwargs):
        pytest.fail("invalid strategy must not start a reference process")

    monkeypatch.setattr(corpus.subprocess, "run", unexpected_run)
    with pytest.raises(ReferenceFailure, match="unknown strategy"):
        run_reference(tmp_path, {"path": "facts/basic.clp", "strategy": strategy}, "unused", 1)


@pytest.mark.parametrize("strategy", [None, "breadth", "lex", "mea"])
def test_reference_container_is_isolated_and_selects_strategy_before_load(
    tmp_path, monkeypatch, strategy
):
    token = "a" * 32
    monkeypatch.setattr(corpus.uuid, "uuid4", lambda: SimpleNamespace(hex=token))
    commands = []
    batch_modes = []

    def run(command, **kwargs):
        commands.append(command)
        batch = tmp_path / Path(command[-1])
        batch_modes.append(batch.stat().st_mode & 0o777)
        source = batch.read_text()
        if strategy is None:
            assert source.startswith('(if (load "')
            assert "set-strategy" not in source
        else:
            assert source.startswith(f'(set-strategy {strategy})\n(if (load "')
        begin = f"CORPUS_BEGIN_{token}"
        end = f"CORPUS_END_{token}"
        framed = framed_run("", index=0).replace("BEGIN", begin).replace("END", end)
        stdout = f"{begin}\n{framed}{end}\n"
        return subprocess.CompletedProcess(command, 0, stdout=stdout.encode(), stderr=b"")

    monkeypatch.setattr(corpus.subprocess, "run", run)

    case = {"path": "facts/basic.clp", "strategy": strategy}
    assert run_reference(tmp_path, case, DockerRuntime("clips-image"), 1) == ""
    command = commands[0]
    assert command[:4] == ["docker", "run", "--rm", "-i"]
    assert command[command.index("--network") : command.index("--network") + 2] == [
        "--network",
        "none",
    ]
    assert "--read-only" in command
    assert command[command.index("--cap-drop") : command.index("--cap-drop") + 2] == [
        "--cap-drop",
        "ALL",
    ]
    assert command[command.index("--security-opt") : command.index("--security-opt") + 2] == [
        "--security-opt",
        "no-new-privileges",
    ]
    assert command[command.index("-v") + 1].endswith(":/workspace:ro")
    assert batch_modes == [0o444]


def test_recoverable_fact_notices_require_explicit_success_case_and_stay_in_oracle():
    output = (
        "prefix:[PRNTUTIL1] Unable to find fact f-9.\nFALSE\n"
        "[ARGACCES5] Function fact-slot-value expected argument #1 "
        "to be of type fact-address or fact-index\n"
        "[ARGACCES5] Function retract expected argument #2 "
        "to be of type fact-address, fact-index, or the symbol *\n"
        "[ARGACCES5] Function fact-index expected argument #1 to be of type fact-address\n"
        "-1\ncontinued\n"
    )
    assert (
        extract_output(f"BEGIN\n{output}END\n", "", "BEGIN", "END", recoverable_fact_notices=True)
        == output
    )
    with pytest.raises(ReferenceFailure, match="runtime diagnostic"):
        extract_output(f"BEGIN\n{output}END\n", "", "BEGIN", "END")
    with pytest.raises(ReferenceFailure, match="expected a recoverable"):
        extract_output("BEGIN\nclean\nEND\n", "", "BEGIN", "END", recoverable_fact_notices=True)


@pytest.mark.parametrize(
    "unexpected",
    [
        "[PRNTUTIL1] Unable to find fact f-9. extra\n",
        "[ARGACCES5] Function + expected argument #1 to be of type integer or float\n",
        "[ARGACCES5] Function fact-slot-value expected argument #2 to be of type symbol\n",
        "[ARGACCES5] Function fact-index expected argument #1 to be of type fact-address or "
        "fact-index\n",
        "[ARGACCES5] Function fact-index expected argument #2 to be of type fact-address\n",
        "[PRCCODE4] Execution halted.\n",
    ],
)
def test_recoverable_fact_notice_flag_does_not_hide_fatal_or_changed_diagnostics(unexpected):
    notice = "[PRNTUTIL1] Unable to find fact f-9.\n"
    with pytest.raises(ReferenceFailure, match="runtime diagnostic"):
        extract_output(
            f"BEGIN\n{notice}{unexpected}END\n",
            "",
            "BEGIN",
            "END",
            recoverable_fact_notices=True,
        )


def test_fact_notice_allowance_does_not_extend_outside_program_frame():
    notice = "[PRNTUTIL1] Unable to find fact f-9.\n"
    for stdout in (f"{notice}BEGIN\n{notice}END\n", f"BEGIN\n{notice}END\n{notice}"):
        with pytest.raises(ReferenceFailure, match="load/protocol diagnostic"):
            extract_output(stdout, "", "BEGIN", "END", recoverable_fact_notices=True)


def test_fact_notice_matching_preserves_literal_near_matches():
    output = (
        "[PRNTUTIL1] Unable to find fact f-nine.\n"
        "prefix [PRNTUTIL1] Unable to find fact f-9. extra\n"
    )
    assert corpus.FACT_NOTICE.sub("", output) == output


@pytest.mark.parametrize("value,error", [("true", None), (True, "load"), (True, "run")])
def test_fact_notice_flag_requires_success_and_boolean(tmp_path, value, error):
    with pytest.raises(ReferenceFailure, match="requires a successful run"):
        run_reference(
            tmp_path,
            {"path": "facts/a.clp", "recoverable_fact_notices": value, "error": error},
            "unused",
            1,
        )


def test_control_notices_require_explicit_success_case_and_stay_in_oracle():
    output = (
        "clear:[[CONSTRCT1] Some constructs are still in use. Clear cannot continue.\n]\n"
        "focus:[[PRNTUTIL1] Unable to find defmodule MISSING.\nFALSE]\ncontinued\n"
    )
    assert (
        extract_output(
            f"BEGIN\n{output}END\n", "", "BEGIN", "END", recoverable_control_notices=True
        )
        == output
    )
    with pytest.raises(ReferenceFailure, match="runtime diagnostic"):
        extract_output(f"BEGIN\n{output}END\n", "", "BEGIN", "END")
    with pytest.raises(ReferenceFailure, match="expected a recoverable"):
        extract_output("BEGIN\nclean\nEND\n", "", "BEGIN", "END", recoverable_control_notices=True)


@pytest.mark.parametrize(
    "unexpected",
    [
        "[CONSTRCT1] Some constructs are still in use. Clear cannot continue. extra\n",
        "[PRNTUTIL1] Unable to find defmodule MISSING. extra\n",
        "[PRNTUTIL1] Unable to find deftemplate MISSING.\n",
        "[ARGACCES5] Function focus expected argument #1 to be of type symbol\n",
        "[PRCCODE4] Execution halted.\n",
    ],
)
def test_control_notice_flag_keeps_other_diagnostics_visible(unexpected):
    notice = "[CONSTRCT1] Some constructs are still in use. Clear cannot continue.\n"
    with pytest.raises(ReferenceFailure, match="runtime diagnostic"):
        extract_output(
            f"BEGIN\n{notice}{unexpected}END\n",
            "",
            "BEGIN",
            "END",
            recoverable_control_notices=True,
        )
    assert corpus.CONTROL_NOTICE.sub("", unexpected) == unexpected


def test_control_notice_flag_does_not_allow_load_or_protocol_diagnostics():
    notice = "[CONSTRCT1] Some constructs are still in use. Clear cannot continue.\n"
    for stdout in (f"{notice}BEGIN\n{notice}END\n", f"BEGIN\n{notice}END\n{notice}"):
        with pytest.raises(ReferenceFailure, match="load/protocol diagnostic"):
            extract_output(stdout, "", "BEGIN", "END", recoverable_control_notices=True)


@pytest.mark.parametrize("value,error", [("true", None), (True, "load"), (True, "run")])
def test_control_notice_flag_requires_success_and_boolean(tmp_path, value, error):
    with pytest.raises(ReferenceFailure, match="requires a successful run"):
        run_reference(
            tmp_path,
            {"path": "facts/a.clp", "recoverable_control_notices": value, "error": error},
            "unused",
            1,
        )


@pytest.mark.parametrize("notice", [corpus.RANDOM_NOTICE, corpus.RANDOM_ARITY_NOTICE])
def test_random_notice_requires_opt_in_and_remains_in_captured_output(notice):
    output = f"value:{notice}71876166;continued\n"
    assert (
        extract_output(f"BEGIN\n{output}END\n", "", "BEGIN", "END", recoverable_random_notices=True)
        == output
    )
    with pytest.raises(ReferenceFailure, match="runtime diagnostic"):
        extract_output(f"BEGIN\n{output}END\n", "", "BEGIN", "END")
    with pytest.raises(ReferenceFailure, match="expected a recoverable"):
        extract_output("BEGIN\nclean\nEND\n", "", "BEGIN", "END", recoverable_random_notices=True)


@pytest.mark.parametrize(
    "unexpected",
    [
        corpus.RANDOM_NOTICE.rstrip("\n") + " extra\n",
        corpus.RANDOM_ARITY_NOTICE.rstrip("\n") + " extra\n",
        "[MISCFUN3] different notice\n",
        "[ARGACCES5] Function random expected argument #1 to be of type integer\n",
        "[PRCCODE4] Execution halted.\n",
    ],
)
def test_random_notice_allowance_does_not_mask_fatal_or_changed_messages(unexpected):
    with pytest.raises(ReferenceFailure, match="runtime diagnostic"):
        extract_output(
            f"BEGIN\n{corpus.RANDOM_NOTICE}{unexpected}END\n",
            "",
            "BEGIN",
            "END",
            recoverable_random_notices=True,
        )
    assert unexpected.replace(corpus.RANDOM_NOTICE, "") == unexpected


def test_random_notice_allowance_is_confined_to_execution_frame():
    notice = corpus.RANDOM_NOTICE
    for stdout in (f"{notice}BEGIN\n{notice}END\n", f"BEGIN\n{notice}END\n{notice}"):
        with pytest.raises(ReferenceFailure, match="load/protocol diagnostic"):
            extract_output(stdout, "", "BEGIN", "END", recoverable_random_notices=True)


@pytest.mark.parametrize("value,error", [("true", None), (True, "load"), (True, "run")])
def test_random_notice_flag_requires_success_and_boolean(tmp_path, value, error):
    with pytest.raises(ReferenceFailure, match="requires a successful run"):
        run_reference(
            tmp_path,
            {"path": "stdlib/a.clp", "recoverable_random_notices": value, "error": error},
            "unused",
            1,
        )


BUILD_NOTICE = (
    "\n[CSTRCPSR4] Cannot redefine deftemplate p while it is in use.\n"
    "\nERROR:\n(deftemplate MAIN::p\n"
)


CONFLICT_NOTICE = (
    "\n[CSTRCPSR3] Cannot define deftemplate p because of an import/export conflict.\n"
    "\nERROR:\n(deftemplate MAIN::p\n"
)


@pytest.mark.parametrize(
    "notice",
    [
        BUILD_NOTICE,
        BUILD_NOTICE.replace("deftemplate", "deffacts"),
        BUILD_NOTICE.replace("deftemplate MAIN::p", "defmodule p").replace(
            "deftemplate", "defmodule"
        ),
        CONFLICT_NOTICE,
        CONFLICT_NOTICE.replace("deftemplate", "deffunction"),
        CONFLICT_NOTICE.replace("deftemplate", "defgeneric"),
        CONFLICT_NOTICE.replace("deftemplate MAIN::p", "defglobal MAIN ?*p* ").replace(
            "deftemplate", "defglobal"
        ),
    ],
)
def test_build_notice_requires_opt_in_and_remains_in_captured_output(notice):
    output = f"before{notice}<Fact-1>\n"
    assert (
        extract_output(f"BEGIN\n{output}END\n", "", "BEGIN", "END", recoverable_build_notices=True)
        == output
    )
    with pytest.raises(ReferenceFailure, match="runtime diagnostic"):
        extract_output(f"BEGIN\n{output}END\n", "", "BEGIN", "END")
    with pytest.raises(ReferenceFailure, match="expected a recoverable"):
        extract_output("BEGIN\nclean\nEND\n", "", "BEGIN", "END", recoverable_build_notices=True)


@pytest.mark.parametrize(
    "unexpected",
    [
        BUILD_NOTICE.replace("MAIN::p", "MAIN::q"),
        BUILD_NOTICE.replace("ERROR:\n", ""),
        BUILD_NOTICE.replace("deftemplate p", "defrule p"),
        BUILD_NOTICE.replace("deftemplate p", "deffacts p"),
        BUILD_NOTICE.replace("deftemplate", "defrule"),
        "\n[CSTRCPSR4] Cannot redefine deftemplate p while it is in use.\n",
        BUILD_NOTICE.replace("deftemplate", "defmodule"),
        CONFLICT_NOTICE.replace("MAIN::p", "MAIN::q"),
        CONFLICT_NOTICE.replace("deftemplate", "deffacts"),
        CONFLICT_NOTICE.replace("deftemplate p", "deffunction p"),
        CONFLICT_NOTICE.replace("deftemplate p", "implied deftemplate p"),
        "[PRCCODE4] Execution halted.\n",
    ],
)
def test_build_notice_allowance_does_not_mask_changed_messages(unexpected):
    with pytest.raises(ReferenceFailure, match="runtime diagnostic"):
        extract_output(
            f"BEGIN\n{BUILD_NOTICE}{unexpected}END\n",
            "",
            "BEGIN",
            "END",
            recoverable_build_notices=True,
        )


def test_build_notice_allowance_is_confined_to_execution_frame():
    for stdout in (
        f"{BUILD_NOTICE}BEGIN\n{BUILD_NOTICE}END\n",
        f"BEGIN\n{BUILD_NOTICE}END\n{BUILD_NOTICE}",
    ):
        with pytest.raises(ReferenceFailure, match="load/protocol diagnostic"):
            extract_output(stdout, "", "BEGIN", "END", recoverable_build_notices=True)


@pytest.mark.parametrize("value,error", [("true", None), (True, "load"), (True, "run")])
def test_build_notice_flag_requires_success_and_boolean(tmp_path, value, error):
    with pytest.raises(ReferenceFailure, match="requires a successful run"):
        run_reference(
            tmp_path,
            {"path": "stdlib/a.clp", "recoverable_build_notices": value, "error": error},
            "unused",
            1,
        )


INTROSPECTION_NOTICES = (
    "[PRNTUTIL1] Unable to find deftemplate missing.\n"
    "[ARGACCES5] Function deftemplate-slot-types expected argument #1 to be of type "
    "deftemplate name\n"
    "[ARGACCES5] Function get-defrule-list expected argument #1 to be of type defmodule name\n"
    "[ARGACCES5] Function funcall expected argument #1 to be of type function, deffunction, "
    "or generic function name\n"
    "[ARGACCES5] Function funcall expected argument #1 to be of type function without "
    "specialized parser\n"
    "[ARGACCES4] Function one expected exactly 1 argument(s)\n"
    "[MISCFUN4] Function funcall called with the wrong number of arguments for deffunction one\n"
    "[ARGACCES4] Function undefrule expected exactly 1 argument(s)\n"
    "[ARGACCES5] Function sort expected argument #1 to be of type function name, "
    "deffunction name, or defgeneric name\n"
    "[ARGACCES5] Function sort expected argument #1 to be of type function name "
    "expecting two arguments\n"
    "[ARGACCES5] Function sort expected argument #1 to be of type deffunction name "
    "expecting two arguments\n"
    "[PRNTUTIL1] Unable to find defrule A::missing.\n"
    "[PRNTUTIL1] Unable to find defrule *.\n"
    "[PRNTUTIL1] Unable to find deffacts missing.\n"
    "[PRNTUTIL4] Unable to delete defrule busy.\n"
    "[PRNTUTIL4] Unable to delete deffacts busy.\n"
    "[ARGACCES5] Function undefrule expected argument #1 to be of type defrule name\n"
    "[ARGACCES5] Function ppdefrule expected argument #1 to be of type defrule name\n"
    "[ARGACCES5] Function undeffacts expected argument #1 to be of type deffacts name\n"
    "[ARGACCES5] Function agenda expected argument #1 to be of type defmodule name\n"
    "[ARGACCES5] Function list-defrules expected argument #1 to be of type defmodule name\n"
    "[ARGACCES5] Function load expected argument #1 to be of type file name\n"
    "[ARGACCES2] Function load was unable to open file no/such.clp.\n"
    "[ARGACCES5] Function expand$ expected argument #1 to be of type multifield\n"
)


def test_introspection_notice_requires_opt_in_and_remains_in_captured_output():
    output = f"{INTROSPECTION_NOTICES}()\n"
    assert (
        extract_output(
            f"BEGIN\n{output}END\n", "", "BEGIN", "END", recoverable_introspection_notices=True
        )
        == output
    )
    with pytest.raises(ReferenceFailure, match="runtime diagnostic"):
        extract_output(f"BEGIN\n{output}END\n", "", "BEGIN", "END")
    with pytest.raises(ReferenceFailure, match="expected a recoverable"):
        extract_output(
            "BEGIN\nclean\nEND\n", "", "BEGIN", "END", recoverable_introspection_notices=True
        )


@pytest.mark.parametrize(
    "unexpected",
    [
        "[PRNTUTIL1] Unable to find deftemplate missing. extra\n",
        "[ARGACCES5] Function deftemplate-slot-types expected argument #2 to be of type symbol\n",
        "[ARGACCES5] Function get-defrule-list expected argument #1 to be of type "
        "deftemplate name\n",
        "[ARGACCES5] Function focus expected argument #1 to be of type defmodule name\n",
        "[ARGACCES5] Function funcall expected argument #1 to be of type symbol or string\n",
        "[ARGACCES5] Function funcall expected argument #2 to be of type function without "
        "specialized parser\n",
        "[ARGACCES5] Function sort expected argument #1 to be of type symbol\n",
        "[ARGACCES5] Function expand$ expected argument #2 to be of type multifield\n",
        "[PRNTUTIL1] Unable to find defmodule missing.\n",
        "[PRNTUTIL4] Unable to delete deftemplate busy.\n",
        "[ARGACCES5] Function undefrule expected argument #1 to be of type symbol\n",
        "[ARGACCES5] Function facts expected argument #1 to be of type symbol or positive number\n",
        "[ARGACCES2] Function load-facts was unable to open file no/such.fct.\n",
        "[PRCCODE4] Execution halted.\n",
    ],
)
def test_introspection_notice_allowance_does_not_mask_changed_messages(unexpected):
    with pytest.raises(ReferenceFailure, match="runtime diagnostic"):
        extract_output(
            f"BEGIN\n{INTROSPECTION_NOTICES}{unexpected}END\n",
            "",
            "BEGIN",
            "END",
            recoverable_introspection_notices=True,
        )


@pytest.mark.parametrize("value,error", [("true", None), (True, "load"), (True, "run")])
def test_introspection_notice_flag_requires_success_and_boolean(tmp_path, value, error):
    with pytest.raises(ReferenceFailure, match="requires a successful run"):
        run_reference(
            tmp_path,
            {"path": "stdlib/a.clp", "recoverable_introspection_notices": value, "error": error},
            "unused",
            1,
        )


RELATION_NOTICES = (
    "\n[MODULDEF1] Illegal use of the module specifier.\n"
    "\n[PATTERN1] The symbol or has special meaning\nand may not be used as a relation name.\n"
    "\n[EXPRNPSR1] A function name must be a symbol\n"
    "\n[EXPRNPSR2] Expected a constant, variable, or expression.\n"
    "\n[EXPRNPSR3] Missing function declaration for no::fun$.\n"
    "[EXPRNPSR4] $ Sequence operator not a valid argument for progn$.\n"
    "[ARGACCES5] Function modify expected argument #1 to be of type non-void return value\n"
    "\n[PRCDRPSR2] The return function is not valid in this context.\n"
    "\n[PRCDRPSR2] The break function not valid in this context.\n"
    "\n[PRCDRPSR3] Duplicate case found in switch function.\n"
    "\n[PRNTUTIL5] The slot a has already been parsed.\n"
    "\n[TMPLTDEF1] Invalid slot z not defined in corresponding deftemplate t.\n"
    "\n[TMPLTDEF2] The single field slot a can only contain a single field value.\n"
    "\n[TMPLTRHS1] Slot a requires a value because of its (default ?NONE) attribute.\n"
)


def test_relation_notices_require_opt_in_and_remain_in_captured_output():
    output = f"before{RELATION_NOTICES}FALSE\n"
    assert (
        extract_output(
            f"BEGIN\n{output}END\n", "", "BEGIN", "END", recoverable_relation_notices=True
        )
        == output
    )
    with pytest.raises(ReferenceFailure, match="runtime diagnostic"):
        extract_output(f"BEGIN\n{output}END\n", "", "BEGIN", "END")
    with pytest.raises(ReferenceFailure, match="expected a recoverable"):
        extract_output("BEGIN\nclean\nEND\n", "", "BEGIN", "END", recoverable_relation_notices=True)


@pytest.mark.parametrize(
    "unexpected",
    [
        "\n[PATTERN1] The symbol or has special meaning\nand may not be used as a rule name.\n",
        "\n[MODULDEF1] different notice\n",
        "\n[EXPRNPSR3] Missing function declaration for nofun. Another notice.\n",
        "[EXPRNPSR4] $ Sequence operator is fine.\n",
        "[ARGACCES5] Function modify expected argument #2 to be of type non-void return value\n",
        "[TMPLTDEF1] Invalid slot z not defined in corresponding deftemplate t.\n",
        "\n[PRNTUTIL2] Syntax Error:  Check appropriate syntax for RHS patterns.\n",
    ],
)
def test_relation_notice_allowance_does_not_mask_other_messages(unexpected):
    with pytest.raises(ReferenceFailure, match="runtime diagnostic"):
        extract_output(
            f"BEGIN\n{RELATION_NOTICES}{unexpected}END\n",
            "",
            "BEGIN",
            "END",
            recoverable_relation_notices=True,
        )


@pytest.mark.parametrize("value,error", [("true", None), (True, "load"), (True, "run")])
def test_relation_notice_flag_requires_success_and_boolean(tmp_path, value, error):
    with pytest.raises(ReferenceFailure, match="requires a successful run"):
        run_reference(
            tmp_path,
            {"path": "facts/a.clp", "recoverable_relation_notices": value, "error": error},
            "unused",
            1,
        )
