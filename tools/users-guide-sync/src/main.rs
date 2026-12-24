//! Verifies that code blocks published in the documentation still match the
//! example projects under `examples/users-guide/`, which CI compiles and runs.
//!
//! How it works
//! ------------
//!
//! A fenced code block in a Markdown document may be tagged with an HTML
//! comment immediately preceding it:
//!
//! ````text
//! <!-- example: 01-minimal-embedding/src/main.rs -->
//! ```rust
//! fn main() { /* ... */ }
//! ```
//! ````
//!
//! On the site's landing page the code lives in the component script, so the
//! tag is a line comment above the constant:
//!
//! ````text
//! // example-region: 00-landing/src/main.rs
//! const rustExample = String.raw`...`;
//! ````
//!
//! The marker is interpreted as a path relative to `examples/users-guide/`.
//! The block's content is normalized by trimming each line and dropping blank
//! lines; the same normalized form must appear as a substring in the named file.
//! A fragment can lose lines without failing that test, so blocks that readers
//! use as they stand have stricter tags. A block tagged `example-file:` must
//! equal the named file, and one tagged `example-region:` must equal the part of
//! the file between the lines `// begin example` and `// end example`.
//!
//! Untagged blocks are ignored, so explanatory snippets without a backing
//! example don't break the build. The number of tagged blocks in each document
//! is recorded below, so losing a marker is an error.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

const EXAMPLES_ROOT: &str = "examples/users-guide";
const REGION_BEGIN: &str = "// begin example";
const REGION_END: &str = "// end example";

/// How a document embeds its code blocks.
enum Syntax {
    /// Fenced code blocks tagged with HTML comments.
    Markdown,
    /// `String.raw` constants tagged with line comments.
    Astro,
}

struct Document {
    /// Path relative to the workspace root.
    path: &'static str,
    syntax: Syntax,
    /// Number of tagged blocks. Change it when adding or removing one.
    blocks: usize,
}

const DOCUMENTS: &[Document] = &[
    Document {
        path: "docs/users-guide.md",
        syntax: Syntax::Markdown,
        blocks: 22,
    },
    Document {
        path: "site/src/content/docs/docs/getting-started.md",
        syntax: Syntax::Markdown,
        blocks: 2,
    },
    Document {
        path: "site/src/pages/index.astro",
        syntax: Syntax::Astro,
        blocks: 2,
    },
];

fn workspace_root() -> PathBuf {
    // CARGO_MANIFEST_DIR points at tools/users-guide-sync/; pop two levels.
    let manifest_dir = env!("CARGO_MANIFEST_DIR");
    Path::new(manifest_dir)
        .parent()
        .and_then(Path::parent)
        .map_or_else(|| PathBuf::from(manifest_dir), Path::to_path_buf)
}

fn examples_root() -> PathBuf {
    workspace_root().join(EXAMPLES_ROOT)
}

/// How much of the example file a block must reproduce.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Extent {
    /// Any run of lines.
    Fragment,
    /// Everything between the region comments.
    Region,
    /// Everything.
    File,
}

/// The tag that ties a code block to an example file.
#[derive(Debug, PartialEq, Eq)]
struct Marker {
    /// Path of the example file, relative to the examples root.
    example: String,
    extent: Extent,
}

impl Marker {
    /// Parse the text inside a comment, which is an error when it names an
    /// example file after an unknown tag.
    fn parse(comment: &str) -> anyhow::Result<Option<Self>> {
        let Some((tag, example)) = comment.split_once(':') else {
            return Ok(None);
        };
        let (tag, example) = (tag.trim(), example.trim());
        let extent = match tag {
            "example" => Extent::Fragment,
            "example-region" => Extent::Region,
            "example-file" => Extent::File,
            _ if examples_root().join(example).is_file() => {
                anyhow::bail!("`{tag}: {example}` is not an example marker")
            }
            _ => return Ok(None),
        };
        Ok(Some(Self {
            example: example.to_string(),
            extent,
        }))
    }
}

#[derive(Debug)]
struct Block {
    marker: Marker,
    /// Fence info string (e.g. "rust", "clips", "toml"). Used in messages.
    info: String,
    /// Normalized block content the file must contain.
    content: String,
    /// Line in the document where the block opened.
    line: usize,
}

struct PendingBlock {
    info: String,
    marker: Marker,
    body: String,
    open_line: usize,
}

/// Parse the marker in a comment, if the line held one.
fn parse_marker(comment: Option<&str>, line_no: usize) -> anyhow::Result<Option<Marker>> {
    comment
        .map_or(Ok(None), Marker::parse)
        .map_err(|e| anyhow::anyhow!("{e}, at line {line_no}"))
}

fn parse_markdown(source: &str) -> anyhow::Result<Vec<Block>> {
    let mut blocks = Vec::new();
    let mut pending_marker: Option<Marker> = None;
    let mut in_block: Option<PendingBlock> = None;

    for (idx, line) in source.lines().enumerate() {
        let line_no = idx + 1;
        let trimmed = line.trim();

        if in_block.is_some() {
            let is_fence_close =
                trimmed.starts_with("```") && trimmed.trim_end_matches('`').is_empty();
            if is_fence_close {
                let pb = in_block.take().expect("checked above");
                blocks.push(Block {
                    marker: pb.marker,
                    info: pb.info,
                    content: normalize(&pb.body),
                    line: pb.open_line,
                });
            } else {
                let pb = in_block.as_mut().expect("checked above");
                pb.body.push_str(line);
                pb.body.push('\n');
            }
            continue;
        }

        // Track marker comments. Format:
        //   <!-- example: <relative path> -->
        let comment = trimmed
            .strip_prefix("<!--")
            .and_then(|rest| rest.strip_suffix("-->"));
        if let Some(marker) = parse_marker(comment, line_no)? {
            pending_marker = Some(marker);
            continue;
        }

        if let Some(rest) = trimmed.strip_prefix("```") {
            if let Some(marker) = pending_marker.take() {
                in_block = Some(PendingBlock {
                    info: rest.trim().to_string(),
                    marker,
                    body: String::new(),
                    open_line: line_no,
                });
            }
            continue;
        }

        // Lose the marker if there's intervening prose.
        if !trimmed.is_empty() && pending_marker.is_some() {
            pending_marker = None;
        }
    }

    if let Some(pb) = in_block {
        anyhow::bail!(
            "unterminated code block at line {} (marker {})",
            pb.open_line,
            pb.marker.example
        );
    }

    Ok(blocks)
}

fn parse_astro(source: &str) -> anyhow::Result<Vec<Block>> {
    let mut blocks = Vec::new();
    let mut lines = source.lines().zip(1..);

    while let Some((line, marker_line)) = lines.next() {
        let comment = line.trim().strip_prefix("//");
        let Some(marker) = parse_marker(comment, marker_line)? else {
            continue;
        };
        let opening = lines
            .next()
            .and_then(|(line, line_no)| Some((line.split_once("String.raw`")?.1, line_no)));
        let Some((mut rest, open_line)) = opening else {
            anyhow::bail!("no String.raw constant follows the marker at line {marker_line}");
        };

        let mut body = String::new();
        while !rest.contains('`') {
            body.push_str(rest);
            body.push('\n');
            let Some((line, _)) = lines.next() else {
                anyhow::bail!(
                    "unterminated String.raw constant at line {open_line} (marker {})",
                    marker.example
                );
            };
            rest = line;
        }
        body.push_str(rest.split('`').next().unwrap_or_default());
        if body.contains("${") {
            anyhow::bail!("the String.raw constant at line {open_line} interpolates a value");
        }

        blocks.push(Block {
            marker,
            info: "String.raw".to_string(),
            content: normalize(&body),
            line: open_line,
        });
    }

    Ok(blocks)
}

/// Normalize a code block for comparison.
///
/// The goal is for a snippet to match its example regardless of indent or
/// extra blank lines. We do not want every cosmetic difference (e.g. wrapping
/// the snippet inside a `fn main()` in the example) to fail the check.
///
/// Steps:
/// 1. Trim each line on both sides.
/// 2. Drop blank lines outright.
/// 3. Re-join with single newlines.
fn normalize(input: &str) -> String {
    let mut out = String::new();
    for line in input.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        out.push_str(trimmed);
        out.push('\n');
    }
    out
}

/// The part of an example between its region comments, if it has just one.
fn region(source: &str) -> Option<&str> {
    let (_, rest) = source.split_once(REGION_BEGIN)?;
    let (region, after) = rest.split_once(REGION_END)?;
    (!region.contains(REGION_BEGIN) && !after.contains(REGION_BEGIN)).then_some(region)
}

fn check_block(document: &str, block: &Block, examples_root: &Path) -> anyhow::Result<()> {
    let location = format!("{document}:{}", block.line);
    let example = &block.marker.example;
    if block.content.is_empty() {
        anyhow::bail!("{location} — block tagged with {example} is empty");
    }
    let target = examples_root.join(example);
    if !target.is_file() {
        anyhow::bail!("{location} — block points at {example} but the file does not exist");
    }
    let source = fs::read_to_string(&target)?;

    let (matches, problem) = match block.marker.extent {
        Extent::Fragment => {
            // Substring match on normalized text. Drop the very last newline of
            // the block so the file's body doesn't need to end exactly with the
            // snippet.
            let needle = block.content.trim_end_matches('\n');
            (normalize(&source).contains(needle), "does not appear in")
        }
        Extent::Region => {
            let Some(region) = region(&source) else {
                anyhow::bail!(
                    "{location} — {example} needs one region between \
                     `{REGION_BEGIN}` and `{REGION_END}`"
                );
            };
            (
                normalize(region) == block.content,
                "does not equal the region in",
            )
        }
        Extent::File => (normalize(&source) == block.content, "does not equal"),
    };
    if !matches {
        let preview = block.content.lines().take(4).collect::<Vec<_>>().join("\n");
        anyhow::bail!(
            "{location} — `{}` block {problem} {example} (normalized).\n\
             First lines of the block:\n{preview}\n\
             Tip: change the document and the example together, or remove the\n\
             `example` marker from this block.",
            block.info,
        );
    }
    Ok(())
}

/// Check one document, returning its number of tagged blocks.
fn check_document(
    document: &Document,
    source: &str,
    examples_root: &Path,
    errors: &mut Vec<String>,
) -> usize {
    let path = document.path;
    let parsed = match document.syntax {
        Syntax::Markdown => parse_markdown(source),
        Syntax::Astro => parse_astro(source),
    };
    let blocks = match parsed {
        Ok(blocks) => blocks,
        Err(e) => {
            errors.push(format!("{path}: {e}"));
            return 0;
        }
    };
    if blocks.len() != document.blocks {
        errors.push(format!(
            "{path}: found {} annotated code block(s), expected {}. Did a marker \
             go missing? If the change is intended, update the number in \
             tools/users-guide-sync/src/main.rs.",
            blocks.len(),
            document.blocks
        ));
    }
    for block in &blocks {
        if let Err(e) = check_block(path, block, examples_root) {
            errors.push(e.to_string());
        }
    }
    blocks.len()
}

fn run_check() -> anyhow::Result<()> {
    let root = workspace_root();
    let examples_root = examples_root();
    let mut errors = Vec::new();
    let mut checked = 0;

    for document in DOCUMENTS {
        let source = fs::read_to_string(root.join(document.path))
            .map_err(|e| anyhow::anyhow!("could not read {}: {e}", document.path))?;
        checked += check_document(document, &source, &examples_root, &mut errors);
    }

    if !errors.is_empty() {
        for err in &errors {
            eprintln!("{err}\n");
        }
        anyhow::bail!("{} problem(s) in the published example code", errors.len());
    }

    println!(
        "users-guide-sync: {checked} annotated block(s) in {} documents match their example \
         file(s).",
        DOCUMENTS.len()
    );
    Ok(())
}

fn print_usage() {
    eprintln!("Usage: users-guide-sync <check>");
}

fn main() -> ExitCode {
    let mut args = std::env::args().skip(1);
    let cmd = args.next();
    match cmd.as_deref() {
        Some("check") => match run_check() {
            Ok(()) => ExitCode::SUCCESS,
            Err(e) => {
                eprintln!("error: {e}");
                ExitCode::FAILURE
            }
        },
        Some(other) => {
            eprintln!("unknown command: {other}");
            print_usage();
            ExitCode::FAILURE
        }
        None => {
            print_usage();
            ExitCode::FAILURE
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalize_strips_per_line_whitespace_and_blank_lines() {
        let input = "    fn main() {\n\n        let x = 1;\n    }\n";
        let got = normalize(input);
        assert_eq!(got, "fn main() {\nlet x = 1;\n}\n");
    }

    #[test]
    fn normalize_handles_indentation_at_use_site() {
        // Guide-side block with 0 indent, example with 4-space indent
        // inside a function body — both should normalize identically.
        let guide = "if x {\n    y;\n}\n";
        let example = "fn main() {\n    if x {\n        y;\n    }\n}\n";
        let n_guide = normalize(guide);
        let n_example = normalize(example);
        assert!(n_example.contains(n_guide.trim_end_matches('\n')));
    }

    #[test]
    fn parse_finds_marked_block() {
        let src = "blah\n\
             <!-- example: 01-minimal-embedding/src/main.rs -->\n\
             ```rust\n\
             fn main() {}\n\
             ```\n";
        let blocks = parse_markdown(src).unwrap();
        assert_eq!(blocks.len(), 1);
        assert_eq!(blocks[0].info, "rust");
        assert_eq!(blocks[0].marker, marker(Extent::Fragment));
        assert_eq!(blocks[0].content, "fn main() {}\n");
        assert_eq!(blocks[0].line, 3);
    }

    #[test]
    fn parse_skips_unmarked_block() {
        let src = "```rust\nfn main() {}\n```\n";
        let blocks = parse_markdown(src).unwrap();
        assert!(blocks.is_empty());
    }

    #[test]
    fn marker_drops_when_followed_by_prose_before_fence() {
        let src = "<!-- example: foo/bar.rs -->\n\
             some words intervene\n\
             ```rust\nfn x() {}\n```\n";
        let blocks = parse_markdown(src).unwrap();
        assert!(blocks.is_empty(), "marker should not bind across prose");
    }

    #[test]
    fn parse_astro_reads_marked_constants() {
        let src = "---\n\
             // a plain comment\n\
             const other = String.raw`ignored`;\n\
             // example: 01-minimal-embedding/src/main.rs\n\
             const rust = String.raw`fn main() {\n\
             \n    let x = 1;\n}`;\n\
             ---\n";
        let blocks = parse_astro(src).unwrap();
        assert_eq!(blocks.len(), 1);
        assert_eq!(blocks[0].marker, marker(Extent::Fragment));
        assert_eq!(blocks[0].content, "fn main() {\nlet x = 1;\n}\n");
        assert_eq!(blocks[0].line, 5);
    }

    #[test]
    fn parse_astro_rejects_what_it_cannot_compare() {
        for (constant, message) in [
            ("const x = 1;\n", "no String.raw constant"),
            ("const x = String.raw`open\n", "unterminated"),
            ("const x = String.raw`${value}`;\n", "interpolates"),
        ] {
            let error = parse_astro(&format!("// example: a.rs\n{constant}")).unwrap_err();
            assert!(error.to_string().contains(message), "{error}");
        }
    }

    fn marker(extent: Extent) -> Marker {
        Marker {
            example: "01-minimal-embedding/src/main.rs".to_string(),
            extent,
        }
    }

    /// Check a Markdown document holding one block that is meant to come from
    /// the `01-minimal-embedding` example.
    fn check(tag: &str, blocks: usize, code: &str) -> Vec<String> {
        let document = Document {
            path: "page.md",
            syntax: Syntax::Markdown,
            blocks,
        };
        let source =
            format!("<!-- {tag}: 01-minimal-embedding/src/main.rs -->\n```rust\n{code}```\n");
        let mut errors = Vec::new();
        check_document(&document, &source, &examples_root(), &mut errors);
        errors
    }

    #[test]
    fn fragments_and_whole_files_are_compared_differently() {
        let path = examples_root().join("01-minimal-embedding/src/main.rs");
        let whole = fs::read_to_string(path).unwrap();
        let fragment = "use ferric_rules::runtime::{Engine, RunLimit};\n";
        assert!(whole.contains(fragment));

        assert_eq!(check("example", 1, &whole), Vec::<String>::new());
        assert_eq!(check("example", 1, fragment), Vec::<String>::new());
        assert_eq!(check("example-file", 1, &whole), Vec::<String>::new());
        let errors = check("example-file", 1, fragment);
        assert_eq!(errors.len(), 1);
        assert!(errors[0].contains("page.md:2 — `rust` block does not equal"));
    }

    #[test]
    fn landing_snippet_cannot_lose_any_line() {
        let document = Document {
            path: "page.astro",
            syntax: Syntax::Astro,
            blocks: 1,
        };
        let whole = fs::read_to_string(examples_root().join("00-landing/src/main.rs")).unwrap();
        let lines: Vec<_> = region(&whole).unwrap().trim().lines().collect();
        assert!(lines[0].trim().starts_with("use "));
        let check_lines = |lines: &[&str]| {
            let source = format!(
                "// example-region: 00-landing/src/main.rs\nconst x = String.raw`{}`;\n",
                lines.join("\n")
            );
            let mut errors = Vec::new();
            check_document(&document, &source, &examples_root(), &mut errors);
            errors
        };
        assert_eq!(check_lines(&lines), Vec::<String>::new());
        for shorter in [&lines[1..], &lines[..lines.len() - 1]] {
            let errors = check_lines(shorter);
            assert_eq!(errors.len(), 1);
            assert!(errors[0].contains("does not equal the region in 00-landing"));
        }
        let errors = check("example-region", 1, "fn main()\n");
        assert!(errors[0].contains("needs one region"), "{errors:?}");
    }

    #[test]
    fn a_region_has_one_begin_and_one_end() {
        assert_eq!(
            region("a\n// begin example\nb\n// end example\nc\n"),
            Some("\nb\n")
        );
        for source in [
            "b\n// end example\n",
            "// begin example\nb\n",
            "// end example\n// begin example\n",
            "// begin example\n// begin example\n// end example\n",
            "// begin example\n// end example\n// begin example\n// end example\n",
        ] {
            assert_eq!(region(source), None, "{source}");
        }
    }

    #[test]
    fn drift_miscounted_markers_and_empty_blocks_are_errors() {
        for (tag, blocks, code, message) in [
            ("example", 1, "fn drifted() {}\n", "does not appear in"),
            ("example", 2, "fn main()\n", "expected 2"),
            ("example", 0, "fn main()\n", "expected 0"),
            (
                "exmaple",
                0,
                "fn main()\n",
                "not an example marker, at line 1",
            ),
            ("example", 1, "\n", "is empty"),
        ] {
            let errors = check(tag, blocks, code);
            assert_eq!(errors.len(), 1, "{errors:?}");
            assert!(errors[0].contains(message), "{errors:?}");
        }
    }
}
