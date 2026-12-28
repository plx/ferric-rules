use std::fmt::Write as _;

pub const GROUPS: [usize; 3] = [2, 10, 100];
pub const COUNT_GROUP: &str = "(query 1)";
pub const GROUP_ADDRESSES: &str = "(select-group 1)";

pub fn selective_rows(n: usize, groups: usize) -> String {
    let mut source = super::phases::items_by_group(n, groups);
    source
        .push_str("\n(deffunction select-group (?n) (find-all-facts ((?f item)) (= ?f:group ?n)))");
    source
}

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

/// Disjoint integer ranges with an optional single equal pair, zero-based.
pub fn equality_product(n: usize, hit: Option<(usize, usize)>) -> String {
    let mut pairs =
        String::from("(deftemplate p (slot v))\n(deftemplate q (slot v))\n(deffacts seed\n");
    for i in 0..n {
        let right = match hit {
            Some((x, y)) if i == y => x,
            _ => n + i,
        };
        writeln!(pairs, "(p (v {i})) (q (v {right}))").unwrap();
    }
    pairs.push_str(
        ")\n(deffunction query (?n) (if (any-factp ((?x p) (?y q)) (= ?x:v ?y:v)) then 1 else 0))",
    );
    pairs
}

pub fn equality_cases() -> impl Iterator<Item = (String, usize, Option<(usize, usize)>)> {
    [4, 8, 16, 25, 100, 400, 800]
        .into_iter()
        .map(|n| (format!("disjoint_{n}"), n, None))
        .chain([4, 100, 400].into_iter().flat_map(|n| {
            [
                (format!("first_{n}"), n, Some((0, 0))),
                (format!("second_{n}"), n, Some((0, 1))),
                (format!("last_{n}"), n, Some((n - 1, n - 1))),
            ]
        }))
        // Adjacent tuples on either side of the temporary table build.
        .chain([8, 100, 400, 4096].into_iter().flat_map(|n| {
            [
                (format!("row_end_{n}"), n, Some((0, n - 1))),
                (format!("second_outer_{n}"), n, Some((1, 0))),
            ]
        }))
}

pub fn expressions(items: String, wide: String) -> [(&'static str, String, i64); 3] {
    [
        ("find_all_10k", items, 100),
        ("any_product_100x100", equality_product(100, None), 0),
        ("find_all_wide_1k", wide, 7),
    ]
    .map(|(name, mut source, expected)| {
        source.push_str("\n(defrule ask => (assert (answer (query 7))))");
        (name, source, expected)
    })
}
