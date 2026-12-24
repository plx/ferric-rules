//! Source-time argument checks for built-ins, before a construct is published.
//!
//! Restrictions mirror CLIPS 6.30's `get-function-restrictions`: the first
//! characters give minimum/maximum arity (`*` means unbounded), followed by a
//! default argument type and optional positional overrides. An argument that is
//! itself a built-in call has the types that CLIPS declares for its result. The
//! results of variables, user callables and structured forms are unknown, and
//! remain runtime checks.

use ferric_rules_parser::{ActionExpr, FunctionCall, LiteralKind, SlotValueType, Span};

#[allow(clippy::too_many_lines)] // One table of restriction strings.
fn restrictions(name: &str) -> Option<&'static [u8]> {
    Some(match name {
        "+" | "-" | "*" | "/" | "div" | "min" | "max" | ">" | "<" | ">=" | "<=" | "=" | "!="
        | "<>" => b"2*n",
        "mod" | "**" | "atan2" => b"22n",
        "abs" | "integer" | "float" | "sqrt" | "sin" | "cos" | "tan" | "asin" | "acos" | "atan"
        | "sinh" | "cosh" | "tanh" | "asinh" | "acosh" | "atanh" | "exp" | "log" | "log10"
        | "round" | "ceiling" | "floor" | "deg-rad" | "rad-deg" | "deg-grad" | "grad-deg" => b"11n",
        "eq" | "neq" | "and" | "or" => b"2*",
        "not"
        | "integerp"
        | "floatp"
        | "numberp"
        | "symbolp"
        | "stringp"
        | "lexemep"
        | "instance-namep"
        | "multifieldp"
        | "set-fact-duplication" => b"11",
        "symbol-to-instance-name"
        | "undefrule"
        | "undeffacts"
        | "ppdefrule"
        | "set-strategy"
        | "set-current-module" => b"11w",
        "instance-name-to-symbol" => b"11p",
        "evenp" | "oddp" | "setgen" | "seed" => b"11i",
        "str-cat" | "sym-cat" | "printout" => b"1*",
        "progn" => b"0*",
        "gensym"
        | "gensym*"
        | "get-fact-duplication"
        | "get-strategy"
        | "get-focus"
        | "get-focus-stack"
        | "list-focus-stack"
        | "pop-focus"
        | "clear-focus-stack"
        | "get-current-module"
        | "pi"
        | "halt"
        | "reset"
        | "clear"
        | "time"
        | "next-methodp"
        | "call-next-method" => b"00",
        "watch" | "unwatch" | "sort" => b"1**w",
        "str-length" | "upcase" | "lowcase" | "string-to-field" => b"11j",
        "sub-string" => b"33*iij",
        "create$"
        | "return"
        | "break"
        | "bind"
        | "assert"
        | "modify"
        | "duplicate"
        | "override-next-method" => b"0**",
        "length" | "length$" => b"11q",
        "subseq$" | "delete$" => b"33im",
        "nth" | "nth$" => b"22*im",
        "implode$" | "first$" | "rest$" | "expand$" => b"11m",
        "member" | "member$" => b"22*um",
        "subsetp" => b"22*mm",
        "format" => b"2**us",
        "read" | "readline" | "close" => b"01",
        "load" | "load-facts" | "eval" | "build" => b"11k",
        "assert-string" | "str-assert" | "explode$" | "str-explode" => b"11s",
        "agenda"
        | "rules"
        | "list-defrules"
        | "refresh-agenda"
        | "get-deftemplate-list"
        | "get-defglobal-list"
        | "get-defrule-list" => b"01w",
        "str-index" => b"22j",
        "str-compare" => b"23*jji",
        "insert$" => b"3**mi",
        "replace$" => b"4**mii",
        "delete-member$" => b"2**m",
        "replace-member$" => b"3**m",
        "funcall" => b"1**k",
        "call-specific-method" => b"2**wi",
        "deftemplate-slot-allowed-values"
        | "deftemplate-slot-multip"
        | "deftemplate-slot-singlep"
        | "deftemplate-slot-types"
        | "deftemplate-slot-default-value"
        | "deftemplate-slot-defaultp"
        | "deftemplate-slot-existp"
        | "deftemplate-slot-range"
        | "deftemplate-slot-cardinality" => b"22w",
        "retract" => b"1*z",
        "focus" => b"1*w",
        // CLIPS 6.30 registers deftemplate-slot-names with the designator code.
        "fact-existp" | "fact-relation" | "fact-slot-names" | "deftemplate-slot-names" => b"11z",
        "fact-index" => b"11y",
        "fact-slot-value" => b"22*zw",
        "save-facts" => b"1*wk",
        "random" => b"02i",
        "run" => b"01i",
        "facts" => b"04iu",
        _ => return None,
    })
}

/// A set of value types. CLIPS derives one from the type code of an argument
/// or of a function's result.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct ValueTypes(u8);

impl ValueTypes {
    pub(crate) const INTEGER: Self = Self(1);
    pub(crate) const FLOAT: Self = Self(1 << 1);
    pub(crate) const SYMBOL: Self = Self(1 << 2);
    pub(crate) const STRING: Self = Self(1 << 3);
    pub(crate) const INSTANCE_NAME: Self = Self(1 << 4);
    pub(crate) const FACT_ADDRESS: Self = Self(1 << 5);
    pub(crate) const MULTIFIELD: Self = Self(1 << 6);
    pub(crate) const VOID: Self = Self(1 << 7);

    const NUMBER: Self = Self::INTEGER.or(Self::FLOAT);
    const LEXEME: Self = Self::SYMBOL.or(Self::STRING);

    pub(crate) fn of_slot(kind: SlotValueType) -> Self {
        match kind {
            SlotValueType::Symbol => Self::SYMBOL,
            SlotValueType::String => Self::STRING,
            SlotValueType::Integer => Self::INTEGER,
            SlotValueType::Float => Self::FLOAT,
            SlotValueType::InstanceName => Self::INSTANCE_NAME,
            SlotValueType::FactAddress => Self::FACT_ADDRESS,
            // No system function returns one.
            SlotValueType::ExternalAddress => Self(0),
        }
    }

    const fn or(self, other: Self) -> Self {
        Self(self.0 | other.0)
    }

    pub(crate) const fn intersects(self, other: Self) -> bool {
        self.0 & other.0 != 0
    }
}

/// The types an argument restriction accepts, or `None` if it accepts any.
fn accepted_types(restriction: u8) -> Option<ValueTypes> {
    type T = ValueTypes;
    Some(match restriction {
        b'n' => T::NUMBER,
        b'i' => T::INTEGER,
        // A symbol may name `*` or be checked once the designator is evaluated.
        b'z' => T::FACT_ADDRESS.or(T::INTEGER).or(T::SYMBOL),
        b'w' => T::SYMBOL,
        b's' => T::STRING,
        b'p' => T::INSTANCE_NAME.or(T::SYMBOL),
        b'j' => T::LEXEME.or(T::INSTANCE_NAME),
        b'k' => T::LEXEME,
        b'q' => T::LEXEME.or(T::MULTIFIELD),
        b'm' => T::MULTIFIELD,
        b'y' => T::FACT_ADDRESS,
        _ => return None,
    })
}

/// The types that CLIPS 6.30 declares for the result of a system function, or
/// `None` if it declares none or the function is not one of CLIPS. `break` is
/// missing because it has a diagnostic of its own wherever it is an argument.
fn result_types(name: &str) -> Option<ValueTypes> {
    type T = ValueTypes;
    Some(match name {
        "!="
        | "<"
        | "<="
        | "<>"
        | "="
        | ">"
        | ">="
        | "eq"
        | "neq"
        | "and"
        | "or"
        | "not"
        | "evenp"
        | "oddp"
        | "integerp"
        | "floatp"
        | "numberp"
        | "symbolp"
        | "stringp"
        | "lexemep"
        | "instance-namep"
        | "multifieldp"
        | "subsetp"
        | "any-factp"
        | "fact-existp"
        | "fact-relation"
        | "next-methodp"
        | "build"
        | "load"
        | "load-facts"
        | "save-facts"
        | "close"
        | "focus"
        | "get-focus"
        | "pop-focus"
        | "get-current-module"
        | "set-current-module"
        | "gensym"
        | "gensym*"
        | "get-strategy"
        | "set-strategy"
        | "get-fact-duplication"
        | "set-fact-duplication"
        | "instance-name-to-symbol"
        | "deftemplate-slot-defaultp"
        | "deftemplate-slot-existp"
        | "deftemplate-slot-multip"
        | "deftemplate-slot-singlep" => T::SYMBOL,
        "**" | "sqrt" | "exp" | "log" | "log10" | "pi" | "float" | "sin" | "cos" | "tan"
        | "asin" | "acos" | "atan" | "sinh" | "cosh" | "tanh" | "asinh" | "acosh" | "atanh"
        | "deg-rad" | "rad-deg" | "deg-grad" | "grad-deg" | "time" => T::FLOAT,
        "div" | "integer" | "round" | "random" | "setgen" | "fact-index" | "length" | "length$"
        | "str-compare" | "str-length" => T::INTEGER,
        "+" | "-" | "*" | "/" | "abs" | "min" | "max" | "mod" => T::NUMBER,
        "upcase" | "lowcase" => T::LEXEME.or(T::INSTANCE_NAME),
        "str-cat" | "sym-cat" | "readline" => T::LEXEME,
        "format" | "implode$" | "sub-string" => T::STRING,
        "create$"
        | "delete$"
        | "delete-member$"
        | "explode$"
        | "str-explode"
        | "first$"
        | "rest$"
        | "insert$"
        | "replace$"
        | "replace-member$"
        | "subseq$"
        | "find-fact"
        | "find-all-facts"
        | "get-focus-stack"
        | "get-deftemplate-list"
        | "get-defglobal-list"
        | "get-defrule-list" => T::MULTIFIELD,
        "printout" | "retract" | "halt" | "reset" | "clear" | "run" | "facts" | "agenda"
        | "rules" | "list-defrules" | "list-focus-stack" | "clear-focus-stack"
        | "refresh-agenda" | "ppdefrule" | "undefrule" | "undeffacts" | "watch" | "unwatch"
        | "seed" => T::VOID,
        _ => return None,
    })
}

/// An explicit sequence expansion settles the number and types of a call's
/// arguments when it runs. CLIPS then knows nothing of the call's result.
pub(crate) fn expands_sequence(call: &FunctionCall) -> bool {
    call.args.iter().any(is_expansion)
}

/// Whether an argument supplies the fields of a multifield one by one.
pub(crate) fn is_expansion(argument: &ActionExpr) -> bool {
    matches!(argument, ActionExpr::FunctionCall(expansion) if expansion.name == "expand$")
}

/// The types that the value of `expression` can have, or `None` if CLIPS does
/// not know them at load.
pub(crate) fn expression_types(expression: &ActionExpr) -> Option<ValueTypes> {
    match expression {
        ActionExpr::Literal(literal) => Some(match &literal.value {
            LiteralKind::Integer(_) => ValueTypes::INTEGER,
            LiteralKind::Float(_) => ValueTypes::FLOAT,
            LiteralKind::Symbol(_) => ValueTypes::SYMBOL,
            LiteralKind::String(_) => ValueTypes::STRING,
            LiteralKind::InstanceName(_) => ValueTypes::INSTANCE_NAME,
        }),
        ActionExpr::FunctionCall(call) if !expands_sequence(call) => result_types(&call.name),
        // An expansion among the operands of a query has the same effect.
        ActionExpr::QueryAction {
            name,
            bindings,
            query,
            ..
        } if !is_expansion(query)
            && !bindings
                .iter()
                .any(|member| member.restrictions.iter().any(is_expansion)) =>
        {
            result_types(name)
        }
        _ => None,
    }
}

/// What CLIPS knows at load about the fields that one expression supplies to a
/// slot.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum SuppliedFields {
    /// One field, of these types if CLIPS checks them.
    One(Option<ValueTypes>),
    /// The fields of a multifield, which CLIPS does not look into.
    Multifield,
    Unknown,
}

pub(crate) fn supplied_fields(expression: &ActionExpr) -> SuppliedFields {
    match (expression_types(expression), expression) {
        (Some(ValueTypes::MULTIFIELD), _) => SuppliedFields::Multifield,
        // CLIPS counts the result of a void function as a field, and its slot
        // check overlooks functions declared as returning an INTEGER.
        (Some(ValueTypes::VOID | ValueTypes::INTEGER), ActionExpr::FunctionCall(_)) => {
            SuppliedFields::One(None)
        }
        (Some(types), _) => SuppliedFields::One(Some(types)),
        (None, _) => SuppliedFields::Unknown,
    }
}

/// Whether the value of `expression` can satisfy an argument restriction.
fn can_satisfy(expression: &ActionExpr, restriction: u8) -> bool {
    match (expression_types(expression), accepted_types(restriction)) {
        (Some(types), Some(accepted)) => types.intersects(accepted),
        _ => true,
    }
}

fn type_description(restriction: u8) -> &'static str {
    match restriction {
        b'n' => "integer or float",
        b'i' => "integer",
        b'w' => "symbol",
        b's' => "string",
        b'p' => "instance name or symbol",
        b'j' => "symbol, string, or instance name",
        b'k' => "symbol or string",
        b'q' => "multifield, symbol, or string",
        b'm' => "multifield",
        b'y' => "fact-address",
        b'z' => "fact-address, integer, or symbol",
        _ => "value",
    }
}

pub(crate) fn validate_call(call: &FunctionCall) -> Result<(), String> {
    if call.name == "set-strategy" {
        if let [ActionExpr::Literal(literal)] = call.args.as_slice() {
            if let LiteralKind::Symbol(name) = &literal.value {
                // Valid CLIPS strategies Ferric does not implement. Other bad
                // names load, and report ARGACCES5 when they run, as in CLIPS.
                if matches!(name.as_str(), "complexity" | "simplicity" | "random") {
                    return Err(format!(
                        "set-strategy does not support `{name}`; expected depth, breadth, lex, or mea"
                    ));
                }
            }
        }
    }
    // CLIPS checks these when it reads the call, and not by a restriction.
    let malformed = match (call.name.as_str(), call.args.first()) {
        ("assert", None) => Some("assert command"),
        ("bind", Some(ActionExpr::Variable(..) | ActionExpr::GlobalVariable(..))) => None,
        ("bind", _) => Some("bind function"),
        ("return", _) if call.args.len() > 1 => Some("return function"),
        _ => None,
    };
    if let Some(form) = malformed {
        return Err(format!(
            "[PRNTUTIL2] Syntax Error: Check appropriate syntax for {form}."
        ));
    }
    let Some(restrictions) = restrictions(&call.name) else {
        return Ok(());
    };
    // The operand of an expansion is still checked by the recursive caller.
    if expands_sequence(call) {
        return Ok(());
    }
    validate_arity(&call.name, call.args.len(), restrictions)?;
    let default = restrictions.get(2).copied().unwrap_or(b'*');
    for (index, argument) in call.args.iter().enumerate() {
        let restriction = restrictions.get(index + 3).copied().unwrap_or(default);
        if !can_satisfy(argument, restriction) {
            return Err(format!(
                "[ARGACCES5] Function {} expected argument #{} to be of type {}",
                call.name,
                index + 1,
                type_description(restriction)
            ));
        }
    }
    Ok(())
}

/// The first operand of an iteration form that cannot have the type it needs: a
/// bound of a `loop-for-count`, or the list of a `progn$` or `foreach`.
pub(crate) fn rejected_iteration_operand(expression: &ActionExpr) -> Option<&ActionExpr> {
    match expression {
        ActionExpr::LoopForCount { start, end, .. } => [start, end]
            .into_iter()
            .find(|bound| !can_satisfy(bound, b'i'))
            .map(|bound| &**bound),
        ActionExpr::Progn { list_expr, .. } if !can_satisfy(list_expr, b'm') => Some(list_expr),
        _ => None,
    }
}

/// Check the operands of an iteration form.
pub(crate) fn validate_iteration(expression: &ActionExpr) -> Result<(), (Span, String)> {
    if rejected_iteration_operand(expression).is_none() {
        return Ok(());
    }
    let (form, restriction) = match expression {
        ActionExpr::Progn { foreach, .. } => (ferric_rules_parser::field_loop_name(*foreach), b'm'),
        _ => ("loop-for-count", b'i'),
    };
    Err((
        crate::fact_initializer::expression_span(expression),
        format!(
            "[PRNTUTIL2] Syntax Error: Check appropriate syntax for {form}, which expects {}",
            type_description(restriction)
        ),
    ))
}

/// Recheck arity after explicit sequence expansion or dynamic funcall dispatch.
pub(crate) fn validate_runtime_arity(name: &str, count: usize) -> Result<(), String> {
    let Some(restrictions) = restrictions(name) else {
        return Ok(());
    };
    validate_arity(name, count, restrictions)
}

/// The minimum and maximum argument counts CLIPS registers for a built-in, or
/// `None` for a built-in whose count it does not restrict.
pub(crate) fn arity_range(name: &str) -> Option<(usize, Option<usize>)> {
    restrictions(name).map(count_range)
}

fn count_range(restrictions: &[u8]) -> (usize, Option<usize>) {
    let minimum = usize::from(restrictions[0] - b'0');
    let maximum = (restrictions[1] != b'*').then(|| usize::from(restrictions[1] - b'0'));
    (minimum, maximum)
}

fn validate_arity(name: &str, count: usize, restrictions: &[u8]) -> Result<(), String> {
    let (minimum, maximum) = count_range(restrictions);
    if count < minimum || maximum.is_some_and(|maximum| count > maximum) {
        let expected = match maximum {
            Some(maximum) if minimum == maximum => format!("exactly {minimum}"),
            Some(maximum) => format!("between {minimum} and {maximum}"),
            None => format!("at least {minimum}"),
        };
        return Err(format!(
            "[ARGACCES4] Function {name} expected {expected} argument(s), got {count}"
        ));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use ferric_rules_parser::{interpret_action_expr, parse_sexprs, FileId};

    fn expression(source: &str) -> ActionExpr {
        interpret_action_expr(&parse_sexprs(source, FileId(0)).exprs[0]).unwrap()
    }

    #[test]
    fn a_nested_result_is_checked_only_when_clips_declares_its_type() {
        for (source, types) in [
            ("(+ 1 2)", Some(ValueTypes::NUMBER)),
            ("(> 1 2)", Some(ValueTypes::SYMBOL)),
            ("(any-factp ((?f p)) TRUE)", Some(ValueTypes::SYMBOL)),
            ("(find-fact ((?f p)) TRUE)", Some(ValueTypes::MULTIFIELD)),
            ("(any-factp ((?f $?*names*)) TRUE)", None),
            ("(any-factp ((?f p) (?g q (expand$ ?x))) TRUE)", None),
            ("(find-fact ((?f p)) (expand$ ?x))", None),
            ("(printout t a)", Some(ValueTypes::VOID)),
            ("[i]", Some(ValueTypes::INSTANCE_NAME)),
            ("(str-cat (expand$ ?x))", None),
            ("(nth$ 1 ?x)", None),
            ("(user-function)", None),
            ("(floor 1.5)", None),
            ("(if TRUE then 1)", None),
            ("?x", None),
            ("?*x*", None),
        ] {
            assert_eq!(expression_types(&expression(source)), types, "{source}");
        }
    }
}
