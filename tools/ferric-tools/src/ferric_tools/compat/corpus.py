"""Verify the granular corpus goldens against an actual CLIPS 6.30 process.

This command never derives a CLIPS expectation from Ferric and never silently
falls back to Ferric-only validation. The Rust integration test consumes the
same manifest and .out files without requiring Docker on ordinary CI runs.
"""

from __future__ import annotations

import argparse
import concurrent.futures
import contextlib
import json
import math
import os
import re
import subprocess
import tempfile
import uuid
from collections.abc import Sequence
from pathlib import Path

from ferric_tools._paths import repo_root
from ferric_tools.compat.corpus_summary import capture, write_json


class ReferenceFailure(RuntimeError):
    """The reference did not complete a valid, bounded program."""


RUN_LIMIT = 1_000
STATISTICS = re.compile(
    r"(?m)^(?P<count>\d+) rules fired(?:[ \t]+Run time is [^\n]+ seconds\.)?\n"
    r"(?:[^\n]+ rules per second\.\n)?"
    r"\d+ mean number of facts \(\d+ maximum\)\.\n"
    r"(?:\d+ mean number of instances \(\d+ maximum\)\.\n)?"
    r"\d+ mean number of activations \(\d+ maximum\)\.\n\Z"
)


# CLIPS writes these scanner notices for recoverable input problems and keeps
# the scanned value. The Rust runner compares them with Ferric's routers.
SCANNER_NOTICES = (
    "[SCANNER1] WARNING: Over or underflow of long long integer.\n",
    "\n[SCANNER1] Encountered End-Of-File while scanning a string\n",
)


def decode(data: bytes) -> str:
    """Decode CLIPS bytes, keeping any invalid UTF-8 byte-for-byte."""
    return data.decode("utf-8", errors="surrogateescape")


DIAGNOSTIC = re.compile(r"(?m)^\[[A-Z]+\d+\][ \t]")
FACT_NOTICE = re.compile(
    r"\[PRNTUTIL1\] Unable to find fact f-[0-9]+\.\n"
    r"|\[ARGACCES5\] Function (?:fact-existp|fact-relation|fact-slot-names|fact-slot-value) "
    r"expected argument #1 to be of type fact-address or fact-index\n"
    r"|\[ARGACCES5\] Function fact-index expected argument #1 to be of type fact-address\n"
    r"|\[ARGACCES5\] Function retract expected argument #[1-9][0-9]* "
    r"to be of type fact-address, fact-index, or the symbol \*\n"
)
CONTROL_NOTICE = re.compile(
    r"\[CONSTRCT1\] Some constructs are still in use\. Clear cannot continue\.\n"
    r"|\[PRNTUTIL1\] Unable to find defmodule [A-Za-z0-9_:-]+\.\n"
)
RANDOM_NOTICE = "[MISCFUN3] Function random expected argument #1 to be less than argument #2\n"
RANDOM_ARITY_NOTICE = "[MISCFUN2] Function random expected either 0 or 2 arguments\n"
# A build that would redefine a deftemplate, deffacts or defmodule in use, or
# define a name that conflicts with an import or export: the CSTRCPSR message and
# the parser's echo of the construct up to its name.
BUILD_NOTICE = re.compile(
    r"\n(?:"
    r"\[CSTRCPSR4\] Cannot redefine (deftemplate|deffacts) ([A-Za-z0-9_-]+) "
    r"while it is in use\.\n"
    r"\nERROR:\n\(\1 [A-Za-z0-9_-]+::\2\n"
    r"|\[CSTRCPSR4\] Cannot redefine defmodule ([A-Za-z0-9_-]+) while it is in use\.\n"
    r"\nERROR:\n\(defmodule \3\n"
    r"|\[CSTRCPSR3\] Cannot define (deftemplate|deffunction|defgeneric) ([A-Za-z0-9_-]+) "
    r"because of an import/export conflict\.\n"
    r"\nERROR:\n\(\4 [A-Za-z0-9_-]+::\5\n"
    r"|\[CSTRCPSR3\] Cannot define defglobal ([A-Za-z0-9_-]+) "
    r"because of an import/export conflict\.\n"
    r"\nERROR:\n\(defglobal [A-Za-z0-9_-]+ \?\*\6\* \n"
    r")"
)
# A missing deftemplate, a first argument to template or construct
# introspection that does not name a deftemplate or defmodule, a funcall name
# that reaches no visible function or one that CLIPS parses specially, a funcall
# with an argument count that a deffunction or construct command refuses, a sort
# predicate that reaches no function or cannot take two arguments, a defrule or
# deffacts that is missing, in use or not named by a symbol, a file that cannot be
# loaded, or an expand$ operand that has no multifield and is not needed.
INTROSPECTION_NOTICE = re.compile(
    r"\[PRNTUTIL1\] Unable to find (?:deftemplate|defrule|deffacts) [A-Za-z0-9_:*-]+\.\n"
    r"|\[PRNTUTIL4\] Unable to delete (?:defrule|deffacts) [A-Za-z0-9_:-]+\.\n"
    r"|\[ARGACCES5\] Function (?:undefrule|ppdefrule) "
    r"expected argument #1 to be of type defrule name\n"
    r"|\[ARGACCES5\] Function undeffacts expected argument #1 to be of type deffacts name\n"
    r"|\[ARGACCES5\] Function load expected argument #1 to be of type file name\n"
    r"|\[ARGACCES2\] Function load was unable to open file [A-Za-z0-9_./-]+\.\n"
    r"|\[ARGACCES5\] Function deftemplate-slot-(?:names|allowed-values|types|default-value"
    r"|defaultp|existp|multip|singlep|range|cardinality) "
    r"expected argument #1 to be of type deftemplate name\n"
    r"|\[ARGACCES5\] Function (?:agenda|list-defrules|get-(?:defrule|deftemplate|defglobal)-list) "
    r"expected argument #1 to be of type defmodule name\n"
    r"|\[ARGACCES5\] Function funcall expected argument #1 to be of type "
    r"(?:function, deffunction, or generic function name"
    r"|function without specialized parser)\n"
    r"|\[ARGACCES4\] Function (?P<callee>[A-Za-z0-9_-]+) expected (?:exactly|at least) [0-9]+ "
    r"argument\(s\)\n"
    r"\[MISCFUN4\] Function funcall called with the wrong number of arguments "
    r"for deffunction (?P=callee)\n"
    r"|\[ARGACCES4\] Function (?:undefrule|undeffacts|ppdefrule) "
    r"expected exactly 1 argument\(s\)\n"
    r"|\[ARGACCES5\] Function sort expected argument #1 to be of type "
    r"(?:function name, deffunction name, or defgeneric name"
    r"|(?:def)?function name expecting two arguments)\n"
    r"|\[ARGACCES5\] Function expand\$ expected argument #1 to be of type multifield\n"
)
# An assert-string of a fact that CLIPS refuses: its relation has a module
# qualifier or the name of a conditional element, or its text names an unknown
# function or slot or has another error than a syntax error.
RELATION_NOTICE = re.compile(
    r"\n\[MODULDEF1\] Illegal use of the module specifier\.\n"
    r"|\n\[EXPRNPSR1\] A function name must be a symbol\n"
    r"|\n\[EXPRNPSR2\] Expected a constant, variable, or expression\.\n"
    r"|\n\[EXPRNPSR3\] Missing function declaration for [A-Za-z0-9_:$-]+\.\n"
    r"|\[EXPRNPSR4\] \$ Sequence operator not a valid argument for [a-z$-]+\.\n"
    r"|\[ARGACCES5\] Function (?:modify|duplicate) "
    r"expected argument #1 to be of type non-void return value\n"
    r"|\n\[PRCDRPSR2\] The (?:return function is|break function) not valid in this context\.\n"
    r"|\n\[PRCDRPSR3\] Duplicate case found in switch function\.\n"
    r"|\n\[PRNTUTIL5\] The slot [A-Za-z0-9_-]+ has already been parsed\.\n"
    r"|\n\[TMPLTDEF1\] Invalid slot [A-Za-z0-9_-]+ not defined in corresponding deftemplate "
    r"[A-Za-z0-9_-]+\.\n"
    r"|\n\[TMPLTDEF2\] The single field slot [A-Za-z0-9_-]+ can only contain a single "
    r"field value\.\n"
    r"|\n\[TMPLTRHS1\] Slot [A-Za-z0-9_-]+ requires a value because of its "
    r"\(default \?NONE\) attribute\.\n"
    r"|\n\[PATTERN1\] The symbol (?:and|or|not|test|exists|forall|logical|object) "
    r"has special meaning\nand may not be used as a relation name\.\n"
)


def extract_output(
    stdout: str,
    stderr: str,
    begin: str,
    end: str,
    error: str | None = None,
    recoverable_fact_notices: bool = False,
    recoverable_control_notices: bool = False,
    recoverable_random_notices: bool = False,
    recoverable_build_notices: bool = False,
    recoverable_introspection_notices: bool = False,
    recoverable_relation_notices: bool = False,
) -> str:
    """Require exactly one complete frame and check reference diagnostics.

    Only a case that declares a CLIPS run-time error may print diagnostics in
    its frame, and it must print at least one.
    """
    if stderr.strip():
        raise ReferenceFailure(f"CLIPS diagnostics on stderr:\n{stderr}")
    if stdout.count(begin + "\n") != 1 or stdout.count(end + "\n") != 1:
        raise ReferenceFailure(f"missing/duplicate CLIPS output markers:\n{stdout}")
    prefix, remainder = stdout.split(begin + "\n", 1)
    output, suffix = remainder.split(end + "\n", 1)
    # A fresh CLIPS environment already contains MAIN; declaring its imports
    # legitimately emits this one specific warning even when load succeeds.
    preamble = prefix.replace("[CSTRCPSR1] WARNING: Redefining defmodule: MAIN\n", "")
    # CLIPS clamps source integers outside the signed 64-bit range and writes
    # this notice for each during the load. The load precedes the oracle's
    # frame, and the Rust runner drops the same notices from Ferric's load.
    # Notices within the frame remain part of the returned oracle.
    preamble = preamble.replace(SCANNER_NOTICES[0], "")
    # Redefinition fixtures deliberately replace construct definitions
    # before reset. Only their complete load-warning lines are expected.
    preamble = re.sub(
        r"(?m)^\[CSTRCPSR1\] WARNING: Redefining "
        r"(?:deffunction|defgeneric|defglobal|deftemplate): [^\s]+\n"
        r"|^\[CSTRCPSR1\] WARNING: Method #\d+ redefined\.\n"
        r"|^\[CSTRCPSR1\] WARNING: Redefining defrule: [^\s]+(?: (?:[+=][aj])+)?\n",
        "",
        preamble,
    )
    if re.search(r"\[[A-Z]+\d+\]", preamble + suffix):
        raise ReferenceFailure(f"CLIPS load/protocol diagnostic:\n{prefix}{suffix}")
    # The Debian CLIPS executable also writes runtime errors to stdout. Reserve
    # its diagnostic-code-plus-message syntax; a literal [USER123] stays valid.
    checked = output
    for notice in SCANNER_NOTICES:
        checked = checked.replace(notice, "")
    if recoverable_fact_notices:
        checked, count = FACT_NOTICE.subn("", checked)
        if count == 0:
            raise ReferenceFailure("expected a recoverable CLIPS fact notice")
    if recoverable_control_notices:
        checked, count = CONTROL_NOTICE.subn("", checked)
        if count == 0:
            raise ReferenceFailure("expected a recoverable CLIPS control notice")
    if recoverable_random_notices:
        if not any(notice in checked for notice in (RANDOM_NOTICE, RANDOM_ARITY_NOTICE)):
            raise ReferenceFailure("expected a recoverable CLIPS random notice")
        checked = checked.replace(RANDOM_NOTICE, "")
        checked = checked.replace(RANDOM_ARITY_NOTICE, "")
    if recoverable_build_notices:
        checked, count = BUILD_NOTICE.subn("", checked)
        if count == 0:
            raise ReferenceFailure("expected a recoverable CLIPS build notice")
    if recoverable_introspection_notices:
        checked, count = INTROSPECTION_NOTICE.subn("", checked)
        if count == 0:
            raise ReferenceFailure("expected a recoverable CLIPS introspection notice")
    if recoverable_relation_notices:
        checked, count = RELATION_NOTICE.subn("", checked)
        if count == 0:
            raise ReferenceFailure("expected a recoverable CLIPS relation notice")
    if error == "run" and not DIAGNOSTIC.search(checked):
        raise ReferenceFailure(f"expected a CLIPS runtime diagnostic:\n{output}")
    # Unanchored, unlike DIAGNOSTIC: a diagnostic printed after other text on
    # the same line still disqualifies a case without a declared error.
    if error != "run" and re.search(r"\[[A-Z]+\d+\][ \t]", checked):
        raise ReferenceFailure(f"CLIPS runtime diagnostic:\n{output}")
    return output


def extract_load_error(stdout: str, stderr: str, begin: str, end: str) -> str:
    """Return the diagnostic CLIPS prints when it rejects the program."""
    if stderr.strip():
        raise ReferenceFailure(f"CLIPS diagnostics on stderr:\n{stderr}")
    if stdout.count(begin + "\n") != 1 or stdout.count(end + "\n") != 1:
        raise ReferenceFailure(f"missing/duplicate CLIPS output markers:\n{stdout}")
    output = stdout.split(begin + "\n", 1)[1].split(end + "\n", 1)[0]
    if f"{begin}_ACCEPTED" in output:
        raise ReferenceFailure(f"CLIPS loaded a program that expects a load error:\n{output}")
    if not DIAGNOSTIC.search(output):
        raise ReferenceFailure(f"CLIPS rejected the program without a diagnostic:\n{output}")
    return output


def extract_runs(output: str, begin: str, end: str, resets: int, commands: int = 0) -> str:
    """Remove framed statistics, rejecting any run that exhausted its bound.

    Corpus programs must finish their output with a newline and must not change
    the statistics watch setting. This separates program output from CLIPS's
    trailing statistics without changing or normalizing the golden text. The
    frames of the case's commands follow those of its runs.
    """
    captured = []
    remaining = output
    for index in range(resets):
        run_begin = f"{begin}_RUN_{index}\n"
        run_end = f"{end}_RUN_{index}\n"
        if not remaining.startswith(run_begin) or remaining.count(run_end) != 1:
            raise ReferenceFailure("missing/duplicate CLIPS run/statistics frame")
        run_output, remaining = remaining[len(run_begin) :].split(run_end, 1)
        statistics = STATISTICS.search(run_output)
        if statistics is None:
            raise ReferenceFailure("missing CLIPS statistics or output did not end with a newline")
        count = int(statistics["count"])
        if count >= RUN_LIMIT:
            raise ReferenceFailure(f"reference reached the {RUN_LIMIT}-firing limit")
        captured.append(run_output[: statistics.start()])
    for index in range(commands):
        command_begin = f"{begin}_COMMAND_{index}\n"
        command_end = f"{end}_COMMAND_{index}\n"
        if not remaining.startswith(command_begin) or remaining.count(command_end) != 1:
            raise ReferenceFailure("missing/duplicate CLIPS command frame")
        command_output, remaining = remaining[len(command_begin) :].split(command_end, 1)
        captured.append(command_output)
    if remaining:
        raise ReferenceFailure(f"unexpected output after CLIPS run frames: {remaining!r}")
    return "".join(captured)


def batch_source(
    path: str,
    begin: str,
    end: str,
    resets: int,
    error: str | None = None,
    commands: Sequence[str] = (),
) -> str:
    """Use load's boolean result so partial loads cannot produce an oracle."""
    # Paths are relative, corpus-controlled POSIX names, never CLIPS expressions.
    if not re.fullmatch(r"[a-zA-Z0-9_./-]+", path) or ".." in Path(path).parts:
        raise ReferenceFailure(f"invalid fixture path: {path!r}")
    if not (0 if commands else 1) <= resets <= 3:
        raise ReferenceFailure("resets must be between 1 and 3, or 0 before commands")
    if not all(
        isinstance(command, str) and re.fullmatch(r"\([^\r\n]*\)", command) for command in commands
    ):
        raise ReferenceFailure("each command must be one parenthesized line")
    if error == "load":
        if commands:
            raise ReferenceFailure("a load error case has no commands")
        # load* prints no progress characters, so the frame holds only the
        # diagnostic; a successful load marks the frame as a failure.
        return (
            f'(printout t "{begin}" crlf)\n'
            f'(if (load* "{path}") then (printout t "{begin}_ACCEPTED" crlf))\n'
            f'(printout t "{end}" crlf)\n(exit)\n'
        )
    runs = "\n".join(
        f'(reset) (printout t "{begin}_RUN_{index}" crlf)\n'
        f"(watch statistics) (run {RUN_LIMIT}) (unwatch statistics)\n"
        f'(printout t "{end}_RUN_{index}" crlf)'
        for index in range(resets)
    )
    if error == "run" or commands:
        # A run-time error abandons the rest of an enclosing call, so each
        # step is a top-level command on its own line (CLIPS drops the rest
        # of a command line). CLIPS must also parse each command of the case
        # only when it reaches it. A failed load still omits BEGIN.
        # The reset is in the frame, because it can evaluate conditions.
        steps = "".join(
            f'(printout t "{begin}_RUN_{index}" crlf)\n(reset)\n(watch statistics)\n'
            f'(run {RUN_LIMIT})\n(unwatch statistics)\n(printout t "{end}_RUN_{index}" crlf)\n'
            for index in range(resets)
        )
        steps += "".join(
            f'(printout t "{begin}_COMMAND_{index}" crlf)\n{command}\n'
            f'(printout t "{end}_COMMAND_{index}" crlf)\n'
            for index, command in enumerate(commands)
        )
        return (
            f'(if (load "{path}") then (printout t "{begin}" crlf))\n'
            f'{steps}(printout t "{end}" crlf)\n(exit)\n'
        )
    return (
        f'(if (load "{path}") then\n'
        f' (printout t "{begin}" crlf)\n{runs}\n'
        f' (printout t "{end}" crlf))\n(exit)\n'
    )


def run_reference(root: Path, case: dict, image: str, timeout: float) -> str:
    """One isolated container, read-only source mount, deadline and cleanup."""
    token = uuid.uuid4().hex
    begin, end = f"CORPUS_BEGIN_{token}", f"CORPUS_END_{token}"
    name = f"ferric-corpus-{token}"
    scratch = root / "target" / "compat-corpus"
    scratch.mkdir(parents=True, exist_ok=True)
    resets = case.get("resets", 1)
    input_path = (root / "tests/clips_compat/corpus" / case["path"]).with_suffix(".in")
    if input_path.exists() and resets != 1:
        raise ReferenceFailure(
            "input fixtures require exactly one reset; input replay is undefined"
        )
    error = case.get("error")
    if error not in (None, "load", "run"):
        raise ReferenceFailure(f"unknown error phase: {error!r}")
    if error == "load" and (resets != 1 or input_path.exists()):
        raise ReferenceFailure("a load error case has no runs")
    recoverable_fact_notices = case.get("recoverable_fact_notices", False)
    if not isinstance(recoverable_fact_notices, bool) or (
        recoverable_fact_notices and error is not None
    ):
        raise ReferenceFailure("recoverable_fact_notices requires a successful run")
    recoverable_control_notices = case.get("recoverable_control_notices", False)
    if not isinstance(recoverable_control_notices, bool) or (
        recoverable_control_notices and error is not None
    ):
        raise ReferenceFailure("recoverable_control_notices requires a successful run")
    recoverable_random_notices = case.get("recoverable_random_notices", False)
    if not isinstance(recoverable_random_notices, bool) or (
        recoverable_random_notices and error is not None
    ):
        raise ReferenceFailure("recoverable_random_notices requires a successful run")
    recoverable_build_notices = case.get("recoverable_build_notices", False)
    if not isinstance(recoverable_build_notices, bool) or (
        recoverable_build_notices and error is not None
    ):
        raise ReferenceFailure("recoverable_build_notices requires a successful run")
    recoverable_introspection_notices = case.get("recoverable_introspection_notices", False)
    if not isinstance(recoverable_introspection_notices, bool) or (
        recoverable_introspection_notices and error is not None
    ):
        raise ReferenceFailure("recoverable_introspection_notices requires a successful run")
    recoverable_relation_notices = case.get("recoverable_relation_notices", False)
    if not isinstance(recoverable_relation_notices, bool) or (
        recoverable_relation_notices and error is not None
    ):
        raise ReferenceFailure("recoverable_relation_notices requires a successful run")
    commands = case.get("commands", [])
    if not isinstance(commands, list) or ("commands" in case and not commands):
        raise ReferenceFailure("commands must be a nonempty list")
    source = batch_source(
        f"tests/clips_compat/corpus/{case['path']}", begin, end, resets, error, commands
    )
    strategy = case.get("strategy")
    if strategy not in (None, "breadth", "lex", "mea"):
        raise ReferenceFailure(f"unknown strategy: {strategy!r}")
    if strategy:
        source = f"(set-strategy {strategy})\n{source}"
    with tempfile.NamedTemporaryFile(mode="w", suffix=".clp", dir=scratch) as batch:
        batch.write(source)
        batch.flush()
        # NamedTemporaryFile defaults to 0600. Once every container capability
        # is dropped, root cannot read a native Linux bind mount owned by the
        # host runner. Expose only this generated control file, read-only.
        Path(batch.name).chmod(0o444)
        command = [
            "docker",
            "run",
            "--rm",
            "-i",
            "--network",
            "none",
            "--read-only",
            "--cap-drop",
            "ALL",
            "--security-opt",
            "no-new-privileges",
            "--name",
            name,
            "-v",
            f"{root}:/workspace:ro",
            "-w",
            "/workspace",
            image,
            "-f2",
            str(Path(batch.name).relative_to(root)),
        ]
        try:
            input_bytes = input_path.read_bytes() if input_path.exists() else b""
            process = subprocess.run(
                command, input=input_bytes, capture_output=True, timeout=timeout
            )
        except subprocess.TimeoutExpired as error:
            # Killing the Docker client alone can leave the container running.
            subprocess.run(
                ["docker", "rm", "-f", name], capture_output=True, check=False, timeout=10
            )
            raise ReferenceFailure(f"reference timed out after {timeout}s") from error
    stdout, stderr = decode(process.stdout), decode(process.stderr)
    if process.returncode:
        raise ReferenceFailure(f"CLIPS exit {process.returncode}: {stderr}")
    if error == "load":
        return extract_load_error(stdout, stderr, begin, end)
    output = extract_output(
        stdout,
        stderr,
        begin,
        end,
        error,
        recoverable_fact_notices,
        recoverable_control_notices,
        recoverable_random_notices,
        recoverable_build_notices,
        recoverable_introspection_notices,
        recoverable_relation_notices,
    )
    return extract_runs(output, begin, end, resets, len(commands))


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--filter", default="", help="Substring of the corpus-relative .clp path")
    parser.add_argument("--level", help="basic, boundary, or interaction")
    parser.add_argument("--image", default="ferric-rules/clips-reference:latest")
    parser.add_argument("--timeout", default="120")
    parser.add_argument("--workers", default="4")
    parser.add_argument("--report", type=Path, help="Write reference provenance/results as JSON")
    parser.add_argument("--root", type=Path, help="Repository checkout to verify")
    parser.add_argument("--revision", help="Require this exact checkout revision")
    parser.add_argument("--run-id", default=os.environ.get("FERRIC_CORPUS_RUN_ID"))
    args = parser.parse_args()
    root = args.root or repo_root()
    corpus = root / "tests" / "clips_compat" / "corpus"
    evidence = {
        "schema": "ferric.compat-corpus-reference",
        "version": 1,
        "run_id": args.run_id or uuid.uuid4().hex,
        "revision": args.revision,
        "manifest_sha256": None,
        "selection": {"filter": args.filter, "level": args.level, "paths": []},
        "complete": False,
        "status": "incomplete",
        "error": None,
        "provenance": {"requested_image": args.image, "image_id": None, "version": None},
    }
    report = {"version": None, "image_id": None, "results": {}, "evidence": evidence}

    def save() -> None:
        if args.report:
            write_json(args.report, report)

    save()
    stage = "selection"
    try:
        args.timeout = float(args.timeout)
        args.workers = int(args.workers)
        if not math.isfinite(args.timeout) or args.timeout <= 0 or args.workers < 1:
            raise ValueError("timeout must be positive and finite; workers must be positive")
        if args.level not in (None, "basic", "boundary", "interaction"):
            raise ValueError("level must be basic, boundary, or interaction")
        stage = "manifest"
        snapshot = capture(root, args.revision, evidence["run_id"])
        evidence.update(
            {
                "revision": snapshot["checkout"]["revision"],
                "manifest_sha256": snapshot["corpus"]["manifest_sha256"],
                "content_sha256": snapshot["corpus"]["content_sha256"],
                "files_sha256": snapshot["corpus"]["files_sha256"],
                "checkout": snapshot["checkout"],
            }
        )
        manifest = json.loads((corpus / "manifest.json").read_text())
        cases = [
            case
            for case in manifest["cases"]
            if args.filter in case["path"] and (args.level is None or case["level"] == args.level)
        ]
        stage = "selection"
        evidence["selection"]["paths"] = [case["path"] for case in cases]
        if not cases:
            raise ValueError("filter matched no cases")
        save()
        stage = "image"
        # Resolve a mutable tag once; all programs in this run use the same image.
        image = subprocess.run(
            ["docker", "image", "inspect", args.image, "--format", "{{.Id}}"],
            capture_output=True,
            text=True,
            check=True,
            timeout=args.timeout,
        ).stdout.strip()
        report["image_id"] = image
        evidence["provenance"]["image_id"] = image
        if not re.fullmatch(r"sha256:[0-9a-f]{64}", image):
            raise ReferenceFailure(f"expected immutable Docker image ID, got {image!r}")
        stage = "version"
        # Name the probe so a timed-out Docker client cannot leave a container behind.
        probe = "ferric-corpus-version-" + uuid.uuid4().hex
        try:
            version = subprocess.run(
                ["docker", "run", "--rm", "--name", probe, "-i", image],
                input="(exit)\n",
                capture_output=True,
                text=True,
                check=True,
                timeout=args.timeout,
            ).stdout.strip()
        except subprocess.TimeoutExpired:
            # Preserve the timed-out probe as the primary failure.
            with contextlib.suppress(OSError, subprocess.SubprocessError):
                subprocess.run(
                    ["docker", "rm", "-f", probe], capture_output=True, check=False, timeout=10
                )
            raise
        report["version"] = version
        evidence["provenance"]["version"] = version
        if "CLIPS (6.30 " not in version:
            raise ReferenceFailure(f"expected CLIPS 6.30, got {version!r}")
        stage = "execution"

        def verify(case: dict) -> tuple[str, dict]:
            try:
                output = run_reference(root, case, image, args.timeout)
                expected = decode((corpus / case["path"]).with_suffix(".out").read_bytes())
                return case["path"], {"matches": output == expected, "output": output}
            except (ReferenceFailure, OSError, subprocess.SubprocessError) as error:
                return case["path"], {"matches": False, "error": str(error)}

        with concurrent.futures.ThreadPoolExecutor(max_workers=args.workers) as pool:
            for path, result in pool.map(verify, cases):
                report["results"][path] = result
                if not result["matches"]:
                    print(f"FAIL {path}: {result}")
        # Do not attach an apparently successful run to inputs changed during execution.
        if capture(root, args.revision, evidence["run_id"])["corpus"] != snapshot["corpus"]:
            raise ReferenceFailure("corpus changed during reference verification")
        evidence["complete"] = True
        failures = sum(not result["matches"] for result in report["results"].values())
        evidence["status"] = "failed" if failures else "passed"
        print(f"CLIPS 6.30: {len(cases) - failures}/{len(cases)} reference outputs verified")
    except (
        ReferenceFailure,
        OSError,
        ValueError,
        KeyError,
        TypeError,
        AttributeError,
        subprocess.SubprocessError,
    ) as error:
        evidence["status"] = "failed"
        evidence["error"] = {"stage": stage, "message": str(error)}
        print(f"FAIL reference {stage}: {error}")
    finally:
        save()
    raise SystemExit(0 if evidence["status"] == "passed" else 1)


if __name__ == "__main__":
    main()
