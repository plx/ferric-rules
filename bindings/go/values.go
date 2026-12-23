package ferric

import (
	"errors"
	"fmt"
	"runtime"

	"github.com/plx/ferric-rules/bindings/go/internal/ffi"
)

var (
	errUnsupportedGoTypeForFFI = errors.New("ferric: unsupported Go type for FFI conversion")
)

const maxMultifieldNestingDepth = 128

// Symbol is a distinct type representing a CLIPS symbol value.
// Symbols are unquoted identifiers (e.g. TRUE, FALSE, foo) as
// opposed to quoted string literals.
type Symbol string

// InstanceName is a CLIPS instance name such as [widget], held without
// brackets. It is distinct from Symbol; Ferric has no object system.
type InstanceName string

// FactAddress is a CLIPS fact address, as bound by ?f <- (...). Engines return
// it in facts and globals; assertion rejects it with ErrInvalidArgument. The
// zero value is the <Dummy Fact> address, which names no fact.
//
// It carries only the public index that CLIPS prints, so it is display
// metadata and not a fact ID: indices repeat after Reset, and two addresses
// compare equal when their indices do. Use the IDs of returned facts to look
// up or retract facts.
type FactAddress struct {
	index    uint64
	hasIndex bool
}

// Index returns the public fact index, or false for the <Dummy Fact> address.
func (a FactAddress) Index() (uint64, bool) {
	return a.index, a.hasIndex
}

// String returns the CLIPS spelling: <Fact-N> or <Dummy Fact>.
func (a FactAddress) String() string {
	if !a.hasIndex {
		return "<Dummy Fact>"
	}
	return fmt.Sprintf("<Fact-%d>", a.index)
}

// MarshalText returns the CLIPS spelling, so that an address in encoded facts
// keeps its content. There is no UnmarshalText: an address is output only.
func (a FactAddress) MarshalText() ([]byte, error) {
	return []byte(a.String()), nil
}

// goToFFIValue converts a Go value to a Ferric-owned C FerricValue for passing
// to the FFI layer. Recursive multifields are constructed through Ferric's
// copy API; no Go- or C-allocated value array is transferred to Rust cleanup.
func goToFFIValue(v any) (ffi.Value, error) {
	return goToFFIValueAtPath(v, "value", 0)
}

func goToFFIValueAtPath(v any, path string, depth int) (ffi.Value, error) {
	switch val := v.(type) {
	case int:
		return ffi.ValueInteger(int64(val)), nil
	case int64:
		return ffi.ValueInteger(val), nil
	case int32:
		return ffi.ValueInteger(int64(val)), nil
	case float64:
		return ffi.ValueFloat(val), nil
	case float32:
		return ffi.ValueFloat(float64(val)), nil
	case Symbol, InstanceName, string, bool:
		return textToFFIValue(path, val)
	case nil:
		return ffi.ValueVoid(), nil
	case []any:
		if depth >= maxMultifieldNestingDepth {
			return ffi.Value{}, fmt.Errorf(
				"%w: %s multifield nesting exceeds %d levels",
				ErrInvalidArgument,
				path,
				maxMultifieldNestingDepth,
			)
		}
		elements := make([]ffi.Value, len(val))
		for i, elem := range val {
			ev, err := goToFFIValueAtPath(elem, fmt.Sprintf("%s[%d]", path, i), depth+1)
			if err != nil {
				// Free the elements converted before this failure. Goes through
				// the ffiValueFree seam (as AssertFact/AssertTemplate do) so the
				// cleanup is observable in tests.
				for j := range i {
					ffiValueFree(&elements[j])
				}
				return ffi.Value{}, err
			}
			elements[i] = ev
		}
		result, copyErr := copyFFIMultifield(elements)
		for i := range elements {
			ffiValueFree(&elements[i])
		}
		if copyErr != nil {
			return ffi.Value{}, copyErr
		}
		return result, nil
	case FactAddress:
		return ffi.Value{}, fmt.Errorf(
			"%w: %s is a fact address, which is output only; use a fact ID", ErrInvalidArgument, path)
	default:
		return ffi.Value{}, fmt.Errorf("%w at %s: %T", errUnsupportedGoTypeForFFI, path, v)
	}
}

// textToFFIValue converts the Go types that become CLIPS text values:
// symbols, instance names, strings, and booleans (the symbols TRUE/FALSE).
func textToFFIValue(path string, v any) (ffi.Value, error) {
	switch val := v.(type) {
	case Symbol:
		return goStringToFFIValue(path, string(val), ffiValueSymbolBytes)
	case InstanceName:
		return goStringToFFIValue(path, string(val), ffiValueInstanceNameBytes)
	case bool:
		if val {
			return goStringToFFIValue(path, "TRUE", ffiValueSymbolBytes)
		}
		return goStringToFFIValue(path, "FALSE", ffiValueSymbolBytes)
	case string:
		return goStringToFFIValue(path, val, ffiValueStringBytes)
	default:
		return ffi.Value{}, fmt.Errorf("%w at %s: %T", errUnsupportedGoTypeForFFI, path, v)
	}
}

// Copy a constructor error while its calling-thread TLS is still current.
func copyFFIMultifield(elements []ffi.Value) (ffi.Value, error) {
	runtime.LockOSThread()
	defer runtime.UnlockOSThread()
	result, rc := ffiValueMultifieldCopy(elements)
	if rc != ffi.ErrOK {
		return ffi.Value{}, errorFromFFI(rc, nil)
	}
	return result, nil
}

func goStringToFFIValue(
	path string,
	value string,
	constructor func(string) (ffi.Value, ffi.ErrorCode),
) (ffi.Value, error) {
	if err := validateCStringArgument(path, value); err != nil {
		return ffi.Value{}, err
	}
	runtime.LockOSThread()
	defer runtime.UnlockOSThread()
	result, rc := constructor(value)
	if rc != ffi.ErrOK {
		return ffi.Value{}, fmt.Errorf("%s: %w", path, errorFromFFI(rc, nil))
	}
	return result, nil
}

// ffiValueToGo converts a C FerricValue to a native Go value.
// The caller retains ownership of v; it is not freed by this function.
func ffiValueToGo(v *ffi.Value) any {
	switch ffi.ValueGetType(v) {
	case ffi.ValueTypeVoid:
		return nil
	case ffi.ValueTypeInteger:
		return ffi.ValueGetInteger(v)
	case ffi.ValueTypeFloat:
		return ffi.ValueGetFloat(v)
	case ffi.ValueTypeSymbol:
		return Symbol(ffi.ValueGetStringPtr(v))
	case ffi.ValueTypeString:
		return ffi.ValueGetStringPtr(v)
	case ffi.ValueTypeInstanceName:
		return InstanceName(ffi.ValueGetStringPtr(v))
	case ffi.ValueTypeMultifield:
		n := ffi.ValueGetMultifieldLen(v)
		result := make([]any, n)
		for i := range n {
			elem := ffi.ValueGetMultifieldElement(v, i)
			result[i] = ffiValueToGo(&elem)
			// Do NOT free elem here — it is a shallow copy of the parent's
			// array element and shares owned resources (string_ptr, etc.).
			// The parent's ValueFree handles recursive cleanup.
		}
		return result
	case ffi.ValueTypeExternalAddress:
		return ffi.ValueGetExternalPointer(v)
	case ffi.ValueTypeFactAddress:
		// The C ABI reserves -1 for the dummy address; indices are never negative.
		index := ffi.ValueGetInteger(v)
		if index < 0 {
			return FactAddress{}
		}
		return FactAddress{index: uint64(index), hasIndex: true}
	default:
		return nil
	}
}

// ffiValueToGoAndFree converts a C FerricValue to a native Go value,
// then frees the FerricValue and any resources it owns.
func ffiValueToGoAndFree(v *ffi.Value) any {
	result := ffiValueToGo(v)
	ffi.ValueFree(v)
	return result
}
