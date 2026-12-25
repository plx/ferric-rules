package ferric

import (
	"fmt"

	"github.com/plx/ferric-rules/bindings/go/internal/ffi"
)

// EngineOption configures an Engine.
type EngineOption func(*engineConfig)

type engineConfig struct {
	strategy             Strategy
	strategySet          bool
	encoding             Encoding
	encodingSet          bool
	maxCallDepth         int
	maxCallDepthSet      bool
	maxPartialMatches    int
	maxPartialMatchesSet bool
	maxSplitAttempts     int
	maxSplitAttemptsSet  bool
	source               string // if non-empty, load+reset at creation
	sourceSet            bool
	snapshot             []byte // if non-nil, deserialize instead of creating fresh
	snapshotSet          bool
	snapshotFormat       Format // format of snapshot data
}

func defaultEngineConfig() engineConfig {
	return engineConfig{
		strategy:     StrategyDepth,
		encoding:     EncodingUTF8,
		maxCallDepth: 64,
	}
}

func (c *engineConfig) hasEngineConfig() bool {
	return c.strategySet || c.encodingSet || c.maxCallDepthSet ||
		c.maxPartialMatchesSet || c.maxSplitAttemptsSet
}

func (c *engineConfig) hasSource() bool {
	return c.sourceSet && c.source != ""
}

func (c *engineConfig) hasSnapshot() bool {
	return c.snapshotSet && c.snapshot != nil
}

// validateInputs rejects ambiguous construction before any native allocation.
func (c *engineConfig) validateInputs() error {
	if c.snapshotSet {
		if c.sourceSet {
			return invalidArgument("WithSource and WithSnapshot are mutually exclusive")
		}
		if len(c.snapshot) == 0 {
			return invalidArgument("snapshot data is empty")
		}
		if c.hasEngineConfig() {
			return invalidArgument("snapshot configuration is restored as saved; overrides are unsupported")
		}
	}
	return nil
}

// WithStrategy sets the conflict resolution strategy.
func WithStrategy(s Strategy) EngineOption {
	return func(c *engineConfig) {
		c.strategy = s
		c.strategySet = true
	}
}

// WithEncoding sets the string encoding mode.
func WithEncoding(e Encoding) EngineOption {
	return func(c *engineConfig) {
		c.encoding = e
		c.encodingSet = true
	}
}

// WithMaxCallDepth sets the maximum call depth.
func WithMaxCallDepth(n int) EngineOption {
	return func(c *engineConfig) {
		c.maxCallDepth = n
		c.maxCallDepthSet = true
	}
}

// WithMaxPartialMatches limits the partial matches (tokens, activations, and
// what `not`, `exists` and multifield patterns list) that the engine holds at a
// time to n, which must be positive. Without this option there is no limit. An operation
// that exceeds the limit fails with ErrResourceLimit, also NewEngine with
// WithSource, as do later ones until a successful Reset or a Clear.
func WithMaxPartialMatches(n int) EngineOption {
	return func(c *engineConfig) {
		c.maxPartialMatches = n
		c.maxPartialMatchesSet = true
	}
}

// WithMaxSplitAttempts limits the work of matching patterns with several
// multifields: one operation may try n lengths for them, which must be positive.
// An operation is one call of a method, such as an assertion, a Load or a Reset;
// in a run, it is the firing of one rule. Without this option there is no limit.
// An operation that exceeds the limit fails as with WithMaxPartialMatches.
func WithMaxSplitAttempts(n int) EngineOption {
	return func(c *engineConfig) {
		c.maxSplitAttempts = n
		c.maxSplitAttemptsSet = true
	}
}

// WithSource loads CLIPS source and resets the engine at creation time.
// NewEngine returns the errors that Engine.Load and Engine.Reset would.
func WithSource(clips string) EngineOption {
	return func(c *engineConfig) {
		c.source = clips
		c.sourceSet = true
	}
}

// WithSnapshot creates the engine by deserializing a snapshot previously
// produced by Engine.Serialize. The format must match the one used during
// serialization. This skips parsing and compilation, providing fast engine
// instantiation. Nil/empty snapshots are invalid. Mutually exclusive with
// WithSource and all engine configuration overrides; saved configuration wins.
func WithSnapshot(data []byte, format Format) EngineOption {
	return func(c *engineConfig) {
		c.snapshot = data
		c.snapshotSet = true
		c.snapshotFormat = format
	}
}

// formatToFFI converts a public Format to the FFI-level format enum.
func formatToFFI(f Format) (ffi.SerializationFormat, error) {
	switch f {
	case FormatJSON:
		return ffi.FormatJSON, nil
	case FormatCBOR:
		return ffi.FormatCBOR, nil
	default:
		return 0, fmt.Errorf("%w: unsupported serialization format %d", ErrInvalidArgument, f)
	}
}
