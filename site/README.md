# ferric-rules site

Static Astro/Starlight site generated from `static-tool-page-template`.

## Common commands

From the repository root, with Bazel, as CI does:

```sh
bazel test //site/...    # formatting, spelling, types, build and browser tests
bazel build //site:dist  # the site, in bazel-bin/site/dist
```

In this directory, with npm, for work on the sources:

```sh
npm ci
npm run dev -- --host 127.0.0.1  # live reload
npm run format                   # rewrite with prettier
npm run validate                 # every check
```

The site is configured for `https://plx.github.io/ferric-rules/` with the GitHub Pages base path `/ferric-rules`.

The generated Playwright suite runs against mobile, tablet, and desktop projects.
`npm test` needs `npx playwright install chromium` once. Bazel downloads the
browser itself, but takes its system libraries from the machine; if
`browser_test` cannot start it, run `npx playwright install-deps chromium`.

## Dependencies

`package-lock.json` is the source of truth. After changing `package.json`, run
`npm install` to update it. Two files that only Bazel reads follow from it. A test
fails when any of the three is stale:

- `pnpm-lock.yaml`, written by `bazel run @pnpm -- --dir "$PWD/site" import`;
- `chromium.json`, the browser for the locked Playwright, written by
  `bazel run //site:update_chromium_pin`.

`scripts/update-dependencies.sh` runs both. An npm `overrides` entry in
`package.json` also needs its equivalent in `pnpm-workspace.yaml`.

## Toolchain notes

- **Astro 7 / Starlight 0.42 / TypeScript 7.** The site targets Node 24 (Active
  LTS). `npm run build` uses Astro 7 (Vite 8 + the Rust compiler).
- **Two type-checkers, on purpose.** `npm run check` runs `astro check`, which is
  Volar-based and still requires the TypeScript 6 programmatic API (Volar tools
  cannot consume TypeScript 7 until its stable programmatic API lands, tracked in
  [withastro/roadmap#1321](https://github.com/withastro/roadmap/discussions/1321)).
  `npm run typecheck` runs the TypeScript 7 native compiler (`tsgo`, from
  `@typescript/native-preview`) over the plain `.ts`/`.mjs` sources. Both run in
  CI. Once `@astrojs/check` supports TypeScript 7, collapse these back into a
  single `typescript@^7` dependency and drop `@typescript/native-preview`.
- **`astro dev` daemonizes in agent/CI-like environments.** Astro 7 detects such
  environments and starts the dev server in the background, returning
  immediately. Manage it with `astro dev status`, `astro dev logs`, and
  `astro dev stop`. Because of this, the Playwright suite serves the built site
  with `vite preview --strictPort --base /ferric-rules` in the foreground
  rather than `astro dev`.
