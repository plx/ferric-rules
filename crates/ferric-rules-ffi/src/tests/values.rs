//! Tests for FFI value types, conversion, queries, and resource management.

use std::ffi::{CStr, CString};
use std::ptr;

use crate::engine::{
    ferric_engine_assert_ordered, ferric_engine_fact_count, ferric_engine_free,
    ferric_engine_get_fact_field, ferric_engine_get_fact_field_count,
    ferric_engine_get_fact_slot_by_name, ferric_engine_get_global, ferric_engine_load_string,
    ferric_engine_new, ferric_engine_reset, ferric_engine_retract, FerricEngine,
};
use crate::error::FerricError;
use crate::types::{
    ferric_string_free, ferric_value_array_free, ferric_value_free,
    ferric_value_instance_name_bytes, FerricValue, FerricValueType,
};

// ---------------------------------------------------------------------------
// Helper: get the first user-visible fact ID from within the crate
// ---------------------------------------------------------------------------

/// Return the FFI u64 representation of the first user-visible fact in the engine.
///
/// Panics if there are no user-visible facts (used in tests that assert at least one fact).
unsafe fn first_fact_id(handle: &FerricEngine) -> u64 {
    let (fact_id, _) = handle
        .engine
        .facts()
        .expect("facts() must not fail in test context")
        .next()
        .expect("expected at least one user-visible fact");
    fact_id.as_raw()
}

// ---------------------------------------------------------------------------
// Value type and conversion tests
// ---------------------------------------------------------------------------

#[test]
fn external_identities_are_rejected_by_engine_value_boundaries() {
    use ferric_rules_core::{ExternalAddress, ExternalTypeId, Multifield, Value};
    use ferric_rules_runtime::{Engine, EngineConfig};

    let mut engine = Engine::new(EngineConfig::default());
    let identity = Value::ExternalAddress(ExternalAddress {
        type_id: ExternalTypeId(9),
        token: u64::MAX,
    });
    let error = crate::types::value_to_ferric(&identity, &engine)
        .err()
        .expect("a host token must never become a C pointer");
    assert!(error.contains("host external identities"));

    // The string allocation preceding the rejected child must be reclaimed
    // by the existing recursive conversion ownership guard.
    let fields: Multifield = [
        Value::String(engine.create_string("allocated before rejection").unwrap()),
        identity,
    ]
    .into_iter()
    .collect();
    let error = crate::types::value_to_ferric(&Value::Multifield(Box::new(fields)), &engine)
        .err()
        .expect("nested host tokens must also be rejected");
    assert!(error.contains("host external identities"));

    let external = FerricValue {
        value_type: FerricValueType::ExternalAddress.as_raw(),
        external_type_id: 9,
        ..FerricValue::void()
    };
    // SAFETY: `external` has a valid tag and initialized active fields; the
    // conversion must reject this legacy type without dereferencing a pointer.
    let mut remaining = ferric_rules_runtime::HOST_VALUE_MAX_ITEMS;
    let error = unsafe { crate::types::ferric_to_value(&external, &mut engine, 0, &mut remaining) }
        .unwrap_err();
    assert!(error.contains("ExternalAddress cannot be converted from FFI"));
}

#[test]
fn value_void_is_zeroed() {
    let v = FerricValue::void();
    assert_eq!(v.value_type, FerricValueType::Void.as_raw());
    assert_eq!(v.integer, 0);
    assert!(v.float.abs() < f64::EPSILON);
    assert!(v.string_ptr.is_null());
    assert!(v.multifield_ptr.is_null());
    assert_eq!(v.multifield_len, 0);
    assert_eq!(v.external_type_id, 0);
    assert!(v.external_pointer.is_null());
}

#[test]
fn value_integer_conversion() {
    unsafe {
        let engine = ferric_engine_new();
        let source = CString::new("(assert (count 42))").unwrap();
        assert_eq!(
            ferric_engine_load_string(engine, source.as_ptr()),
            FerricError::Ok
        );
        ferric_engine_reset(engine);
        // Re-assert after reset (deffacts approach via deffacts)
        let source2 = CString::new("(assert (count 42))").unwrap();
        assert_eq!(
            ferric_engine_load_string(engine, source2.as_ptr()),
            FerricError::Ok
        );

        let handle = &*engine;
        let fid = first_fact_id(handle);

        let mut out = FerricValue::void();
        // Field 0 is the integer value 42
        let result = ferric_engine_get_fact_field(engine, fid, 0, &mut out);
        assert_eq!(result, FerricError::Ok);
        assert_eq!(out.value_type, FerricValueType::Integer.as_raw());
        assert_eq!(out.integer, 42);

        ferric_engine_free(engine);
    }
}

#[test]
fn value_float_conversion() {
    unsafe {
        let engine = ferric_engine_new();
        ferric_engine_reset(engine);
        let source = CString::new("(assert (temp 98.6))").unwrap();
        assert_eq!(
            ferric_engine_load_string(engine, source.as_ptr()),
            FerricError::Ok
        );

        let handle = &*engine;
        let fid = first_fact_id(handle);

        let mut out = FerricValue::void();
        let result = ferric_engine_get_fact_field(engine, fid, 0, &mut out);
        assert_eq!(result, FerricError::Ok);
        assert_eq!(out.value_type, FerricValueType::Float.as_raw());
        assert!((out.float - 98.6_f64).abs() < 1e-9);

        ferric_engine_free(engine);
    }
}

#[test]
fn value_symbol_conversion() {
    unsafe {
        let engine = ferric_engine_new();
        ferric_engine_reset(engine);
        let source = CString::new("(assert (color red))").unwrap();
        assert_eq!(
            ferric_engine_load_string(engine, source.as_ptr()),
            FerricError::Ok
        );

        let handle = &*engine;
        let fid = first_fact_id(handle);

        let mut out = FerricValue::void();
        // Field 0 is the symbol `red`
        let result = ferric_engine_get_fact_field(engine, fid, 0, &mut out);
        assert_eq!(result, FerricError::Ok);
        assert_eq!(out.value_type, FerricValueType::Symbol.as_raw());
        assert!(!out.string_ptr.is_null());

        let s = CStr::from_ptr(out.string_ptr).to_str().unwrap();
        assert_eq!(s, "red");

        ferric_string_free(out.string_ptr);
        ferric_engine_free(engine);
    }
}

#[test]
fn value_instance_name_round_trip() {
    unsafe {
        let engine = ferric_engine_new();
        ferric_engine_reset(engine);
        let source = CString::new("(assert (tag [widget]))").unwrap();
        assert_eq!(
            ferric_engine_load_string(engine, source.as_ptr()),
            FerricError::Ok
        );
        let fid = first_fact_id(&*engine);
        let mut out = FerricValue::void();
        assert_eq!(
            ferric_engine_get_fact_field(engine, fid, 0, &mut out),
            FerricError::Ok
        );
        assert_eq!(out.value_type, FerricValueType::InstanceName.as_raw());
        assert_eq!(CStr::from_ptr(out.string_ptr).to_str().unwrap(), "widget");
        assert_eq!(ferric_value_free(&mut out), FerricError::Ok);

        // A host-built instance name is stored with its type, not as a SYMBOL.
        let mut name = FerricValue::void();
        assert_eq!(
            ferric_value_instance_name_bytes(b"gadget".as_ptr(), 6, &mut name),
            FerricError::Ok
        );
        let relation = CString::new("probe").unwrap();
        let mut asserted = 0_u64;
        assert_eq!(
            ferric_engine_assert_ordered(engine, relation.as_ptr(), &name, 1, &mut asserted),
            FerricError::Ok
        );
        assert_eq!(ferric_value_free(&mut name), FerricError::Ok);
        assert_eq!(
            ferric_engine_get_fact_field(engine, asserted, 0, &mut out),
            FerricError::Ok
        );
        assert_eq!(out.value_type, FerricValueType::InstanceName.as_raw());
        assert_eq!(CStr::from_ptr(out.string_ptr).to_str().unwrap(), "gadget");
        assert_eq!(ferric_value_free(&mut out), FerricError::Ok);
        ferric_engine_free(engine);
    }
}

#[test]
fn value_string_conversion() {
    unsafe {
        let engine = ferric_engine_new();
        ferric_engine_reset(engine);
        let source = CString::new(r#"(assert (msg "hello world"))"#).unwrap();
        assert_eq!(
            ferric_engine_load_string(engine, source.as_ptr()),
            FerricError::Ok
        );

        let handle = &*engine;
        let fid = first_fact_id(handle);

        let mut out = FerricValue::void();
        // Field 0 is the string "hello world"
        let result = ferric_engine_get_fact_field(engine, fid, 0, &mut out);
        assert_eq!(result, FerricError::Ok);
        assert_eq!(out.value_type, FerricValueType::String.as_raw());
        assert!(!out.string_ptr.is_null());

        let s = CStr::from_ptr(out.string_ptr).to_str().unwrap();
        assert_eq!(s, "hello world");

        ferric_string_free(out.string_ptr);
        ferric_engine_free(engine);
    }
}

// ---------------------------------------------------------------------------
// Resource management tests
// ---------------------------------------------------------------------------

#[test]
fn string_free_null_is_safe() {
    unsafe {
        ferric_string_free(ptr::null_mut());
    }
}

#[test]
fn value_free_null_is_safe() {
    unsafe {
        assert_eq!(ferric_value_free(ptr::null_mut()), FerricError::Ok);
    }
}

#[test]
fn value_array_free_null_is_safe() {
    unsafe {
        assert_eq!(ferric_value_array_free(ptr::null_mut(), 0), FerricError::Ok);
    }
}

#[test]
fn value_free_releases_string() {
    unsafe {
        let engine = ferric_engine_new();
        ferric_engine_reset(engine);
        let source = CString::new("(assert (label hello))").unwrap();
        assert_eq!(
            ferric_engine_load_string(engine, source.as_ptr()),
            FerricError::Ok
        );

        let handle = &*engine;
        let fid = first_fact_id(handle);

        let mut out = FerricValue::void();
        let result = ferric_engine_get_fact_field(engine, fid, 0, &mut out);
        assert_eq!(result, FerricError::Ok);
        assert_eq!(out.value_type, FerricValueType::Symbol.as_raw());

        // Free via ferric_value_free — must not crash or leak
        assert_eq!(ferric_value_free(&mut out), FerricError::Ok);

        ferric_engine_free(engine);
    }
}

// ---------------------------------------------------------------------------
// Fact query tests
// ---------------------------------------------------------------------------

#[test]
fn fact_count_empty_engine() {
    unsafe {
        let engine = ferric_engine_new();
        ferric_engine_reset(engine);
        let mut count: usize = 999;
        let result = ferric_engine_fact_count(engine, &mut count);
        assert_eq!(result, FerricError::Ok);
        // initial-fact is excluded, so 0 user-visible facts
        assert_eq!(count, 0);
        ferric_engine_free(engine);
    }
}

#[test]
fn fact_count_after_assert() {
    unsafe {
        let engine = ferric_engine_new();
        ferric_engine_reset(engine);

        let s1 = CString::new("(assert (a 1))").unwrap();
        let s2 = CString::new("(assert (b 2))").unwrap();
        let s3 = CString::new("(assert (c 3))").unwrap();
        assert_eq!(
            ferric_engine_load_string(engine, s1.as_ptr()),
            FerricError::Ok
        );
        assert_eq!(
            ferric_engine_load_string(engine, s2.as_ptr()),
            FerricError::Ok
        );
        assert_eq!(
            ferric_engine_load_string(engine, s3.as_ptr()),
            FerricError::Ok
        );

        let mut count: usize = 0;
        let result = ferric_engine_fact_count(engine, &mut count);
        assert_eq!(result, FerricError::Ok);
        assert_eq!(count, 3);

        ferric_engine_free(engine);
    }
}

#[test]
fn fact_field_count_ordered() {
    unsafe {
        let engine = ferric_engine_new();
        ferric_engine_reset(engine);
        let source = CString::new("(assert (color red blue))").unwrap();
        assert_eq!(
            ferric_engine_load_string(engine, source.as_ptr()),
            FerricError::Ok
        );

        let handle = &*engine;
        let fid = first_fact_id(handle);

        let mut count: usize = 0;
        let result = ferric_engine_get_fact_field_count(engine, fid, &mut count);
        assert_eq!(result, FerricError::Ok);
        assert_eq!(count, 2);

        ferric_engine_free(engine);
    }
}

#[test]
fn fact_field_index_out_of_bounds() {
    unsafe {
        let engine = ferric_engine_new();
        ferric_engine_reset(engine);
        let source = CString::new("(assert (x 1))").unwrap();
        assert_eq!(
            ferric_engine_load_string(engine, source.as_ptr()),
            FerricError::Ok
        );

        let handle = &*engine;
        let fid = first_fact_id(handle);

        let mut out = FerricValue::void();
        let result = ferric_engine_get_fact_field(engine, fid, 99, &mut out);
        assert_eq!(result, FerricError::InvalidArgument);

        ferric_engine_free(engine);
    }
}

#[test]
fn fact_not_found() {
    unsafe {
        let engine = ferric_engine_new();
        ferric_engine_reset(engine);

        // Use an obviously invalid fact ID
        let mut out = FerricValue::void();
        let result = ferric_engine_get_fact_field(engine, 0xDEAD_BEEF_u64, 0, &mut out);
        assert_eq!(result, FerricError::NotFound);

        ferric_engine_free(engine);
    }
}

#[test]
fn fact_count_null_engine() {
    unsafe {
        let mut count: usize = 0;
        let result = ferric_engine_fact_count(ptr::null(), &mut count);
        assert_eq!(result, FerricError::NullPointer);
    }
}

#[test]
fn fact_count_null_out() {
    unsafe {
        let engine = ferric_engine_new();
        ferric_engine_reset(engine);
        let result = ferric_engine_fact_count(engine, ptr::null_mut());
        assert_eq!(result, FerricError::NullPointer);
        ferric_engine_free(engine);
    }
}

// ---------------------------------------------------------------------------
// Global variable tests
// ---------------------------------------------------------------------------

#[test]
fn get_global_not_found() {
    unsafe {
        let engine = ferric_engine_new();
        ferric_engine_reset(engine);
        let name = CString::new("nonexistent").unwrap();
        let mut out = FerricValue::void();
        let result = ferric_engine_get_global(engine, name.as_ptr(), &mut out);
        assert_eq!(result, FerricError::NotFound);
        ferric_engine_free(engine);
    }
}

#[test]
fn get_global_null_engine() {
    unsafe {
        let name = CString::new("x").unwrap();
        let mut out = FerricValue::void();
        let result = ferric_engine_get_global(ptr::null(), name.as_ptr(), &mut out);
        assert_eq!(result, FerricError::NullPointer);
    }
}

#[test]
fn get_global_null_name() {
    unsafe {
        let engine = ferric_engine_new();
        let mut out = FerricValue::void();
        let result = ferric_engine_get_global(engine, ptr::null(), &mut out);
        assert_eq!(result, FerricError::NullPointer);
        ferric_engine_free(engine);
    }
}

#[test]
fn get_global_null_out() {
    unsafe {
        let engine = ferric_engine_new();
        let name = CString::new("x").unwrap();
        let result = ferric_engine_get_global(engine, name.as_ptr(), ptr::null_mut());
        assert_eq!(result, FerricError::NullPointer);
        ferric_engine_free(engine);
    }
}

#[test]
fn get_global_value() {
    unsafe {
        let engine = ferric_engine_new();
        let source = CString::new("(defglobal ?*x* = 42)").unwrap();
        assert_eq!(
            ferric_engine_load_string(engine, source.as_ptr()),
            FerricError::Ok
        );
        ferric_engine_reset(engine);

        let name = CString::new("x").unwrap();
        let mut out = FerricValue::void();
        let result = ferric_engine_get_global(engine, name.as_ptr(), &mut out);
        assert_eq!(result, FerricError::Ok);
        assert_eq!(out.value_type, FerricValueType::Integer.as_raw());
        assert_eq!(out.integer, 42);

        ferric_engine_free(engine);
    }
}

// ---------------------------------------------------------------------------
// Round-trip tests
// ---------------------------------------------------------------------------

#[test]
fn full_assert_query_retract_cycle() {
    unsafe {
        let engine = ferric_engine_new();
        ferric_engine_reset(engine);
        let source = CString::new("(assert (item widget 99))").unwrap();
        assert_eq!(
            ferric_engine_load_string(engine, source.as_ptr()),
            FerricError::Ok
        );

        // Verify fact is present
        let mut count: usize = 0;
        assert_eq!(
            ferric_engine_fact_count(engine, &mut count),
            FerricError::Ok
        );
        assert_eq!(count, 1);

        // Query fields
        let handle = &*engine;
        let fid = first_fact_id(handle);

        let mut field_count: usize = 0;
        assert_eq!(
            ferric_engine_get_fact_field_count(engine, fid, &mut field_count),
            FerricError::Ok
        );
        assert_eq!(field_count, 2);

        // Query field 0: symbol "widget"
        let mut f0 = FerricValue::void();
        assert_eq!(
            ferric_engine_get_fact_field(engine, fid, 0, &mut f0),
            FerricError::Ok
        );
        assert_eq!(f0.value_type, FerricValueType::Symbol.as_raw());
        let s = CStr::from_ptr(f0.string_ptr).to_str().unwrap();
        assert_eq!(s, "widget");
        ferric_string_free(f0.string_ptr);

        // Query field 1: integer 99
        let mut f1 = FerricValue::void();
        assert_eq!(
            ferric_engine_get_fact_field(engine, fid, 1, &mut f1),
            FerricError::Ok
        );
        assert_eq!(f1.value_type, FerricValueType::Integer.as_raw());
        assert_eq!(f1.integer, 99);

        // Retract the fact
        assert_eq!(ferric_engine_retract(engine, fid), FerricError::Ok);

        // Verify fact count is now 0
        let mut count2: usize = 999;
        assert_eq!(
            ferric_engine_fact_count(engine, &mut count2),
            FerricError::Ok
        );
        assert_eq!(count2, 0);

        // Verify get_fact_field now returns NotFound
        let mut out = FerricValue::void();
        let result = ferric_engine_get_fact_field(engine, fid, 0, &mut out);
        assert_eq!(result, FerricError::NotFound);

        ferric_engine_free(engine);
    }
}

#[test]
fn fact_addresses_cross_ffi_egress_as_their_public_index() {
    unsafe {
        let engine = ferric_engine_new();
        let source = CString::new(
            "(deftemplate item (slot value))
             (deftemplate saved (slot address) (multislot nested) (slot unset (type FACT-ADDRESS)))
             (defglobal ?*address* = FALSE)
             (deffacts seed (item (value 7)))
             (defrule capture ?f <- (item) =>
               (bind ?*address* ?f)
               (assert (saved (address ?f) (nested \"allocated first\" ?f))))",
        )
        .unwrap();
        assert_eq!(
            ferric_engine_load_string(engine, source.as_ptr()),
            FerricError::Ok
        );
        assert_eq!(ferric_engine_reset(engine), FerricError::Ok);
        let original = first_fact_id(&*engine);
        let mut fired = 0;
        assert_eq!(
            crate::engine::ferric_engine_run(engine, -1, &mut fired),
            FerricError::Ok
        );
        assert_eq!(fired, 1);
        let saved = (*engine)
            .engine
            .facts()
            .unwrap()
            .map(|(id, _)| id.as_raw())
            .find(|id| *id != original)
            .expect("capture asserted the saved template fact");

        // Every fact in working memory stays readable, before and after the
        // addressed fact is retracted.
        for retracted in [false, true] {
            if retracted {
                assert_eq!(ferric_engine_retract(engine, original), FerricError::Ok);
            }
            let global = CString::new("address").unwrap();
            let mut out = FerricValue::void();
            assert_eq!(
                ferric_engine_get_global(engine, global.as_ptr(), &mut out),
                FerricError::Ok
            );
            assert_fact_address(&out, 1);
            assert_eq!(ferric_value_free(&mut out), FerricError::Ok);

            assert_eq!(
                ferric_engine_get_fact_field(engine, saved, 0, &mut out),
                FerricError::Ok
            );
            assert_fact_address(&out, 1);

            assert_eq!(
                ferric_engine_get_fact_field(engine, saved, 1, &mut out),
                FerricError::Ok
            );
            assert_eq!(out.value_type, FerricValueType::Multifield.as_raw());
            assert_eq!(out.multifield_len, 2);
            assert_fact_address(&*out.multifield_ptr.add(1), 1);
            assert_eq!(ferric_value_free(&mut out), FerricError::Ok);

            let unset = CString::new("unset").unwrap();
            assert_eq!(
                ferric_engine_get_fact_slot_by_name(engine, saved, unset.as_ptr(), &mut out),
                FerricError::Ok
            );
            assert_fact_address(&out, -1);
        }
        ferric_engine_free(engine);
    }
}

fn assert_fact_address(value: &FerricValue, index: i64) {
    assert_eq!(value.value_type, FerricValueType::FactAddress.as_raw());
    assert_eq!(value.integer, index);
    assert!(value.string_ptr.is_null());
    assert!(value.multifield_ptr.is_null());
    assert!(value.external_pointer.is_null());
}

#[test]
fn fact_addresses_are_rejected_by_ffi_ingress() {
    for index in [-1, 0, 3] {
        let address = FerricValue {
            value_type: FerricValueType::FactAddress.as_raw(),
            integer: index,
            ..FerricValue::void()
        };
        unsafe {
            let engine = ferric_engine_new();
            let mut nested = FerricValue::void();
            // Copying is not assertion: the copy keeps the index and owns nothing.
            assert_eq!(
                crate::types::ferric_value_multifield_copy(&address, 1, &mut nested),
                FerricError::Ok
            );
            assert_fact_address(&*nested.multifield_ptr, index);
            let relation = CString::new("bad").unwrap();
            for value in [&address, &nested] {
                assert_eq!(
                    ferric_engine_assert_ordered(
                        engine,
                        relation.as_ptr(),
                        value,
                        1,
                        ptr::null_mut()
                    ),
                    FerricError::InvalidArgument
                );
                let error = CStr::from_ptr(crate::engine::ferric_engine_last_error(engine));
                assert!(error
                    .to_str()
                    .unwrap()
                    .contains("fact addresses are output only"));
            }
            assert_eq!(ferric_value_free(&mut nested), FerricError::Ok);
            let mut count = 99;
            assert_eq!(
                ferric_engine_fact_count(engine, &mut count),
                FerricError::Ok
            );
            assert_eq!(count, 0);
            ferric_engine_free(engine);
        }
    }
}
