package ferric

import (
	"context"
	"errors"
	"math"
	"strings"
	"testing"
	"time"
)

func TestSnapshotOptionsRejectAmbiguousConstruction(t *testing.T) {
	cases := []struct {
		name string
		opts []EngineOption
	}{
		{"nil", []EngineOption{WithSnapshot(nil, FormatCBOR)}},
		{"empty", []EngineOption{WithSnapshot([]byte{}, FormatCBOR)}},
		{"source", []EngineOption{WithSource("(ready)"), WithSnapshot([]byte{1}, FormatCBOR)}},
		{"empty-source", []EngineOption{WithSnapshot([]byte{1}, FormatCBOR), WithSource("")}},
		{"strategy", []EngineOption{WithSnapshot([]byte{1}, FormatCBOR), WithStrategy(StrategyDepth)}},
		{"encoding", []EngineOption{WithEncoding(EncodingUTF8), WithSnapshot([]byte{1}, FormatCBOR)}},
		{"depth", []EngineOption{WithSnapshot([]byte{1}, FormatCBOR), WithMaxCallDepth(64)}},
	}
	for _, tc := range cases {
		t.Run(tc.name, func(t *testing.T) {
			calls := recordEngineConstructors(t)
			_, err := NewEngine(tc.opts...)
			var invalid *InvalidArgumentError
			if !errors.Is(err, ErrInvalidArgument) || !errors.As(err, &invalid) {
				t.Fatalf("error = %v, want typed invalid argument", err)
			}
			if len(*calls) != 0 {
				t.Fatalf("native constructors called before validation: %v", *calls)
			}
		})
	}
}

func TestSnapshotWithoutOverridesRetainsSavedStrategy(t *testing.T) {
	e, err := NewEngine(WithStrategy(StrategyBreadth), WithSource(`
		(deffacts seeds (item 1) (item 2))
		(defrule emit (item ?n) => (printout t ?n))
	`))
	mustNoError(t, err)
	defer mustClose(t, e)
	data, err := e.Serialize(FormatCBOR)
	mustNoError(t, err)
	restored, err := NewEngine(WithSnapshot(data, FormatCBOR))
	mustNoError(t, err)
	defer mustClose(t, restored)
	result, err := restored.Run(context.Background())
	mustNoError(t, err)
	output, ok := restored.GetOutput("t")
	if result.RulesFired != 2 || !ok || output != "12" {
		t.Fatalf("restored breadth run = %+v, output %q (present %t)", result, output, ok)
	}
}

const boundedRunSource = `(deffacts seeds (item 1) (item 2) (item 3))
(defrule consume (item ?n) => (printout t ?n))`

func TestRunLimitRejectsNegative(t *testing.T) {
	e, err := NewEngine(WithSource(boundedRunSource))
	mustNoError(t, err)
	defer mustClose(t, e)
	for _, limit := range []int{-1, math.MinInt} {
		result, err := e.RunWithLimit(context.Background(), limit)
		var invalid *InvalidArgumentError
		if result != nil || !errors.As(err, &invalid) {
			t.Fatalf("limit %d = (%+v, %v), want nil invalid argument", limit, result, err)
		}
	}
	// Rejected calls must leave the pending work intact.
	result, err := e.RunWithLimit(context.Background(), 0)
	mustNoError(t, err)
	if result.RulesFired != 3 {
		t.Fatalf("rejected run changed agenda: %+v", result)
	}
	for _, limit := range []int{1, math.MaxInt} {
		mustNoError(t, e.Reset())
		result, err := e.RunWithLimit(context.Background(), limit)
		mustNoError(t, err)
		if want := min(limit, 3); result.RulesFired != want {
			t.Fatalf("limit %d fired %d, want %d", limit, result.RulesFired, want)
		}
	}
}

func TestRawNegativeRunLimitDoesNotWaitForEngineAdmission(t *testing.T) {
	e, err := NewEngine()
	mustNoError(t, err)
	defer mustClose(t, e)
	e.lifecycle.Lock()
	defer e.lifecycle.Unlock()
	result := make(chan error, 1)
	go func() { _, err := e.RunWithLimit(context.Background(), -1); result <- err }()
	select {
	case err := <-result:
		if !errors.Is(err, ErrInvalidArgument) {
			t.Fatalf("error = %v, want invalid argument", err)
		}
	case <-time.After(time.Second):
		t.Fatal("invalid raw run waited for engine admission")
	}
}

func TestMaxPartialMatchesStopsTheEngineUntilAReset(t *testing.T) {
	e, err := NewEngine(WithSource("(defrule pair (a ?) (b ?) =>)"), WithMaxPartialMatches(4))
	mustNoError(t, err)
	defer mustClose(t, e)
	for value := int64(1); value <= 2; value++ {
		_, err = e.AssertFact("a", value)
		mustNoError(t, err)
	}
	_, assertErr := e.AssertFact("b", int64(1))
	_, runErr := e.Run(context.Background())
	for _, err := range []error{assertErr, runErr, e.Load("(defrule other =>)")} {
		var limit *ResourceLimitError
		if !errors.Is(err, ErrResourceLimit) || !errors.As(err, &limit) {
			t.Fatalf("error = %v, want ErrResourceLimit", err)
		}
	}
	mustNoError(t, e.Reset())
	for _, relation := range []string{"a", "b"} {
		_, err = e.AssertFact(relation, int64(1))
		mustNoError(t, err)
	}
	result, err := e.Run(context.Background())
	mustNoError(t, err)
	if result.RulesFired != 1 {
		t.Fatalf("fired %d after a reset, want 1", result.RulesFired)
	}
}

func TestMaxSplitAttemptsStopsAHopelessMatch(t *testing.T) {
	slow := "(defrule slow (seq $?c0 $?c1 $?c2 $?c3 $?c4 $?c5 $?c6 $?c7 $?c8 $?c9 $?c10 $?c11 x $?c0 z) =>)"
	fact := "(seq " + strings.Repeat("1 ", 32) + "x y z)"
	e, err := NewEngine(
		WithSource(slow+" (defrule quick (seq x $?) =>)"),
		WithMaxSplitAttempts(1000),
	)
	mustNoError(t, err)
	defer mustClose(t, e)
	loadErr := e.Load("(assert " + fact + ")")
	_, runErr := e.Run(context.Background())
	for _, err := range []error{loadErr, runErr} {
		var limit *ResourceLimitError
		if !errors.As(err, &limit) || !strings.Contains(limit.Message, "1000 split attempts") {
			t.Fatalf("error = %v, want ErrResourceLimit", err)
		}
	}
	mustNoError(t, e.Reset())
	// Each call counts for itself.
	for value := range int64(200) {
		_, err = e.AssertFact("seq", Symbol("x"), value)
		mustNoError(t, err)
	}
	result, err := e.Run(context.Background())
	mustNoError(t, err)
	if result.RulesFired != 200 {
		t.Fatalf("fired %d, want 200", result.RulesFired)
	}

	for name, source := range map[string]string{
		"load":  "(assert " + fact + ") " + slow,
		"reset": "(deffacts d " + fact + ") " + slow,
	} {
		_, err := NewEngine(WithSource(source), WithMaxSplitAttempts(1000))
		if !errors.Is(err, ErrResourceLimit) {
			t.Fatalf("%s: error = %T %v, want ErrResourceLimit", name, err, err)
		}
	}
}

func TestNewEngineFromSourceReportsTheLimitOnPartialMatches(t *testing.T) {
	facts := "(a 1) (a 2) (a 3) (b 1) (b 2) (b 3)"
	rule := "(defrule cross (a ?) (b ?) =>)"
	for name, source := range map[string]string{
		"load":          "(assert " + facts + ") " + rule,
		"reset":         "(deffacts d " + facts + ") " + rule,
		"mixed":         "(defrule bad => (nofn)) (assert " + facts + ") " + rule,
		"in-expression": rule + " (deffunction f () (assert " + facts + ") 1) (assert (c (f)))",
	} {
		t.Run(name, func(t *testing.T) {
			_, err := NewEngine(WithSource(source), WithMaxPartialMatches(4))
			var limit *ResourceLimitError
			if !errors.Is(err, ErrResourceLimit) || !errors.As(err, &limit) {
				t.Fatalf("error = %T %v, want ErrResourceLimit", err, err)
			}
			e, err := NewEngine(WithMaxPartialMatches(4))
			mustNoError(t, err)
			defer mustClose(t, e)
			err = e.Load(source)
			if err == nil {
				err = e.Reset()
			}
			if !errors.Is(err, ErrResourceLimit) {
				t.Fatalf("error = %T %v, want ErrResourceLimit", err, err)
			}
		})
	}

	_, err := NewEngine(WithSource("(defrule bad => (nofn))"), WithMaxPartialMatches(4))
	if !errors.Is(err, ErrCompile) || !strings.Contains(err.Error(), "nofn") {
		t.Fatalf("error = %T %v, want ErrCompile", err, err)
	}
	e, err := NewEngine(WithSource("(deffacts d (a 1)) (defrule once (a ?) =>)"), WithMaxPartialMatches(4))
	mustNoError(t, err)
	defer mustClose(t, e)
	result, err := e.Run(context.Background())
	mustNoError(t, err)
	if result.RulesFired != 1 {
		t.Fatalf("fired %d, want 1", result.RulesFired)
	}
}
