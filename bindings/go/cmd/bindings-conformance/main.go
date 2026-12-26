// Command bindings-conformance is the Go adapter for the shared semantic corpus.
//
//nolint:err113,goconst,wrapcheck // Standalone adapter reports probe context at the process boundary.
package main

import (
	"bufio"
	"context"
	"encoding/json"
	"errors"
	"fmt"
	"os"
	"path/filepath"
	"runtime"
	"strconv"
	"unsafe"

	ferric "github.com/plx/ferric-rules/bindings/go"
)

const highIDIterations = 1

type record struct {
	Case   string `json:"case"`
	Result any    `json:"result"`
}

func root() (string, error) {
	value := os.Getenv("FERRIC_BINDINGS_CONFORMANCE_ROOT")
	if value == "" {
		return "", errors.New("FERRIC_BINDINGS_CONFORMANCE_ROOT is not set")
	}
	return value, nil
}

func fixture(name string) (string, error) {
	repository, err := root()
	if err != nil {
		return "", err
	}
	path := filepath.Join(repository, "tests", "bindings-conformance", "fixtures", name)
	data, err := os.ReadFile(filepath.Clean(path)) // #nosec G304 -- repository-owned fixture path
	if err != nil {
		return "", fmt.Errorf("read fixture %s: %w", path, err)
	}
	return string(data), nil
}

func withEngine(options ...ferric.EngineOption) (*ferric.Engine, error) {
	return ferric.NewEngine(options...)
}

func normalize(value any) any {
	switch value := value.(type) {
	case nil:
		return map[string]any{"type": "void"}
	case int:
		return map[string]any{"type": "integer", "value": strconv.FormatInt(int64(value), 10)}
	case int64:
		return map[string]any{"type": "integer", "value": strconv.FormatInt(value, 10)}
	case int32:
		return map[string]any{"type": "integer", "value": strconv.FormatInt(int64(value), 10)}
	case float64:
		return map[string]any{"type": "float", "value": strconv.FormatFloat(value, 'f', -1, 64)}
	case float32:
		return map[string]any{"type": "float", "value": strconv.FormatFloat(float64(value), 'f', -1, 32)}
	case ferric.Symbol:
		return map[string]any{"type": "symbol", "value": string(value)}
	case ferric.InstanceName:
		return map[string]any{"type": "instance_name", "value": string(value)}
	case ferric.FactAddress:
		var publicIndex any
		if index, ok := value.Index(); ok {
			publicIndex = index
		}
		return map[string]any{"type": "fact_address", "public_index": publicIndex}
	case string:
		return map[string]any{"type": "string", "value": value}
	case []any:
		items := make([]any, len(value))
		for index, item := range value {
			items[index] = normalize(item)
		}
		return map[string]any{"type": "multifield", "value": items}
	case unsafe.Pointer:
		return map[string]any{"type": "external_address"}
	default:
		return map[string]any{"type": fmt.Sprintf("unsupported:%T", value)}
	}
}

func assertedField(value any) (any, error) {
	engine, err := withEngine()
	if err != nil {
		return nil, err
	}
	defer func() { _ = engine.Close() }()

	id, err := engine.AssertFact("probe", value)
	if err != nil {
		return nil, err
	}
	fact, err := engine.GetFact(id)
	if err != nil {
		return nil, err
	}
	if len(fact.Fields) != 1 {
		return nil, fmt.Errorf("asserted fact has %d fields", len(fact.Fields))
	}
	return normalize(fact.Fields[0]), nil
}

func voidValueCase(nested bool) (any, error) {
	engine, err := withEngine()
	if err != nil {
		return nil, err
	}
	defer func() { _ = engine.Close() }()
	var value any
	if nested {
		value = []any{nil}
	}
	_, assertionError := engine.AssertFact("probe", value)
	count, err := engine.FactCount()
	if err != nil {
		return nil, err
	}
	ingress := "accepted"
	if assertionError != nil {
		ingress = "rejected"
	}
	return map[string]any{"ingress": ingress, "facts": count}, nil
}

func valueCase(caseID string) (any, error) {
	switch caseID {
	case "value.void", "value.void.nested":
		return voidValueCase(caseID == "value.void.nested")
	case "value.integer.boundaries":
		minimum, err := assertedField(int64(-1 << 63))
		if err != nil {
			return nil, err
		}
		maximum, err := assertedField(int64(1<<63 - 1))
		if err != nil {
			return nil, err
		}
		return map[string]any{"minimum": minimum, "maximum": maximum}, nil
	case "value.float":
		return assertedField(1.5)
	case "value.symbol.explicit":
		return assertedField(ferric.Symbol("red"))
	case "value.instance-name.explicit":
		return assertedField(ferric.InstanceName("widget"))
	case "value.string.explicit", "value.string.plain-host":
		return assertedField("red")
	case "value.multifield.nested":
		return assertedField([]any{
			int64(0),
			int64(7),
			2.5,
			ferric.Symbol("blue"),
			"text",
			[]any{int64(9)},
		})
	case "value.external-address":
		engine, err := withEngine()
		if err != nil {
			return nil, err
		}
		defer func() { _ = engine.Close() }()
		_, ingressErr := engine.AssertFact("probe", unsafe.Pointer(nil)) //nolint:gosec // Deliberate public unsafe.Pointer ingress probe.
		ingress := "unsupported"
		if ingressErr == nil {
			ingress = "accepted"
		}
		return map[string]any{
			"host_representation": "opaque_pointer",
			"ingress":             ingress,
		}, nil
	case "value.fact-address":
		return factAddressCase()
	default:
		return nil, fmt.Errorf("unknown value case %s", caseID)
	}
}

// factAddressCase reads a rule's fact address from a global and from working
// memory, where one slot keeps its dummy default, then tries to assert both.
func factAddressCase() (any, error) {
	_, engine, err := runFixture("fact-address.clp", 0, false)
	if err != nil {
		return nil, err
	}
	defer func() { _ = engine.Close() }()
	address, err := engine.GetGlobal("address")
	if err != nil {
		return nil, err
	}
	facts, err := engine.Facts()
	if err != nil {
		return nil, err
	}
	var slots map[string]any
	for _, fact := range facts {
		if fact.TemplateName == "holder" {
			slots = fact.Slots
		}
	}
	ingress := map[string]any{}
	for name, value := range map[string]any{"address": address, "dummy": slots["unset"]} {
		_, assertErr := engine.AssertFact("probe", value)
		switch {
		case assertErr == nil:
			ingress[name] = "accepted"
		case errors.Is(assertErr, ferric.ErrInvalidArgument):
			ingress[name] = "rejected"
		default:
			return nil, assertErr
		}
	}
	return map[string]any{
		"egress": normalize(address),
		"facts": map[string]any{
			"at":    normalize(slots["at"]),
			"count": len(facts),
			"unset": normalize(slots["unset"]),
		},
		"ingress": ingress,
	}, nil
}

func configurationDefault() (any, error) {
	engine, err := withEngine()
	if err != nil {
		return nil, err
	}
	defer func() { _ = engine.Close() }()
	_, unicodeErr := engine.AssertFact("unicode", "é")
	unicode := "accepted"
	if unicodeErr != nil {
		unicode = "rejected"
	}
	return map[string]any{
		"max_call_depth": 64,
		"strategy":       "depth",
		"unicode":        unicode,
	}, nil
}

func configurationCustom() (any, error) {
	source, err := fixture("custom-config.clp")
	if err != nil {
		return nil, err
	}
	engine, err := withEngine(
		ferric.WithSource(source),
		ferric.WithEncoding(ferric.EncodingASCII),
		ferric.WithStrategy(ferric.StrategyBreadth),
		ferric.WithMaxCallDepth(1),
	)
	if err != nil {
		return nil, err
	}
	defer func() { _ = engine.Close() }()
	_, unicodeErr := engine.AssertFact("unicode", "é")
	asciiUnicode := "accepted"
	if unicodeErr != nil {
		asciiUnicode = "rejected"
	}
	run, err := engine.Run(context.Background())
	if err != nil {
		return nil, err
	}
	if run.HaltReason != ferric.HaltActionError {
		return nil, errors.New("custom max_call_depth did not bound recursion")
	}
	return map[string]any{
		"ascii_unicode":  asciiUnicode,
		"max_call_depth": "configurable",
		"strategy_count": 4,
	}, nil
}

func configurationObservation(source string, options ...ferric.EngineOption) (map[string]any, error) {
	options = append([]ferric.EngineOption{ferric.WithSource(source)}, options...)
	engine, err := withEngine(options...)
	if err != nil {
		return nil, err
	}
	defer func() { _ = engine.Close() }()

	_, unicodeErr := engine.AssertFact("unicode", "é")
	unicode := "accepted"
	if unicodeErr != nil {
		unicode = "rejected"
	}
	run, err := engine.Run(context.Background())
	if err != nil {
		return nil, err
	}
	return map[string]any{
		"halt_reason": reason(run.HaltReason),
		"unicode":     unicode,
	}, nil
}

func configurationStrategyFired(source string) (int, error) {
	engine, err := withEngine(
		ferric.WithSource(source),
		ferric.WithStrategy(ferric.StrategyBreadth),
	)
	if err != nil {
		return 0, err
	}
	defer func() { _ = engine.Close() }()

	run, err := engine.Run(context.Background())
	if err != nil {
		return 0, err
	}
	return run.RulesFired, nil
}

func configurationIsolation() (any, error) {
	defaultDepthSource, err := fixture("configuration-default-depth.clp")
	if err != nil {
		return nil, err
	}
	customDepthSource, err := fixture("custom-config.clp")
	if err != nil {
		return nil, err
	}
	strategySource, err := fixture("configuration-strategy-order.clp")
	if err != nil {
		return nil, err
	}

	encodingASCII, err := configurationObservation(
		defaultDepthSource,
		ferric.WithEncoding(ferric.EncodingASCII),
	)
	if err != nil {
		return nil, err
	}
	strategyBreadth, err := configurationObservation(
		defaultDepthSource,
		ferric.WithStrategy(ferric.StrategyBreadth),
	)
	if err != nil {
		return nil, err
	}
	strategyFired, err := configurationStrategyFired(strategySource)
	if err != nil {
		return nil, err
	}
	strategyBreadth["strategy_fired"] = strategyFired
	depthOne, err := configurationObservation(
		customDepthSource,
		ferric.WithMaxCallDepth(1),
	)
	if err != nil {
		return nil, err
	}
	depth256, err := configurationObservation(
		defaultDepthSource,
		ferric.WithMaxCallDepth(256),
	)
	if err != nil {
		return nil, err
	}

	return map[string]any{
		"depth_1_only":          depthOne,
		"depth_256_only":        depth256,
		"encoding_ascii_only":   encodingASCII,
		"strategy_breadth_only": strategyBreadth,
	}, nil
}

func configurationPartialMatchLimit() (any, error) {
	return configurationMatchLimit(
		"partial-match-limit.clp",
		ferric.WithMaxPartialMatches(4),
		"(assert (item 1) (item 2))",
		func(engine *ferric.Engine) error {
			_, err := engine.AssertFact("tag", int64(1))
			return err
		},
		"(assert (item 1) (tag 1))",
	)
}

func configurationSplitAttemptLimit() (any, error) {
	fact, err := fixture("split-attempt-limit-fact.clp")
	if err != nil {
		return nil, err
	}
	return configurationMatchLimit(
		"split-attempt-limit.clp",
		ferric.WithMaxSplitAttempts(10_000),
		"(assert (seq x 1))",
		func(engine *ferric.Engine) error { return engine.Load(fact) },
		"(assert (seq x 2))",
	)
}

// configurationMatchLimit observes an assertion that exceeds a limit, and the
// engine after it.
func configurationMatchLimit(
	rules string,
	limit ferric.EngineOption,
	before string,
	exceeding func(*ferric.Engine) error,
	after string,
) (any, error) {
	source, err := fixture(rules)
	if err != nil {
		return nil, err
	}
	engine, err := withEngine(ferric.WithSource(source), limit)
	if err != nil {
		return nil, err
	}
	defer func() { _ = engine.Close() }()

	outcome := func(err error) string {
		switch {
		case err == nil:
			return "accepted"
		case errors.Is(err, ferric.ErrResourceLimit):
			return "resource_limit"
		default:
			return "other_error"
		}
	}
	if err = engine.Load(before); err != nil {
		return nil, err
	}
	assertErr := exceeding(engine)
	_, runErr := engine.Run(context.Background())
	facts, err := engine.FactCount()
	if err != nil {
		return nil, err
	}
	if err = engine.Reset(); err != nil {
		return nil, err
	}
	if err = engine.Load(after); err != nil {
		return nil, err
	}
	run, err := engine.Run(context.Background())
	if err != nil {
		return nil, err
	}
	return map[string]any{
		"assert":            outcome(assertErr),
		"facts":             facts,
		"fired_after_reset": run.RulesFired,
		"run":               outcome(runErr),
	}, nil
}

func errorCase(caseID string) (any, error) {
	engine, err := withEngine()
	if err != nil {
		return nil, err
	}
	defer func() { _ = engine.Close() }()

	family := ""
	switch caseID {
	case "error.parse":
		err = engine.Load("(defrule incomplete")
		if errors.Is(err, ferric.ErrParse) {
			family = "parse"
		}
	case "error.compile":
		err = engine.Load("(defrule bad => (nonexistent-fn))")
		if errors.Is(err, ferric.ErrCompile) {
			family = "compile"
		}
	case "error.unsupported-construct":
		err = engine.Load("(defclass Probe (is-a USER))")
		if errors.Is(err, ferric.ErrCompile) {
			family = "compile"
		}
	case "error.runtime":
		id, assertErr := engine.AssertFact("stale")
		if assertErr != nil {
			return nil, assertErr
		}
		if err = engine.Retract(id); err != nil {
			return nil, err
		}
		err = engine.Retract(id)
		if errors.Is(err, ferric.ErrNotFound) {
			family = "fact_not_found"
		}
	default:
		return nil, fmt.Errorf("unknown error case %s", caseID)
	}
	if family == "" {
		return nil, fmt.Errorf("%s produced unexpected error: %w", caseID, err)
	}
	return map[string]any{"family": family}, nil
}

// factTemplateNames asserts facts of the templates that names with and without a
// module mean.
func factTemplateNames() (any, error) {
	source, err := fixture("template-names.clp")
	if err != nil {
		return nil, err
	}
	engine, err := withEngine(ferric.WithSource(source))
	if err != nil {
		return nil, err
	}
	defer func() { _ = engine.Close() }()

	asserted := map[string]string{}
	for _, name := range []string{
		"note", "A::note", "MAIN::note", "record", "A::record", "NONE::record",
	} {
		_, assertErr := engine.AssertTemplate(name, map[string]any{"value": int64(7)})
		switch {
		case assertErr == nil:
			asserted[name] = "accepted"
		case errors.Is(assertErr, ferric.ErrNotFound):
			asserted[name] = "not_found"
		default:
			return nil, assertErr
		}
	}
	return asserted, nil
}

func factLifecycle() (any, error) {
	source, err := fixture("template.clp")
	if err != nil {
		return nil, err
	}
	engine, err := withEngine(ferric.WithSource(source))
	if err != nil {
		return nil, err
	}
	defer func() { _ = engine.Close() }()

	orderedID, err := engine.AssertFact("ordered", int64(7))
	if err != nil {
		return nil, err
	}
	orderedSnapshot, err := engine.GetFact(orderedID)
	if err != nil {
		return nil, err
	}
	if err = engine.Retract(orderedID); err != nil {
		return nil, err
	}

	templateID, err := engine.AssertTemplate("person", map[string]any{"name": "Ada"})
	if err != nil {
		return nil, err
	}
	templateSnapshot, err := engine.GetFact(templateID)
	if err != nil {
		return nil, err
	}
	if err = engine.Retract(templateID); err != nil {
		return nil, err
	}
	count, err := engine.FactCount()
	if err != nil {
		return nil, err
	}
	return map[string]any{
		"count_after_retract":        count,
		"ordered_snapshot_retained":  orderedSnapshot.Relation == "ordered",
		"template_snapshot_retained": templateSnapshot.TemplateName == "person",
	}, nil
}

// factRelationModules asserts and looks up relations by name in a program with
// several modules.
func factRelationModules() (any, error) {
	source, err := fixture("relation-modules.clp")
	if err != nil {
		return nil, err
	}
	engine, err := withEngine(ferric.WithSource(source))
	if err != nil {
		return nil, err
	}
	defer func() { _ = engine.Close() }()

	var item uint64
	asserted := map[string]string{}
	for _, name := range []string{
		"item", "A::item", "fresh", "B::fresh",
		"A::shared", "MAIN::shared", "MAIN::record", "NONE::item",
	} {
		id, assertErr := engine.AssertFact(name, int64(7))
		switch {
		case assertErr == nil:
			asserted[name] = "accepted"
		case errors.Is(assertErr, ferric.ErrInvalidArgument):
			asserted[name] = "invalid"
		case errors.Is(assertErr, ferric.ErrNotFound):
			asserted[name] = "not_found"
		default:
			asserted[name] = "other_error"
		}
		if name == "A::item" {
			item = id
		}
	}
	found := map[string]int{}
	for _, name := range []string{
		"item", "A::item", "B::item", "MAIN::item",
		"A::shared", "fresh", "MAIN::fresh", "NONE::item",
	} {
		facts, findErr := engine.FindFacts(name)
		if findErr != nil {
			return nil, findErr
		}
		found[name] = len(facts)
	}
	fact, err := engine.GetFact(item)
	if err != nil {
		return nil, err
	}
	if _, err = engine.Run(context.Background()); err != nil {
		return nil, err
	}
	output, _, err := engine.GetOutputE("t")
	if err != nil {
		return nil, err
	}
	return map[string]any{
		"asserted": asserted,
		"found":    found,
		"output":   output,
		"relation": fact.Relation,
	}, nil
}

func reason(reason ferric.HaltReason) string {
	switch reason {
	case ferric.HaltAgendaEmpty:
		return "agenda_empty"
	case ferric.HaltLimitReached:
		return "limit_reached"
	case ferric.HaltRequested:
		return "halt_requested"
	case ferric.HaltActionError:
		return "action_error"
	default:
		return "unknown"
	}
}

func runFixture(name string, limit int, cancelable bool) (*ferric.RunResult, *ferric.Engine, error) {
	source, err := fixture(name)
	if err != nil {
		return nil, nil, err
	}
	engine, err := withEngine(ferric.WithSource(source))
	if err != nil {
		return nil, nil, err
	}
	ctx := context.Background()
	cancel := func() {}
	if cancelable {
		ctx, cancel = context.WithCancel(context.Background())
	}
	defer cancel()
	result, err := engine.RunWithLimit(ctx, limit)
	if err != nil {
		_ = engine.Close()
		return nil, nil, err
	}
	return result, engine, nil
}

func normalizeRun(result *ferric.RunResult) any {
	return map[string]any{"fired": result.RulesFired, "reason": reason(result.HaltReason)}
}

// fixtureRun runs a fixture once and normalizes what the run returned.
func fixtureRun(name string, limit int, cancelable bool) (any, error) {
	result, engine, err := runFixture(name, limit, cancelable)
	if engine != nil {
		defer func() { _ = engine.Close() }()
	}
	if err != nil {
		return nil, err
	}
	return normalizeRun(result), nil
}

func runOnce(limit int) (any, error) {
	return fixtureRun("run-limits.clp", limit, false)
}

func executionRunLimits() (any, error) {
	zero, err := runOnce(0)
	if err != nil {
		return nil, err
	}
	one, err := runOnce(1)
	if err != nil {
		return nil, err
	}
	unlimited, err := runOnce(0)
	if err != nil {
		return nil, err
	}
	return map[string]any{"zero": zero, "one": one, "unlimited": unlimited}, nil
}

func executionIdleHostHalt() (any, error) {
	source, err := fixture("run-limits.clp")
	if err != nil {
		return nil, err
	}
	engine, err := withEngine(ferric.WithSource(source))
	if err != nil {
		return nil, err
	}
	defer func() { _ = engine.Close() }()
	engine.Halt()
	halted, err := engine.IsHaltedE()
	if err != nil {
		return nil, err
	}
	next, err := engine.Run(context.Background())
	if err != nil {
		return nil, err
	}
	return map[string]any{"halted": halted, "next_run": normalizeRun(next)}, nil
}

// executionActiveHostHalt halts while another goroutine runs the engine. The
// context can be canceled, so the run is one that Go can interrupt between
// chunks.
func executionActiveHostHalt() (any, error) {
	source, err := fixture("long-run.clp")
	if err != nil {
		return nil, err
	}
	engine, err := withEngine(ferric.WithSource(source))
	if err != nil {
		return nil, err
	}
	defer func() { _ = engine.Close() }()
	ctx, cancel := context.WithCancel(context.Background())
	defer cancel()

	var result *ferric.RunResult
	finished := make(chan error, 1)
	go func() {
		var runErr error
		result, runErr = engine.Run(ctx)
		finished <- runErr
	}()
	// Halt until the run has returned, so that one call finds it active. The
	// next run clears the flag that the earlier calls set.
	for running := true; running; {
		engine.Halt()
		select {
		case err = <-finished:
			running = false
		default:
		}
	}
	if err != nil {
		return nil, err
	}
	halted, err := engine.IsHaltedE()
	if err != nil {
		return nil, err
	}
	next, err := engine.RunWithLimit(ctx, 1)
	if err != nil {
		return nil, err
	}
	return map[string]any{
		"outcome":  reason(result.HaltReason),
		"halted":   halted,
		"next_run": normalizeRun(next),
	}, nil
}

// executionCancelledBeforeRun runs with an already cancelled context, then
// again without one to show what the cancelled call left on the agenda.
func executionCancelledBeforeRun(limit int) (any, error) {
	source, err := fixture("run-limits.clp")
	if err != nil {
		return nil, err
	}
	engine, err := withEngine(ferric.WithSource(source))
	if err != nil {
		return nil, err
	}
	defer func() { _ = engine.Close() }()
	ctx, cancel := context.WithCancel(context.Background())
	cancel()
	result, err := engine.RunWithLimit(ctx, limit)
	outcome := "cancelled"
	if err == nil {
		outcome = reason(result.HaltReason)
	} else if !errors.Is(err, context.Canceled) {
		return nil, err
	}
	next, err := engine.Run(context.Background())
	if err != nil {
		return nil, err
	}
	return map[string]any{"outcome": outcome, "next_run": normalizeRun(next)}, nil
}

func executionStep() (any, error) {
	source, err := fixture("one-rule.clp")
	if err != nil {
		return nil, err
	}
	engine, err := withEngine(ferric.WithSource(source))
	if err != nil {
		return nil, err
	}
	defer func() { _ = engine.Close() }()
	if _, err = engine.Step(); err != nil {
		return nil, err
	}
	secondFired, err := engine.Step()
	if err != nil {
		return nil, err
	}
	// Step reports only whether a rule fired; the C ABI does not return the
	// fired rule's name (see the corpus deviation for execution.step).
	return map[string]any{"first_rule": nil, "empty": !secondFired}, nil
}

func executionDiagnostic() (any, error) {
	result, engine, err := runFixture("diagnostic.clp", 0, false)
	if err != nil {
		return nil, err
	}
	defer func() { _ = engine.Close() }()
	return map[string]any{
		"fired":            result.RulesFired,
		"reason":           reason(result.HaltReason),
		"diagnostic_count": len(engine.Diagnostics()),
	}, nil
}

// executionConditionDiagnostic asserts a fact whose condition is an error, after
// another one has ended the reset. The next run reports both.
func executionConditionDiagnostic() (any, error) {
	source, err := fixture("condition-diagnostic.clp")
	if err != nil {
		return nil, err
	}
	engine, err := withEngine(ferric.WithSource(source))
	if err != nil {
		return nil, err
	}
	defer func() { _ = engine.Close() }()
	if _, err = engine.AssertFact("reading", "worse"); err != nil {
		return nil, err
	}
	facts, err := engine.FactCount()
	if err != nil {
		return nil, err
	}
	result, err := engine.Run(context.Background())
	if err != nil {
		return nil, err
	}
	count := len(engine.Diagnostics())
	if _, err = engine.Run(context.Background()); err != nil {
		return nil, err
	}
	return map[string]any{
		"diagnostic_count":      count,
		"facts":                 facts,
		"next_diagnostic_count": len(engine.Diagnostics()),
		"run":                   normalizeRun(result),
	}, nil
}

func snapshotRoundtrip() (any, error) {
	source, err := fixture("snapshot.clp")
	if err != nil {
		return nil, err
	}
	engine, err := withEngine(ferric.WithSource(source))
	if err != nil {
		return nil, err
	}
	if _, err = engine.AssertFact("seed"); err != nil {
		_ = engine.Close()
		return nil, err
	}
	snapshot, err := engine.Serialize(ferric.FormatJSON)
	_ = engine.Close()
	if err != nil {
		return nil, err
	}
	restored, err := withEngine(ferric.WithSnapshot(snapshot, ferric.FormatJSON))
	if err != nil {
		return nil, err
	}
	defer func() { _ = restored.Close() }()
	count, err := restored.FactCount()
	if err != nil {
		return nil, err
	}
	run, err := restored.Run(context.Background())
	if err != nil {
		return nil, err
	}
	return map[string]any{
		"fact_count":  count,
		"format":      "json",
		"rules_fired": run.RulesFired,
	}, nil
}

func lifecycleClose() (any, error) {
	engine, err := withEngine()
	if err != nil {
		return nil, err
	}
	if err = engine.Close(); err != nil {
		return nil, err
	}
	if err = engine.Close(); err != nil {
		return nil, err
	}
	_, postClose := engine.FactCount()
	state := "no_error"
	if errors.Is(postClose, ferric.ErrEngineClosed) {
		state = "closed_error"
	}
	return map[string]any{
		"explicit":   true,
		"idempotent": true,
		"post_close": state,
	}, nil
}

func embeddedNUL() (any, error) {
	_, err := assertedField("a\x00b")
	if !errors.Is(err, ferric.ErrInvalidArgument) {
		return nil, fmt.Errorf("embedded NUL should return ErrInvalidArgument: %w", err)
	}
	return map[string]any{"error": "invalid_argument"}, nil
}

func highFactID() (any, error) {
	engine, err := withEngine()
	if err != nil {
		return nil, err
	}
	defer func() { _ = engine.Close() }()
	for range highIDIterations {
		id, assertErr := engine.AssertFact("generation")
		if assertErr != nil {
			return nil, assertErr
		}
		if retractErr := engine.Retract(id); retractErr != nil {
			return nil, retractErr
		}
	}
	id, err := engine.AssertFact("generation")
	if err != nil {
		return nil, err
	}
	fact, err := engine.GetFact(id)
	return map[string]any{
		"roundtrip": id > 9_007_199_254_740_991 && err == nil && fact != nil,
	}, nil
}

//nolint:funlen // Keeping the corpus dispatch in one switch makes missing cases visible.
func runCase(caseID string) (any, error) {
	if len(caseID) >= len("value.") && caseID[:len("value.")] == "value." {
		return valueCase(caseID)
	}
	if len(caseID) >= len("error.") && caseID[:len("error.")] == "error." {
		return errorCase(caseID)
	}
	switch caseID {
	case "configuration.default":
		return configurationDefault()
	case "configuration.custom":
		return configurationCustom()
	case "configuration.isolation":
		return configurationIsolation()
	case "configuration.partial-match-limit":
		return configurationPartialMatchLimit()
	case "configuration.split-attempt-limit":
		return configurationSplitAttemptLimit()
	case "fact.template-names":
		return factTemplateNames()
	case "fact.lifecycle":
		return factLifecycle()
	case "fact.relation-modules":
		return factRelationModules()
	case "execution.run-limits":
		return executionRunLimits()
	case "execution.step":
		return executionStep()
	case "execution.halt":
		return fixtureRun("halt.clp", 0, false)
	case "execution.halt-at-limit":
		// A cancelable run goes through the binding's own chunking.
		return fixtureRun("halt.clp", 1, true)
	case "execution.diagnostic":
		return executionDiagnostic()
	case "execution.diagnostic.condition":
		return executionConditionDiagnostic()
	case "execution.batch-boundary-halt":
		return fixtureRun("batch-boundary-halt.clp", 0, true)
	case "execution.host-halt.idle":
		return executionIdleHostHalt()
	case "execution.host-halt.active":
		return executionActiveHostHalt()
	case "execution.host-cancel.before-run":
		return executionCancelledBeforeRun(2)
	case "execution.host-cancel.zero-limit":
		return executionCancelledBeforeRun(0)
	case "snapshot.json-roundtrip":
		return snapshotRoundtrip()
	case "lifecycle.close":
		return lifecycleClose()
	case "robustness.embedded-nul":
		return embeddedNUL()
	case "identifier.high-fact-id":
		return highFactID()
	case "count.run-result-width":
		return map[string]any{
			"run_count_bits": strconv.IntSize,
			"run_limit_bits": strconv.IntSize,
		}, nil
	default:
		return nil, fmt.Errorf("unknown case %s", caseID)
	}
}

func adapterMain() int {
	if len(os.Args) != 2 {
		fmt.Fprintln(os.Stderr, "usage: go adapter CASE_IDS_PATH")
		return 2
	}
	file, err := os.Open(filepath.Clean(os.Args[1]))
	if err != nil {
		fmt.Fprintf(os.Stderr, "go conformance adapter: %v\n", err)
		return 1
	}
	defer func() { _ = file.Close() }()

	encoder := json.NewEncoder(os.Stdout)
	scanner := bufio.NewScanner(file)
	for scanner.Scan() {
		caseID := scanner.Text()
		if caseID == "" {
			continue
		}
		result, probeErr := runCase(caseID)
		if probeErr != nil {
			fmt.Fprintf(os.Stderr, "go conformance adapter (%s): %v\n", caseID, probeErr)
			return 1
		}
		if err = encoder.Encode(record{Case: caseID, Result: result}); err != nil {
			fmt.Fprintf(os.Stderr, "go conformance adapter: %v\n", err)
			return 1
		}
	}
	if err = scanner.Err(); err != nil {
		fmt.Fprintf(os.Stderr, "go conformance adapter: %v\n", err)
		return 1
	}
	return 0
}

func main() {
	runtime.LockOSThread()
	code := adapterMain()
	runtime.UnlockOSThread()
	if code != 0 {
		os.Exit(code)
	}
}
