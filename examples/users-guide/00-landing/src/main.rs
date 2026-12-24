//! The Rust snippet from the documentation site's landing page.
//!
//! Source: `rustExample` in site/src/pages/index.astro.

// The page wraps the calls to fit its code panel, so keep its line breaks.
#[rustfmt::skip]
fn main() -> Result<(), Box<dyn std::error::Error>> {
    // begin example
    use ferric_rules::runtime::{Engine, RunLimit};

    let mut engine = Engine::with_rules(
        include_str!("rules.clp"),
    )?;
    let kiln = engine.symbol_value("kiln-1")?;
    engine.assert_ordered(
        "reading",
        vec![kiln, 82_i64.into()],
    )?;

    engine.run(RunLimit::Count(100))?;
    assert_eq!(engine.find_facts("alert")?.len(), 1);
    // end example

    Ok(())
}
