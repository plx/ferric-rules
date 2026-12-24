package ferric

import (
	"errors"
	"reflect"
	"slices"
	"strings"
	"testing"

	"github.com/plx/ferric-rules/bindings/go/internal/ffi"
)

//nolint:funlen // The ordered failure sequence is the regression contract.
func TestEngineErrorsDescribeCurrentOperation(t *testing.T) {
	lockThread(t)

	first, err := NewEngine(WithEncoding(EncodingASCII))
	if err != nil {
		t.Fatal(err)
	}
	defer mustClose(t, first)

	second, err := NewEngine()
	if err != nil {
		t.Fatal(err)
	}
	defer mustClose(t, second)

	err = first.Load(`(defrule retained-first`)
	var firstParse *ParseError
	if !errors.As(err, &firstParse) {
		t.Fatalf("first Load error = %T %v, want *ParseError", err, err)
	}
	firstParseMessage := assertCurrentErrorDetails(
		t, err, ErrParse, ffi.ErrParseError, firstParse.FerricError, "", nil, nil,
	)

	err = second.Load(`)`)
	var secondParse *ParseError
	if !errors.As(err, &secondParse) {
		t.Fatalf("second Load error = %T %v, want *ParseError", err, err)
	}
	secondParseMessage := assertCurrentErrorDetails(
		t,
		err,
		ErrParse,
		ffi.ErrParseError,
		secondParse.FerricError,
		"",
		nil,
		[]string{firstParseMessage},
	)
	staleMessages := make([]string, 0, 6)
	staleMessages = append(staleMessages, firstParseMessage, secondParseMessage)

	const missingFactID = ^uint64(0)
	_, err = first.GetFact(missingFactID)
	var missingFact *NotFoundError
	if !errors.As(err, &missingFact) {
		t.Fatalf("GetFact error = %T %v, want *NotFoundError", err, err)
	}
	missingFactMessage := assertCurrentErrorDetails(
		t,
		err,
		ErrNotFound,
		ffi.ErrNotFound,
		missingFact.FerricError,
		"fact not found: 18446744073709551615",
		nil,
		staleMessages,
	)
	staleMessages = append(staleMessages, missingFactMessage)

	// A relation name is an ordered-fact lookup key, not a registered
	// construct. A missing relation therefore succeeds with an empty result.
	facts, err := second.FindFacts("missing-relation")
	if err != nil {
		t.Fatalf("FindFacts for a missing relation returned an error: %v", err)
	}
	if len(facts) != 0 {
		t.Fatalf("FindFacts for a missing relation returned %d facts, want 0", len(facts))
	}

	_, err = second.AssertTemplate("missing-template-current", nil)
	var missingTemplate *NotFoundError
	if !errors.As(err, &missingTemplate) {
		t.Fatalf("AssertTemplate error = %T %v, want *NotFoundError", err, err)
	}
	missingTemplateMessage := assertCurrentErrorDetails(
		t,
		err,
		ErrNotFound,
		ffi.ErrNotFound,
		missingTemplate.FerricError,
		"",
		[]string{"template not found", "missing-template-current"},
		staleMessages,
	)
	staleMessages = append(staleMessages, missingTemplateMessage)

	_, err = first.AssertFact("non-ascii-☃")
	var invalidArgument *InvalidArgumentError
	if !errors.As(err, &invalidArgument) {
		t.Fatalf("AssertFact error = %T %v, want *InvalidArgumentError", err, err)
	}
	invalidArgumentMessage := assertCurrentErrorDetails(
		t,
		err,
		ErrInvalidArgument,
		ffi.ErrInvalidArgument,
		invalidArgument.FerricError,
		"",
		[]string{"encoding error", "non-ASCII symbol", "non-ascii-☃"},
		staleMessages,
	)
	staleMessages = append(staleMessages, invalidArgumentMessage)

	_, err = NewEngine(WithSnapshot([]byte("not-a-ferric-snapshot"), FormatCBOR))
	var serialization *SerializationError
	if !errors.As(err, &serialization) {
		t.Fatalf("corrupt snapshot error = %T %v, want *SerializationError", err, err)
	}
	serializationMessage := assertCurrentErrorDetails(
		t,
		err,
		ErrSerialization,
		ffi.ErrSerializationError,
		serialization.FerricError,
		"",
		[]string{"legacy raw snapshots are unsupported"},
		staleMessages,
	)
	staleMessages = append(staleMessages, serializationMessage)

	// A positive capacity makes this distinguishable from a nil slice while
	// retaining the empty payload that fails before the native deserializer.
	emptySnapshot := make([]byte, 0, 1)
	_, err = NewEngine(WithSnapshot(emptySnapshot, FormatCBOR))
	var emptySnapshotError *InvalidArgumentError
	if !errors.As(err, &emptySnapshotError) {
		t.Fatalf("empty snapshot error = %T %v, want *InvalidArgumentError", err, err)
	}
	assertCurrentErrorDetails(
		t,
		err,
		ErrInvalidArgument,
		ffi.ErrInvalidArgument,
		emptySnapshotError.FerricError,
		"snapshot data is empty",
		nil,
		staleMessages,
	)
}

func assertCurrentErrorDetails(
	t *testing.T,
	err error,
	sentinel error,
	code ffi.ErrorCode,
	details FerricError,
	exactMessage string,
	messageFragments []string,
	staleMessages []string,
) string {
	t.Helper()

	if !errors.Is(err, sentinel) {
		t.Fatalf("error = %v, want errors.Is(_, %v)", err, sentinel)
	}
	if details.Code != int(code) {
		t.Fatalf("error code = %d, want %d", details.Code, code)
	}
	if details.Message == "" {
		t.Fatal("error message is empty")
	}
	if err.Error() != "ferric: "+details.Message {
		t.Fatalf("error text = %q, want %q", err.Error(), "ferric: "+details.Message)
	}
	if exactMessage != "" && details.Message != exactMessage {
		t.Fatalf("error message = %q, want %q", details.Message, exactMessage)
	}
	for _, fragment := range messageFragments {
		if !strings.Contains(details.Message, fragment) {
			t.Fatalf("error message = %q, want fragment %q", details.Message, fragment)
		}
	}
	for _, stale := range staleMessages {
		if stale != "" && strings.Contains(details.Message, stale) {
			t.Fatalf("current error message %q retained prior text %q", details.Message, stale)
		}
	}

	return details.Message
}

// NewEngine(WithSource) classifies a failure the way the separate Load and
// Reset calls do, instead of reporting every one as a ParseError.
func TestNewEngineSourceErrorsMatchSeparateCalls(t *testing.T) {
	cases := []struct {
		name     string
		source   string
		sentinel error
		code     ffi.ErrorCode
	}{
		{"syntax", `(defrule unclosed`, ErrParse, ffi.ErrParseError},
		{"compile", `(defrule r => (no-such-function))`, ErrCompile, ffi.ErrCompileError},
		{"defglobal initializer at load", `(defglobal ?*g* = (/ 1 0))`, ErrCompile, ffi.ErrCompileError},
		{
			// The load evaluates (inverse) with ?*g* = 1, and the reset with 0.
			"defglobal initializer at reset", `
				(defglobal ?*g* = 1)
				(deffunction inverse () (/ 1 ?*g*))
				(defglobal ?*h* = (inverse))
				(defglobal ?*g* = 0)`,
			ErrRuntime, ffi.ErrRuntimeError,
		},
		{"deffacts at reset", `(deffacts d (a (/ 1 0)))`, ErrRuntime, ffi.ErrRuntimeError},
	}
	configs := map[string][]EngineOption{
		"default":    nil,
		"configured": {WithStrategy(StrategyBreadth)},
	}
	for _, tc := range cases {
		for name, opts := range configs {
			t.Run(tc.name+"/"+name, func(t *testing.T) {
				separate, err := NewEngine(opts...)
				mustNoError(t, err)
				defer mustClose(t, separate)
				want := separate.Load(tc.source)
				if want == nil {
					want = separate.Reset()
				}

				engine, got := NewEngine(append([]EngineOption{WithSource(tc.source)}, opts...)...)
				if engine != nil {
					mustClose(t, engine)
					t.Fatal("NewEngine accepted a source that fails to load or reset")
				}
				if !errors.Is(got, tc.sentinel) {
					t.Fatalf("NewEngine error = %T %v, want %v", got, got, tc.sentinel)
				}
				// Equal concrete types, codes and messages.
				if !reflect.DeepEqual(got, want) {
					t.Fatalf("NewEngine error = %#v, separate calls = %#v", got, want)
				}
				if code := errorCode(got); code != int(tc.code) {
					t.Fatalf("NewEngine error code = %d, want %d", code, tc.code)
				}
			})
		}
	}
}

func TestNewEngineFreesTheEngineWhenItsSourceFails(t *testing.T) {
	for _, source := range []string{`(defrule unclosed`, `(deffacts d (a (/ 1 0)))`} {
		withFFIHooks(t)
		var created, freed []ffi.EngineHandle
		ffiEngineNew = func() ffi.EngineHandle {
			handle := ffi.EngineNew()
			created = append(created, handle)
			return handle
		}
		ffiEngineFree = func(handle ffi.EngineHandle) ffi.ErrorCode {
			freed = append(freed, handle)
			return ffi.EngineFree(handle)
		}
		if _, err := NewEngine(WithSource(source)); err == nil {
			t.Fatalf("NewEngine accepted %q", source)
		}
		if len(created) != 1 || !slices.Equal(created, freed) {
			t.Fatalf("created %v, freed %v; want the one engine freed once", created, freed)
		}
	}
}

func errorCode(err error) int {
	var parse *ParseError
	var compile *CompileError
	var runtimeError *RuntimeError
	switch {
	case errors.As(err, &parse):
		return parse.Code
	case errors.As(err, &compile):
		return compile.Code
	case errors.As(err, &runtimeError):
		return runtimeError.Code
	default:
		return 0
	}
}
