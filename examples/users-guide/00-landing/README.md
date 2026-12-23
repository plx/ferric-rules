# 00 — Landing page snippet (documentation site)

The CLIPS and Rust snippets from the site's
[landing page](../../../site/src/pages/index.astro).

Run from this directory:

```sh
just check-example
```

`src/rules.clp` must equal the page's `clipsExample`. `src/main.rs` wraps its
`rustExample` in a `main` function and keeps the page's line breaks. Change the
page and the files together.
