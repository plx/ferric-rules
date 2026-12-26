package ferric

import (
	"context"
	"errors"
	"fmt"
	"os"
	"path/filepath"
	"runtime"
	"sync"

	"github.com/plx/ferric-rules/bindings/go/internal/ffi"
)

var (
	errIntOverflow = errors.New("ferric: integer overflow")
	errNilContext  = errors.New("ferric: nil context")
)

func validateCStringArgument(argument, value string) error {
	if err := ffi.ValidateCString(argument, value); err != nil {
		return &InvalidArgumentError{FerricError{
			Code:    int(ffi.ErrInvalidArgument),
			Message: err.Error(),
		}}
	}
	return nil
}

func validateRunLimit(limit int) error {
	if limit < 0 {
		return invalidArgument(fmt.Sprintf("run limit must be zero (unlimited) or positive, got %d", limit))
	}
	return nil
}

// runBatchSize bounds the number of rule firings between host-side
// cancellation checks in a chunked run.
const runBatchSize = 100

// Engine wraps a single ferric rules engine instance.
//
// Methods serialize native access and may be called from different goroutines.
// Close waits for an admitted operation and destroys native state exactly once.
//
// Engine implements io.Closer. Always defer Close() after creation.
// An Engine must not be copied after first use.
type Engine struct {
	lifecycle sync.Mutex
	handle    ffi.EngineHandle
	closed    bool
}

// NewEngine creates an engine that supports serialized goroutine transfer.
func NewEngine(opts ...EngineOption) (*Engine, error) {
	// A constructor failure has only a thread-local native diagnostic. Keep
	// construction and its immediate error copy on one OS thread.
	runtime.LockOSThread()
	defer runtime.UnlockOSThread()

	cfg := defaultEngineConfig()
	for _, opt := range opts {
		opt(&cfg)
	}

	if err := cfg.validateInputs(); err != nil {
		return nil, err
	}
	// Validate accepted configuration before any native constructor.
	config, err := makeConfig(&cfg)
	if err != nil {
		return nil, err
	}

	var h ffi.EngineHandle

	if cfg.hasSnapshot() {
		// Deserialize from snapshot — skips parse/compile.
		ffiFormat, err := formatToFFI(cfg.snapshotFormat)
		if err != nil {
			return nil, err
		}
		var rc ffi.ErrorCode
		h, rc = ffiEngineDeserializeAs(cfg.snapshot, ffiFormat)
		if rc != ffi.ErrOK {
			return nil, errorFromFFI(rc, nil)
		}
		if h == nil {
			return nil, &FerricError{Message: "failed to create engine from snapshot"}
		}
	} else {
		if cfg.hasSource() {
			// Source text that cannot cross the C boundary is rejected before
			// any native allocation.
			if err := validateCStringArgument("source", cfg.source); err != nil {
				return nil, err
			}
		}
		if cfg.hasEngineConfig() {
			h = ffiEngineNewWithConfig(config)
		} else {
			h = ffiEngineNew()
		}
		if h == nil {
			return nil, &FerricError{Message: "failed to create engine"}
		}
		if cfg.hasSource() {
			if err := loadInitialSource(h, cfg.source); err != nil {
				return nil, err
			}
		}
	}

	e := &Engine{handle: h}
	runtime.SetFinalizer(e, finalizeEngine)
	return e, nil
}

// loadInitialSource loads and resets a new engine. It makes the calls that
// return an error code rather than the C constructors that take a source, which
// report every failure as NULL, so that NewEngine and Engine.Load classify the
// same failure alike. On failure it frees the engine.
func loadInitialSource(handle ffi.EngineHandle, source string) error {
	rc := ffiEngineLoadString(handle, source)
	if rc == ffi.ErrOK {
		rc = ffiEngineReset(handle)
	}
	if rc == ffi.ErrOK {
		return nil
	}
	// The message belongs to the engine, so copy it before the engine is freed.
	err := errorFromFFI(rc, handle)
	ffiEngineFree(handle)
	return err
}

func finalizeEngine(e *Engine) {
	_, _ = e.closeWith(ffiEngineFreeUnchecked)
}

// NewEngineFromFile creates a new engine by deserializing a snapshot from the
// given file path. The format must match the one used during serialization.
// The same restrictions as WithSnapshot apply to additional options.
func NewEngineFromFile(path string, format Format, opts ...EngineOption) (*Engine, error) {
	data, err := os.ReadFile(filepath.Clean(path)) // #nosec G304 -- caller-controlled path
	if err != nil {
		return nil, fmt.Errorf("ferric: reading snapshot file: %w", err)
	}
	combined := append([]EngineOption{WithSnapshot(data, format)}, opts...)
	return NewEngine(combined...)
}

func makeConfig(cfg *engineConfig) (*ffi.Config, error) {
	encoding, err := toFFIStringEncoding(cfg.encoding)
	if err != nil {
		return nil, err
	}
	strategy, err := toFFIConflictStrategy(cfg.strategy)
	if err != nil {
		return nil, err
	}
	maxCallDepth, err := intToUintptr(cfg.maxCallDepth)
	if err != nil {
		return nil, err
	}

	if cfg.maxPartialMatchesSet && cfg.maxPartialMatches < 1 {
		return nil, invalidArgument("maximum partial matches must be positive")
	}
	maxPartialMatches, err := intToUintptr(cfg.maxPartialMatches)
	if err != nil {
		return nil, err
	}

	if cfg.maxSplitAttemptsSet && cfg.maxSplitAttempts < 1 {
		return nil, invalidArgument("maximum split attempts must be positive")
	}
	maxSplitAttempts, err := intToUintptr(cfg.maxSplitAttempts)
	if err != nil {
		return nil, err
	}

	return ffi.MakeConfig(encoding, strategy, maxCallDepth, maxPartialMatches, maxSplitAttempts), nil
}

func toFFIStringEncoding(e Encoding) (ffi.StringEncoding, error) {
	switch e {
	case EncodingASCII:
		return ffi.StringEncodingASCII, nil
	case EncodingUTF8:
		return ffi.StringEncodingUTF8, nil
	case EncodingASCIISymbolsUTF8Strings:
		return ffi.StringEncodingASCIISymbolsUTF8Strings, nil
	default:
		return 0, fmt.Errorf("%w: unsupported encoding %d", ErrInvalidArgument, e)
	}
}

func toFFIConflictStrategy(s Strategy) (ffi.ConflictStrategy, error) {
	switch s {
	case StrategyDepth:
		return ffi.ConflictStrategyDepth, nil
	case StrategyBreadth:
		return ffi.ConflictStrategyBreadth, nil
	case StrategyLEX:
		return ffi.ConflictStrategyLEX, nil
	case StrategyMEA:
		return ffi.ConflictStrategyMEA, nil
	default:
		return 0, fmt.Errorf("%w: unsupported conflict strategy %d", ErrInvalidArgument, s)
	}
}

func intToUintptr(n int) (uintptr, error) {
	if n < 0 {
		return 0, fmt.Errorf("%w: negative max call depth %d", ErrInvalidArgument, n)
	}
	return uintptr(n), nil
}

func uint64ToInt(n uint64) (int, error) {
	maxInt := uint64(^uint(0) >> 1)
	if n > maxInt {
		return 0, fmt.Errorf("%w: uint64 value %d exceeds int", errIntOverflow, n)
	}
	return int(n), nil
}

func uintptrToInt(n uintptr) (int, error) {
	maxInt := uintptr(^uint(0) >> 1)
	if n > maxInt {
		return 0, fmt.Errorf("%w: uintptr value %d exceeds int", errIntOverflow, n)
	}
	return int(n), nil
}

func clampUintptrToInt(n uintptr) int {
	maxInt := uintptr(^uint(0) >> 1)
	if n > maxInt {
		return int(maxInt)
	}
	return int(n)
}

// Close frees the engine. Implements io.Closer.
func (e *Engine) Close() error {
	closed, err := e.closeWith(ffiEngineFree)
	if err != nil {
		return err
	}
	if closed {
		runtime.SetFinalizer(e, nil)
	}
	return nil
}

// closeWith serializes explicit and finalizer cleanup. The handle becomes nil
// only after the native free succeeds, so a rejected Close remains
// retryable while successful cleanup is published exactly once.
func (e *Engine) closeWith(free func(ffi.EngineHandle) ffi.ErrorCode) (bool, error) {
	e.lifecycle.Lock()
	defer e.lifecycle.Unlock()

	if e.closed {
		return false, nil
	}
	rc := free(e.handle)
	if rc != ffi.ErrOK {
		return false, errorFromFFI(rc, e.handle)
	}
	e.handle = nil
	e.closed = true
	return true, nil
}

// leaseHandle serializes a complete native operation, including result and
// error-message copies, and prevents Close from freeing its handle.
func (e *Engine) leaseHandle() (ffi.EngineHandle, func(), error) {
	e.lifecycle.Lock()
	if e.closed {
		e.lifecycle.Unlock()
		return nil, nil, ErrEngineClosed
	}
	return e.handle, e.lifecycle.Unlock, nil
}

// --- Loading ---

// Load loads CLIPS source into the engine.
func (e *Engine) Load(source string) error {
	handle, release, err := e.leaseHandle()
	if err != nil {
		return err
	}
	defer release()
	if err = validateCStringArgument("source", source); err != nil {
		return err
	}

	rc := ffiEngineLoadString(handle, source)
	if rc != ffi.ErrOK {
		return errorFromFFI(rc, handle)
	}
	return nil
}

// --- Fact Operations ---

// AssertString asserts a fact from a CLIPS source string
// (e.g., "(assert (color red))").
func (e *Engine) AssertString(source string) (uint64, error) {
	handle, release, err := e.leaseHandle()
	if err != nil {
		return 0, err
	}
	defer release()
	if err = validateCStringArgument("source", source); err != nil {
		return 0, err
	}

	id, rc := ffiEngineAssertString(handle, source)
	if rc != ffi.ErrOK {
		return 0, errorFromFFI(rc, handle)
	}
	return id, nil
}

// AssertFact asserts an ordered fact with the given relation and fields.
// It uses the relation of that name which the current module has or imports, or
// else a new one of the current module; "A::name" is the relation of module A.
// The name of a deftemplate that the module sees, and a plain name of which the
// current module sees no relation while another module has one, return
// ErrInvalidArgument, and an unknown module ErrNotFound. Reset makes MAIN current.
// Slice values are recursively copied into temporary Ferric-owned multifields;
// the Go inputs remain caller-owned and are not retained by Ferric. Nested
// slices deeper than 128 levels return ErrInvalidArgument.
func (e *Engine) AssertFact(relation string, fields ...any) (uint64, error) {
	handle, release, err := e.leaseHandle()
	if err != nil {
		return 0, err
	}
	defer release()
	if err = validateCStringArgument("relation", relation); err != nil {
		return 0, err
	}

	vals := make([]ffi.Value, len(fields))
	defer func() {
		for i := range vals {
			ffiValueFree(&vals[i])
		}
	}()
	for i, f := range fields {
		v, conversionErr := goToFFIValueAtPath(f, fmt.Sprintf("fields[%d]", i), 0)
		if conversionErr != nil {
			return 0, conversionErr
		}
		vals[i] = v
	}

	id, rc := ffiEngineAssertOrdered(handle, relation, vals)
	if rc != ffi.ErrOK {
		return 0, errorFromFFI(rc, handle)
	}
	return id, nil
}

// AssertTemplate asserts a template fact with named slot values.
// "A::name" is the template of module A, however it was declared. A plain name
// is the template that was declared with it, or else the one that the current module
// sees (see docs/host-api.md).
// Slice values are recursively copied into temporary Ferric-owned multifields;
// the Go inputs remain caller-owned and are not retained by Ferric. Nested
// slices deeper than 128 levels return ErrInvalidArgument.
func (e *Engine) AssertTemplate(templateName string, slots map[string]any) (uint64, error) {
	handle, release, err := e.leaseHandle()
	if err != nil {
		return 0, err
	}
	defer release()
	if err = validateCStringArgument("template name", templateName); err != nil {
		return 0, err
	}

	names := make([]string, 0, len(slots))
	vals := make([]ffi.Value, 0, len(slots))
	defer func() {
		for i := range vals {
			ffiValueFree(&vals[i])
		}
	}()
	for k, v := range slots {
		if err = validateCStringArgument(fmt.Sprintf("slot name %q", k), k); err != nil {
			return 0, err
		}
		fv, conversionErr := goToFFIValueAtPath(v, fmt.Sprintf("slots[%q]", k), 0)
		if conversionErr != nil {
			return 0, conversionErr
		}
		names = append(names, k)
		vals = append(vals, fv)
	}

	id, rc := ffiEngineAssertTemplate(handle, templateName, names, vals)
	if rc != ffi.ErrOK {
		return 0, errorFromFFI(rc, handle)
	}
	return id, nil
}

// Retract removes a fact by its ID.
func (e *Engine) Retract(factID uint64) error {
	handle, release, err := e.leaseHandle()
	if err != nil {
		return err
	}
	defer release()

	rc := ffiEngineRetract(handle, factID)
	if rc != ffi.ErrOK {
		return errorFromFFI(rc, handle)
	}
	return nil
}

// GetFact returns a snapshot of a single fact.
func (e *Engine) GetFact(factID uint64) (*Fact, error) {
	handle, release, err := e.leaseHandle()
	if err != nil {
		return nil, err
	}
	defer release()

	return e.buildFact(handle, factID)
}

// Facts returns snapshots of all user-visible facts.
func (e *Engine) Facts() ([]Fact, error) {
	handle, release, err := e.leaseHandle()
	if err != nil {
		return nil, err
	}
	defer release()

	ids, rc := ffiEngineFactIDs(handle)
	if rc != ffi.ErrOK {
		return nil, errorFromFFI(rc, handle)
	}
	return e.buildFacts(handle, ids)
}

func (e *Engine) buildFacts(handle ffi.EngineHandle, ids []uint64) ([]Fact, error) {
	facts := make([]Fact, 0, len(ids))
	for _, id := range ids {
		f, err := e.buildFact(handle, id)
		if err != nil {
			return nil, err
		}
		facts = append(facts, *f)
	}
	return facts, nil
}

// FindFacts returns snapshots of the ordered facts with the given relation
// name in all modules, or for "A::name" of those in module A. The order is
// unspecified.
func (e *Engine) FindFacts(relation string) ([]Fact, error) {
	handle, release, err := e.leaseHandle()
	if err != nil {
		return nil, err
	}
	defer release()
	if err = validateCStringArgument("relation", relation); err != nil {
		return nil, err
	}

	ids, rc := ffiEngineFindFactIDs(handle, relation)
	if rc != ffi.ErrOK {
		return nil, errorFromFFI(rc, handle)
	}
	return e.buildFacts(handle, ids)
}

// FactCount returns the number of user-visible facts.
func (e *Engine) FactCount() (int, error) {
	handle, release, err := e.leaseHandle()
	if err != nil {
		return 0, err
	}
	defer release()

	count, rc := ffiEngineFactCount(handle)
	if rc != ffi.ErrOK {
		return 0, errorFromFFI(rc, handle)
	}
	return uintptrToInt(count)
}

// --- Execution ---

// Run runs the engine to completion, checking context for cancellation.
func (e *Engine) Run(ctx context.Context) (*RunResult, error) {
	return e.RunWithLimit(ctx, 0)
}

// RunWithLimit runs the engine with a maximum number of rule firings.
// A limit of 0 means unlimited; negative limits are invalid. A cancelable context is checked between batches
// of at most 100 rule firings; a noncancelable context uses one direct native
// call. Cancellation returns the partial RunResult with HaltRequested and an
// error wrapping ctx.Err(); an engine-requested halt returns HaltRequested with
// a nil error.
func (e *Engine) RunWithLimit(ctx context.Context, limit int) (*RunResult, error) {
	if err := validateRunLimit(limit); err != nil {
		return nil, err
	}
	handle, release, err := e.leaseHandle()
	if err != nil {
		return nil, err
	}
	defer release()

	if ctx == nil {
		return nil, errNilContext
	}

	// Use one direct native call when there is no cancellation to poll.
	if ctx.Done() == nil {
		ffiLimit := int64(-1)
		if limit > 0 {
			ffiLimit = int64(limit)
		}
		return e.runDirect(handle, ffiLimit)
	}
	return e.runChunked(ctx, handle, limit)
}

func (e *Engine) runChunked(ctx context.Context, handle ffi.EngineHandle, limit int) (*RunResult, error) {
	totalFired := 0
	runChunk := ffiEngineRunEx
	for {
		if err := ctx.Err(); err != nil {
			return &RunResult{RulesFired: totalFired, HaltReason: HaltRequested}, fmt.Errorf("ferric: run canceled: %w", err)
		}

		// Compute batch limit.
		batch := int64(runBatchSize)
		if limit > 0 {
			remaining := int64(limit - totalFired)
			if remaining <= 0 {
				return &RunResult{RulesFired: totalFired, HaltReason: HaltLimitReached}, nil
			}
			if remaining < batch {
				batch = remaining
			}
		}

		fired, reason, rc := runChunk(handle, batch)
		if rc != ffi.ErrOK {
			return &RunResult{RulesFired: totalFired}, errorFromFFI(rc, handle)
		}
		firedCount, err := uint64ToInt(fired)
		if err != nil {
			return &RunResult{RulesFired: totalFired}, err
		}
		totalFired += firedCount

		switch reason {
		case ffi.HaltReasonAgendaEmpty:
			return &RunResult{RulesFired: totalFired, HaltReason: HaltAgendaEmpty}, nil
		case ffi.HaltReasonHaltRequested:
			return &RunResult{RulesFired: totalFired, HaltReason: HaltRequested}, nil
		case ffi.HaltReasonActionError:
			return &RunResult{RulesFired: totalFired, HaltReason: HaltActionError}, nil
		case ffi.HaltReasonLimitReached:
			// Batch limit reached — continue if we haven't hit total limit.
			if limit > 0 && totalFired >= limit {
				return &RunResult{RulesFired: totalFired, HaltReason: HaltLimitReached}, nil
			}
			if err := ctx.Err(); err != nil {
				return &RunResult{RulesFired: totalFired, HaltReason: HaltRequested}, fmt.Errorf("ferric: run canceled: %w", err)
			}
			halted, rc := ffiEngineIsHalted(handle)
			if rc != ffi.ErrOK {
				return &RunResult{RulesFired: totalFired}, errorFromFFI(rc, handle)
			}
			if halted {
				return &RunResult{RulesFired: totalFired, HaltReason: HaltRequested}, nil
			}
			// Otherwise preserve this logical run and check context before the
			// next continuation chunk.
			runChunk = ffiEngineContinueRunEx
		}
	}
}

func (e *Engine) runDirect(handle ffi.EngineHandle, limit int64) (*RunResult, error) {
	fired, reason, rc := ffiEngineRunEx(handle, limit)
	if rc != ffi.ErrOK {
		return nil, errorFromFFI(rc, handle)
	}
	var hr HaltReason
	switch reason {
	case ffi.HaltReasonAgendaEmpty:
		hr = HaltAgendaEmpty
	case ffi.HaltReasonLimitReached:
		hr = HaltLimitReached
	case ffi.HaltReasonHaltRequested:
		hr = HaltRequested
	case ffi.HaltReasonActionError:
		hr = HaltActionError
	}
	firedCount, err := uint64ToInt(fired)
	if err != nil {
		return nil, err
	}
	return &RunResult{RulesFired: firedCount, HaltReason: hr}, nil
}

// Step fires at most one activation. It reports true when a rule fired and
// false when no rule fired (agenda empty or engine halted).
func (e *Engine) Step() (bool, error) {
	handle, release, err := e.leaseHandle()
	if err != nil {
		return false, err
	}
	defer release()

	status, rc := ffiEngineStep(handle)
	if rc != ffi.ErrOK {
		return false, errorFromFFI(rc, handle)
	}
	return status == 1, nil
}

// Halt requests a halt after any currently admitted operation finishes. It is
// a no-op after Close. To interrupt an active Run, cancel its context.
func (e *Engine) Halt() {
	handle, release, err := e.leaseHandle()
	if err != nil {
		return
	}
	defer release()

	ffiEngineHalt(handle)
}

// Reset resets the engine to its initial state (facts cleared, rules kept).
func (e *Engine) Reset() error {
	handle, release, err := e.leaseHandle()
	if err != nil {
		return err
	}
	defer release()

	rc := ffiEngineReset(handle)
	if rc != ffi.ErrOK {
		return errorFromFFI(rc, handle)
	}
	return nil
}

// Clear removes all rules, facts, templates, etc. from the engine. It returns
// ErrEngineClosed after Close.
func (e *Engine) Clear() error {
	handle, release, err := e.leaseHandle()
	if err != nil {
		return err
	}
	defer release()

	rc := ffiEngineClear(handle)
	if rc != ffi.ErrOK {
		return errorFromFFI(rc, handle)
	}
	return nil
}

// Serialize produces a snapshot of the engine's current state using the
// specified format. The snapshot can be used with WithSnapshot to create
// new engines that skip the parse/compile pipeline.
func (e *Engine) Serialize(format Format) ([]byte, error) {
	handle, release, err := e.leaseHandle()
	if err != nil {
		return nil, err
	}
	defer release()

	ffiFormat, err := formatToFFI(format)
	if err != nil {
		return nil, err
	}
	data, rc := ffiEngineSerializeAs(handle, ffiFormat)
	if rc != ffi.ErrOK {
		return nil, errorFromFFI(rc, handle)
	}
	return data, nil
}

// SerializeToFile writes a serialized snapshot of the engine to the given
// file path using the specified format.
func (e *Engine) SerializeToFile(path string, format Format) error {
	data, err := e.Serialize(format)
	if err != nil {
		return err
	}
	if err = os.WriteFile(filepath.Clean(path), data, 0600); err != nil { // #nosec G306
		return fmt.Errorf("ferric: writing snapshot file: %w", err)
	}
	return nil
}

// --- Introspection ---

// Rules returns information about all registered rules. It returns nil after
// Close; use RulesE to distinguish a closed engine from an empty rule set.
func (e *Engine) Rules() []RuleInfo {
	handle, release, err := e.leaseHandle()
	if err != nil {
		return nil
	}
	defer release()

	count, rc := ffiEngineRuleCount(handle)
	if rc != ffi.ErrOK {
		return nil
	}
	rules := make([]RuleInfo, 0, count)
	for i := range count {
		name, salience, rc := ffiEngineRuleInfo(handle, i)
		if rc != ffi.ErrOK {
			break
		}
		rules = append(rules, RuleInfo{Name: name, Salience: int(salience)})
	}
	return rules
}

// Templates returns the names of all registered templates. It returns nil
// after Close; use TemplatesE to distinguish a closed engine from no templates.
func (e *Engine) Templates() []string {
	handle, release, err := e.leaseHandle()
	if err != nil {
		return nil
	}
	defer release()

	count, rc := ffiEngineTemplateCount(handle)
	if rc != ffi.ErrOK {
		return nil
	}
	names := make([]string, 0, count)
	for i := range count {
		name, rc := ffiEngineTemplateName(handle, i)
		if rc != ffi.ErrOK {
			break
		}
		names = append(names, name)
	}
	return names
}

// GetGlobal retrieves a global variable's value by name.
// The name should not include the ?* prefix/suffix.
func (e *Engine) GetGlobal(name string) (any, error) {
	handle, release, err := e.leaseHandle()
	if err != nil {
		return nil, err
	}
	defer release()
	if err = validateCStringArgument("global name", name); err != nil {
		return nil, err
	}

	val, rc := ffiEngineGetGlobal(handle, name)
	if rc != ffi.ErrOK {
		return nil, errorFromFFI(rc, handle)
	}
	result := ffiValueToGoAndFree(&val)
	return result, nil
}

// CurrentModule returns the name of the current module, or an empty string
// after Close. Use CurrentModuleE to distinguish that state from an empty name.
func (e *Engine) CurrentModule() string {
	name, _ := e.CurrentModuleE()
	return name
}

// Focus returns the module at the top of the focus stack.
// Returns empty string and false if the focus stack is empty or the engine is
// closed. Use FocusE to distinguish an error.
func (e *Engine) Focus() (string, bool) {
	name, ok, _ := e.FocusE()
	return name, ok
}

// FocusStack returns the focus stack entries from bottom to top, or nil after
// Close. Use FocusStackE to distinguish an error.
func (e *Engine) FocusStack() []string {
	handle, release, err := e.leaseHandle()
	if err != nil {
		return nil
	}
	defer release()

	depth, rc := ffiEngineFocusStackDepth(handle)
	if rc != ffi.ErrOK {
		return nil
	}
	stack := make([]string, 0, depth)
	for i := range depth {
		name, rc := ffiEngineFocusStackEntry(handle, i)
		if rc != ffi.ErrOK {
			break
		}
		stack = append(stack, name)
	}
	return stack
}

// AgendaSize returns the number of activations on the agenda, or zero after
// Close. Use AgendaSizeE to distinguish an error.
func (e *Engine) AgendaSize() int {
	count, _ := e.AgendaSizeE()
	return count
}

// IsHalted returns true if the engine is halted and false after Close. Use
// IsHaltedE to distinguish an error.
func (e *Engine) IsHalted() bool {
	halted, _ := e.IsHaltedE()
	return halted
}

// --- I/O ---

// GetOutput retrieves captured output for a named channel. It returns the
// output string and true, or empty string and false if no output. For backward
// compatibility it discards validation, closed-state, and native errors; use
// GetOutputE when the error must be observed.
func (e *Engine) GetOutput(channel string) (string, bool) {
	value, ok, _ := e.GetOutputE(channel)
	return value, ok
}

// GetOutputE retrieves captured output for a named channel and reports
// validation, closed-state, or native errors.
func (e *Engine) GetOutputE(channel string) (string, bool, error) {
	handle, release, err := e.leaseHandle()
	if err != nil {
		return "", false, err
	}
	defer release()
	if err = validateCStringArgument("output channel", channel); err != nil {
		return "", false, err
	}

	value, ok, rc := ffiEngineGetOutputCopy(handle, channel)
	if rc != ffi.ErrOK {
		return "", false, errorFromFFI(rc, handle)
	}
	return value, ok, nil
}

// ClearOutput clears a specific output channel. For backward compatibility it
// discards validation, closed-state, and native errors; use ClearOutputE when
// the error must be observed.
func (e *Engine) ClearOutput(channel string) {
	_ = e.ClearOutputE(channel)
}

// ClearOutputE clears a specific output channel and reports validation,
// closed-state, or native errors.
func (e *Engine) ClearOutputE(channel string) error {
	handle, release, err := e.leaseHandle()
	if err != nil {
		return err
	}
	defer release()
	if err = validateCStringArgument("output channel", channel); err != nil {
		return err
	}

	rc := ffiEngineClearOutput(handle, channel)
	if rc != ffi.ErrOK {
		return errorFromFFI(rc, handle)
	}
	return nil
}

// PushInput pushes an input line for read/readline. For backward compatibility
// it discards validation, closed-state, and native errors; use PushInputE when
// the error must be observed.
func (e *Engine) PushInput(line string) {
	_ = e.PushInputE(line)
}

// PushInputE pushes an input line for read/readline and reports validation,
// closed-state, or native errors.
func (e *Engine) PushInputE(line string) error {
	handle, release, err := e.leaseHandle()
	if err != nil {
		return err
	}
	defer release()
	if err = validateCStringArgument("input line", line); err != nil {
		return err
	}

	rc := ffiEnginePushInput(handle, line)
	if rc != ffi.ErrOK {
		return errorFromFFI(rc, handle)
	}
	return nil
}

// --- Diagnostics ---

// Diagnostics returns the action diagnostic messages of the most recent run or
// step, and of the resets, loads, assertions and retractions since the one before
// it, which report only here that a condition could not be evaluated. It returns
// nil after Close; use DiagnosticsE to distinguish an error.
func (e *Engine) Diagnostics() []string {
	handle, release, err := e.leaseHandle()
	if err != nil {
		return nil
	}
	defer release()

	count, rc := ffiEngineActionDiagnosticCount(handle)
	if rc != ffi.ErrOK {
		return nil
	}
	diags := make([]string, 0, count)
	for i := range count {
		msg, rc := ffiEngineActionDiagnosticCopy(handle, i)
		if rc != ffi.ErrOK {
			break
		}
		diags = append(diags, msg)
	}
	return diags
}

// ClearDiagnostics clears all stored action diagnostics. It is a no-op after
// Close.
func (e *Engine) ClearDiagnostics() {
	handle, release, err := e.leaseHandle()
	if err != nil {
		return
	}
	defer release()

	ffiEngineClearActionDiagnostics(handle)
}

// ---------------------------------------------------------------------------
// Error-aware introspection variants
// ---------------------------------------------------------------------------

// RulesE returns information about all registered rules, or an error.
func (e *Engine) RulesE() ([]RuleInfo, error) {
	handle, release, err := e.leaseHandle()
	if err != nil {
		return nil, err
	}
	defer release()

	count, rc := ffiEngineRuleCount(handle)
	if rc != ffi.ErrOK {
		return nil, errorFromFFI(rc, handle)
	}
	rules := make([]RuleInfo, 0, count)
	for i := range count {
		name, salience, rc := ffiEngineRuleInfo(handle, i)
		if rc != ffi.ErrOK {
			return nil, errorFromFFI(rc, handle)
		}
		rules = append(rules, RuleInfo{Name: name, Salience: int(salience)})
	}
	return rules, nil
}

// TemplatesE returns the names of all registered templates, or an error.
func (e *Engine) TemplatesE() ([]string, error) {
	handle, release, err := e.leaseHandle()
	if err != nil {
		return nil, err
	}
	defer release()

	count, rc := ffiEngineTemplateCount(handle)
	if rc != ffi.ErrOK {
		return nil, errorFromFFI(rc, handle)
	}
	names := make([]string, 0, count)
	for i := range count {
		name, rc := ffiEngineTemplateName(handle, i)
		if rc != ffi.ErrOK {
			return nil, errorFromFFI(rc, handle)
		}
		names = append(names, name)
	}
	return names, nil
}

// DiagnosticsE returns all action diagnostic messages, or an error.
func (e *Engine) DiagnosticsE() ([]string, error) {
	handle, release, err := e.leaseHandle()
	if err != nil {
		return nil, err
	}
	defer release()

	count, rc := ffiEngineActionDiagnosticCount(handle)
	if rc != ffi.ErrOK {
		return nil, errorFromFFI(rc, handle)
	}
	diags := make([]string, 0, count)
	for i := range count {
		msg, rc := ffiEngineActionDiagnosticCopy(handle, i)
		if rc != ffi.ErrOK {
			return nil, errorFromFFI(rc, handle)
		}
		diags = append(diags, msg)
	}
	return diags, nil
}

// CurrentModuleE returns the name of the current module, or an error.
func (e *Engine) CurrentModuleE() (string, error) {
	handle, release, err := e.leaseHandle()
	if err != nil {
		return "", err
	}
	defer release()

	name, rc := ffiEngineCurrentModule(handle)
	if rc != ffi.ErrOK {
		return "", errorFromFFI(rc, handle)
	}
	return name, nil
}

// FocusE returns the module at the top of the focus stack, or an error.
// Returns ("", false, nil) when the result cannot be distinguished from
// an empty stack without an error; callers should check the bool first.
func (e *Engine) FocusE() (string, bool, error) {
	handle, release, err := e.leaseHandle()
	if err != nil {
		return "", false, err
	}
	defer release()

	name, rc := ffiEngineGetFocus(handle)
	if rc != ffi.ErrOK {
		return "", false, errorFromFFI(rc, handle)
	}
	return name, true, nil
}

// FocusStackE returns the focus stack entries from bottom to top, or an error.
func (e *Engine) FocusStackE() ([]string, error) {
	handle, release, err := e.leaseHandle()
	if err != nil {
		return nil, err
	}
	defer release()

	depth, rc := ffiEngineFocusStackDepth(handle)
	if rc != ffi.ErrOK {
		return nil, errorFromFFI(rc, handle)
	}
	stack := make([]string, 0, depth)
	for i := range depth {
		name, rc := ffiEngineFocusStackEntry(handle, i)
		if rc != ffi.ErrOK {
			return nil, errorFromFFI(rc, handle)
		}
		stack = append(stack, name)
	}
	return stack, nil
}

// AgendaSizeE returns the number of activations on the agenda, or an error.
func (e *Engine) AgendaSizeE() (int, error) {
	handle, release, err := e.leaseHandle()
	if err != nil {
		return 0, err
	}
	defer release()

	count, rc := ffiEngineAgendaCount(handle)
	if rc != ffi.ErrOK {
		return 0, errorFromFFI(rc, handle)
	}
	return clampUintptrToInt(count), nil
}

// IsHaltedE returns whether the engine is halted, or an error.
func (e *Engine) IsHaltedE() (bool, error) {
	handle, release, err := e.leaseHandle()
	if err != nil {
		return false, err
	}
	defer release()

	halted, rc := ffiEngineIsHalted(handle)
	if rc != ffi.ErrOK {
		return false, errorFromFFI(rc, handle)
	}
	return halted, nil
}

// --- Internal: fact building ---

func (e *Engine) buildFact(handle ffi.EngineHandle, factID uint64) (*Fact, error) {
	ft, rc := ffiEngineGetFactType(handle, factID)
	if rc != ffi.ErrOK {
		return nil, errorFromFFI(rc, handle)
	}

	fieldCount, rc := ffiEngineGetFactFieldCount(handle, factID)
	if rc != ffi.ErrOK {
		return nil, errorFromFFI(rc, handle)
	}

	fields := make([]any, fieldCount)
	for i := range fieldCount {
		val, rc := ffiEngineGetFactField(handle, factID, i)
		if rc != ffi.ErrOK {
			return nil, errorFromFFI(rc, handle)
		}
		fields[i] = ffiValueToGoAndFree(&val)
	}

	fact := &Fact{
		ID:     factID,
		Fields: fields,
	}

	if ft == ffi.FactTypeTemplate {
		fact.Type = FactTemplate
		if err := e.populateTemplateFact(handle, fact, fields, fieldCount); err != nil {
			return nil, err
		}
	} else {
		fact.Type = FactOrdered
		rel, rc := ffiEngineGetFactRelation(handle, factID)
		if rc != ffi.ErrOK {
			return nil, fmt.Errorf("ferric: failed to get relation for fact %d: %w", factID, errorFromFFI(rc, handle))
		}
		fact.Relation = rel
	}

	return fact, nil
}

func (e *Engine) populateTemplateFact(
	handle ffi.EngineHandle,
	fact *Fact,
	fields []any,
	fieldCount uintptr,
) error {
	name, rc := ffiEngineGetFactTemplateName(handle, fact.ID)
	if rc != ffi.ErrOK {
		return errorFromFFI(rc, handle)
	}
	fact.TemplateName = name
	if err := validateCStringArgument("template name", name); err != nil {
		return err
	}

	// Build the slot map by querying template slot names.
	slotCount, rc := ffiEngineTemplateSlotCount(handle, name)
	if rc != ffi.ErrOK {
		return fmt.Errorf("ferric: failed to get slot count for template %q: %w", name, errorFromFFI(rc, handle))
	}
	if slotCount == 0 {
		return nil
	}
	fact.Slots = make(map[string]any, slotCount)
	for i := range slotCount {
		slotName, rc := ffiEngineTemplateSlotName(handle, name, i)
		if rc != ffi.ErrOK {
			return fmt.Errorf("ferric: failed to get slot name %d for template %q: %w", i, name, errorFromFFI(rc, handle))
		}
		if i < fieldCount {
			fact.Slots[slotName] = fields[i]
		}
	}
	return nil
}
