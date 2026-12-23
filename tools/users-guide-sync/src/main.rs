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
//! // example: 00-landing/src/main.rs
//! const rustExample = String.raw`...`;
//! ````
//!
//! The marker is interpreted as a path relative to `examples/users-guide/`.
//! The block's content is normalized by trimming each line and dropping blank
//! lines; the same normalized form must appear as a substring in the named file.
//! A block tagged `example-file:` instead of `example:` is presented to readers
//! as a complete file, so it must equal the named file (after normalization).
//!
//! Untagged blocks are ignored, so explanatory snippets without a backing
//! example don't break the build. Each document must still contain its minimum
//! number of tagged blocks, so losing a marker is an error.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

const EXAMPLES_ROOT: &str = "examples/users-guide";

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
    /// Fewest tagged blocks the document may contain.
    min_blocks: usize,
}

const DOCUMENTS: &[Document] = &[
    Document {
        path: "docs/users-guide.md",
        syntax: Syntax::Markdown,
        min_blocks: 1,
    },
    Document {
        path: "site/src/content/docs/docs/getting-started.md",
        syntax: Syntax::Markdown,
        min_blocks: 2,
    },
    Document {
        path: "site/src/pages/index.astro",
        syntax: Syntax::Astro,
        min_blocks: 2,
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

/// The tag that ties a code block to an example file.
#[derive(Debug, PartialEq, Eq)]
struct Marker {
    /// Path of the example file, relative to the examples root.
    example: String,
    /// Whether the block must equal the file instead of appearing in it.
    whole_file: bool,
}

impl Marker {
    /// Parse the text inside a comment.
    fn parse(comment: &str) -> Option<Self> {
        let comment = comment.trim();
        let (path, whole_file) = match comment.strip_prefix("example-file:") {
            Some(path) => (path, true),
            None => (comment.strip_prefix("example:")?, false),
        };
        Some(Self {
            example: path.trim().to_string(),
            whole_file,
        })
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
        if let Some(marker) = comment.and_then(Marker::parse) {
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
        let Some(marker) = comment.and_then(Marker::parse) else {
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
    let normalized_body = normalize(&fs::read_to_string(&target)?);

    let (matches, problem) = if block.marker.whole_file {
        (normalized_body == block.content, "does not equal")
    } else {
        // Substring match on normalized text. Drop the very last newline of the
        // block so the file's body doesn't need to end exactly with the snippet.
        let needle = block.content.trim_end_matches('\n');
        (normalized_body.contains(needle), "does not appear in")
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
    if blocks.len() < document.min_blocks {
        errors.push(format!(
            "{path}: found {} annotated code block(s), expected at least {}. \
             Did the markers go missing?",
            blocks.len(),
            document.min_blocks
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
    let examples_root = root.join(EXAMPLES_ROOT);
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
        assert_eq!(blocks[0].marker, marker(false));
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
        assert_eq!(blocks[0].marker, marker(false));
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

    fn marker(whole_file: bool) -> Marker {
        Marker {
            example: "01-minimal-embedding/src/main.rs".to_string(),
            whole_file,
        }
    }

    /// Check a Markdown document holding one block that is meant to come from
    /// the `01-minimal-embedding` example.
    fn check(tag: &str, min_blocks: usize, code: &str) -> Vec<String> {
        let document = Document {
            path: "page.md",
            syntax: Syntax::Markdown,
            min_blocks,
        };
        let source =
            format!("<!-- {tag}: 01-minimal-embedding/src/main.rs -->\n```rust\n{code}```\n");
        let mut errors = Vec::new();
        let examples_root = workspace_root().join(EXAMPLES_ROOT);
        check_document(&document, &source, &examples_root, &mut errors);
        errors
    }

    #[test]
    fn fragments_and_whole_files_are_compared_differently() {
        let path = workspace_root()
            .join(EXAMPLES_ROOT)
            .join("01-minimal-embedding/src/main.rs");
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
    fn drift_missing_markers_and_empty_blocks_are_errors() {
        for (tag, min_blocks, code, message) in [
            ("example", 1, "fn drifted() {}\n", "does not appear in"),
            ("example", 2, "fn main()\n", "expected at least 2"),
            ("exmaple", 1, "fn main()\n", "expected at least 1"),
            ("example", 1, "\n", "is empty"),
        ] {
            let errors = check(tag, min_blocks, code);
            assert_eq!(errors.len(), 1, "{errors:?}");
            assert!(errors[0].contains(message), "{errors:?}");
        }
    }
}
