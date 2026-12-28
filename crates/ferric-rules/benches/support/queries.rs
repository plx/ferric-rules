use std::fmt::Write as _;

/// The same numeric scan with and without an escaping multifield.
pub fn counted_rows() -> String {
    let mut source = super::phases::grouped_items(10_000);
    source.push_str(
        "\n(deffunction count-rows (?limit)
            (length$ (find-all-facts ((?x item)) (< ?x:id ?limit))))
         (deffunction select-rows (?limit)
            (find-all-facts ((?x item)) (< ?x:id ?limit)))",
    );
    source
}

pub fn check_rows(result: &ferric_rules::core::Value, count: u64) {
    use ferric_rules::core::Value;

    let Value::Multifield(fields) = result else {
        panic!("expected a multifield");
    };
    assert!(fields
        .iter()
        .map(|value| {
            let Value::FactAddress(address) = value else {
                panic!("expected a fact address");
            };
            address.public_index().unwrap()
        })
        .eq(1..=count));
}

/// The predicate depends on the outer member alone. Both members still
/// contribute one address per matching tuple.
pub fn outer_product() -> String {
    let mut source =
        String::from("(deftemplate p (slot v)) (deftemplate q (slot v)) (deffacts rows\n");
    for i in 0..100 {
        writeln!(source, "(p (v {i})) (q (v {i}))").unwrap();
    }
    source.push_str(
        ")\n(deffunction query (?limit)
             (find-all-facts ((?x p) (?y q)) (< ?x:v ?limit)))",
    );
    source
}

pub fn product(n: usize) -> String {
    let mut source =
        String::from("(deftemplate p (slot v))\n(deftemplate q (slot v))\n(deffacts seed\n");
    for i in 0..n {
        writeln!(source, "(p (v {i})) (q (v {i}))").unwrap();
    }
    source.push_str(
        ")\n(defrule scan => (do-for-all-facts ((?x p) (?y q)) FALSE (printout t never crlf)))\n",
    );
    source
}

pub fn wide_rows() -> String {
    let mut wide = String::from("(deftemplate row (slot id) (multislot fields))\n(deffacts seed\n");
    for i in 0..1_000 {
        write!(wide, "(row (id {i}) (fields").unwrap();
        for field in 0..100 {
            write!(wide, " {field}").unwrap();
        }
        wide.push_str("))\n");
    }
    wide.push_str(")\n(deffunction query (?n) (length$ (find-all-facts ((?f row)) (< ?f:id ?n))))");
    wide
}

pub fn expressions(items: String, wide: String) -> [(&'static str, String, i64); 3] {
    let mut pairs =
        String::from("(deftemplate p (slot v))\n(deftemplate q (slot v))\n(deffacts seed\n");
    for i in 0..100 {
        writeln!(pairs, "(p (v {i})) (q (v {}))", i + 100).unwrap();
    }
    pairs.push_str(
        ")\n(deffunction query (?n) (if (any-factp ((?x p) (?y q)) (= ?x:v ?y:v)) then 1 else 0))",
    );
    [
        ("find_all_10k", items, 100),
        ("any_product_100x100", pairs, 0),
        ("find_all_wide_1k", wide, 7),
    ]
    .map(|(name, mut source, expected)| {
        source.push_str("\n(defrule ask => (assert (answer (query 7))))");
        (name, source, expected)
    })
}
