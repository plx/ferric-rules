use std::fmt::Write as _;

use ferric_rules::runtime::Engine;

/// How often each callable and effect workload runs its expression.
pub const CALLS: i64 = 1000;

pub struct CallableCase {
    pub name: &'static str,
    definitions: String,
    /// The call to time, with the loop variable `?i`.
    call: &'static str,
    /// The value of `call`.
    model: fn(i64) -> i64,
}

/// Small deffunctions called directly and through `funcall`, a long branch that
/// is never taken, a generic with 40 methods, and a chain of five methods.
pub fn callable_cases() -> [CallableCase; 5] {
    let increment = "(deffunction increment (?x) (+ ?x 1))".to_owned();
    let mut long_branch = "(deffunction absolute (?x) (if (< ?x 0) then".to_owned();
    for i in 0..50 {
        write!(long_branch, " (bind ?x (+ ?x (* 2 {i})))").unwrap();
    }
    long_branch.push_str(") ?x)");
    let kinds = [
        "INTEGER",
        "FLOAT",
        "SYMBOL",
        "STRING",
        "MULTIFIELD",
        "INSTANCE-NAME",
    ];
    let mut methods = String::new();
    for first in kinds {
        for second in kinds {
            writeln!(
                methods,
                "(defmethod twice ((?x {first}) (?y {second})) (create$ ?x ?y))"
            )
            .unwrap();
        }
    }
    for kind in ["STRING", "SYMBOL", "FLOAT", "INTEGER"] {
        writeln!(methods, "(defmethod twice ((?x {kind})) (+ ?x ?x))").unwrap();
    }
    let mut chain = "(defmethod chain ($?x) (nth$ 1 ?x))".to_owned();
    for parameter in ["?x", "(?x NUMBER)", "(?x INTEGER)", "(?x INTEGER (> ?x 0))"] {
        write!(
            chain,
            "(defmethod chain ({parameter}) (+ 1 (call-next-method)))"
        )
        .unwrap();
    }
    [
        CallableCase {
            name: "deffunction",
            definitions: increment.clone(),
            call: "(increment ?i)",
            model: |i| i + 1,
        },
        CallableCase {
            name: "deffunction_untaken_branch",
            definitions: long_branch,
            call: "(absolute ?i)",
            model: |i| i,
        },
        CallableCase {
            name: "funcall",
            definitions: increment,
            call: "(funcall increment ?i)",
            model: |i| i + 1,
        },
        CallableCase {
            name: "generic_40_methods",
            definitions: methods,
            call: "(twice ?i)",
            model: |i| 2 * i,
        },
        CallableCase {
            name: "call_next_method_5",
            definitions: chain,
            call: "(chain ?i)",
            model: |i| i + 4,
        },
    ]
}

impl CallableCase {
    pub fn source(&self, calls: i64) -> String {
        format!(
            "(deftemplate result (slot val))
            {}
            (defrule total => (bind ?sum 0)
              (loop-for-count (?i 1 {calls}) (bind ?sum (+ ?sum {})))
              (assert (result (val ?sum))))",
            self.definitions, self.call
        )
    }

    pub fn check(&self, engine: &Engine, calls: i64) {
        assert!(engine.action_diagnostics().is_empty());
        assert_eq!(engine.get_output("t").unwrap_or_default(), "");
        assert_eq!(engine.agenda_len(), 0);
        assert_eq!(engine.fact_count(), 1);
        let ids = super::template_ids(engine, "result");
        assert_eq!(ids.len(), 1);
        assert_eq!(
            super::integer(engine.get_fact_slot_by_name(ids[0], "val").unwrap()),
            (1..=calls).map(self.model).sum::<i64>()
        );
    }
}
