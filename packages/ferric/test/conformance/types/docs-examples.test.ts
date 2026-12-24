/**
 * Type-checks the usage examples published in the documentation.
 *
 * Every `typescript` fence that imports `@ferric-rules/node` is compiled as an
 * ES module under `--strict` and NodeNext resolution. The modules exist only in
 * memory, placed at the package root so that the import resolves through this
 * package's own `exports` map to the built `dist/index.d.ts`. Fences without
 * that import show single declarations and are not complete programs.
 */
import { test } from "node:test";
import * as assert from "node:assert/strict";
import { existsSync, readFileSync } from "node:fs";
import { join, relative, resolve } from "node:path";
import ts from "typescript";

const packageRoot = resolve(__dirname, "../../..");
const repositoryRoot = resolve(packageRoot, "../..");
const importsPackage = /^import\s[^;]*\sfrom\s+["']@ferric-rules\/node["']/m;

/** Documents with usage examples, and how many each is known to contain. */
const documents = [
  { path: "docs/typescript-binding-api.md", minimum: 5 },
  { path: "packages/ferric/README.md", minimum: 1 },
];

interface Example {
  /** 1-based line of the opening fence. */
  line: number;
  source: string;
}

function usageExamples(markdown: string): Example[] {
  const examples: Example[] = [];
  let open: { line: number; body: string[] } | undefined;
  markdown.split(/\r?\n/).forEach((text, index) => {
    if (open === undefined) {
      if (text === "```typescript") open = { line: index + 1, body: [] };
    } else if (text === "```") {
      const source = open.body.join("\n");
      if (importsPackage.test(source)) {
        examples.push({ line: open.line, source });
      }
      open = undefined;
    } else {
      open.body.push(text);
    }
  });
  return examples;
}

/** Compile one module per name and return its diagnostics, one per line. */
function compile(modules: Map<string, string>): Map<string, string[]> {
  const options: ts.CompilerOptions = {
    strict: true,
    noEmit: true,
    skipLibCheck: true,
    target: ts.ScriptTarget.ES2022,
    module: ts.ModuleKind.NodeNext,
    moduleResolution: ts.ModuleResolutionKind.NodeNext,
    types: ["node"],
  };
  const host = ts.createCompilerHost(options);
  const { fileExists, readFile, getSourceFile } = host;
  host.getCurrentDirectory = () => packageRoot;
  host.fileExists = (name) => modules.has(name) || fileExists(name);
  host.readFile = (name) => modules.get(name) ?? readFile(name);
  host.getSourceFile = (name, languageVersion, ...rest) => {
    const source = modules.get(name);
    return source === undefined
      ? getSourceFile(name, languageVersion, ...rest)
      : ts.createSourceFile(name, source, languageVersion);
  };

  const program = ts.createProgram([...modules.keys()], options, host);
  const problems = new Map([...modules.keys()].map((name) => [name, [] as string[]]));
  for (const diagnostic of ts.getPreEmitDiagnostics(program)) {
    const message = ts.flattenDiagnosticMessageText(diagnostic.messageText, "\n");
    const file = diagnostic.file;
    const owner = file && problems.get(file.fileName);
    // A problem outside the examples would make every result meaningless.
    assert.ok(file && owner, `${file?.fileName ?? "compiler options"}: ${message}`);
    const { line } = file.getLineAndCharacterOfPosition(diagnostic.start ?? 0);
    owner.push(`line ${line + 1}: TS${diagnostic.code}: ${message}`);
  }
  return problems;
}

function moduleName(index: number): string {
  return join(packageRoot, `docs-example-${index}.mts`).replaceAll("\\", "/");
}

test("A-008 documented usage examples compile under strict NodeNext", async (t) => {
  assert.ok(
    existsSync(join(packageRoot, "dist", "index.d.ts")),
    "run `npm run build` first: the examples compile against dist/index.d.ts",
  );
  const modules = new Map<string, string>();
  const titles = new Map<string, string>();
  for (const document of documents) {
    const markdown = readFileSync(join(repositoryRoot, document.path), "utf8");
    const examples = usageExamples(markdown);
    assert.ok(
      examples.length >= document.minimum,
      `${document.path} has ${examples.length} usage examples, expected at least ${document.minimum}`,
    );
    for (const { line, source } of examples) {
      const name = moduleName(modules.size);
      // Padding keeps compiler line numbers equal to markdown line numbers.
      modules.set(name, "\n".repeat(line) + source);
      titles.set(name, `${document.path}:${line}`);
    }
  }

  for (const [name, problems] of compile(modules)) {
    await t.test(titles.get(name)!, () => assert.deepStrictEqual(problems, []));
  }
});

test("A-008 the example check reports type errors and unknown imports", () => {
  const wrongType = moduleName(0);
  const unknownImport = moduleName(1);
  const problems = compile(
    new Map([
      [
        wrongType,
        'import { Engine } from "@ferric-rules/node";\n' +
          'const id: string = new Engine().assertFact("color");\n',
      ],
      [
        unknownImport,
        'import { Missing } from "@ferric-rules/node";\nnew Missing();\n',
      ],
    ]),
  );
  assert.match(problems.get(wrongType)!.join("\n"), /^line 2: TS2322: /);
  assert.match(problems.get(unknownImport)!.join("\n"), /^line 1: TS2305: /);
});
