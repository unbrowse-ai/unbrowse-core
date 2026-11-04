// The package's root (`unbrowse`) runs in a page as well as in Node.js: nothing it loads statically may need Node's own
// modules. This walks dist/index.js's static imports, file by file, as a bundler would, and fails on any `node:` one.
// The Node-only start (start.js) is loaded by a dynamic import only when a node is started, so it isn't followed.
import { test } from "node:test";
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";

// Compiled to build/test/: the built package is two folders up.
const DIST = join(dirname(fileURLToPath(import.meta.url)), "..", "..", "dist");
const STATIC_IMPORT = /^\s*(?:import|export)\s[^'"]*?from\s+["']([^"']+)["']|^\s*import\s+["']([^"']+)["']/gm;

/** Every file `entry` loads statically, and every specifier they name, as [file, specifier]. */
function staticImports(entry: string): [string, string][] {
  const seen = new Set<string>();
  const found: [string, string][] = [];
  const visit = (file: string) => {
    if (seen.has(file)) return;
    seen.add(file);
    for (const m of readFileSync(file, "utf8").matchAll(STATIC_IMPORT)) {
      const spec = m[1] ?? m[2] ?? "";
      found.push([file, spec]);
      if (spec.startsWith(".")) visit(join(dirname(file), spec));
    }
  };
  visit(join(DIST, entry));
  return found;
}

test("the root entry loads nothing of Node's, and none of the Node-only modules", () => {
  const imports = staticImports("index.js");
  assert.ok(imports.length > 10, "the walk followed the imports");
  const nodeOnly = imports.filter(([, spec]) => spec.startsWith("node:") || /\/(start|local|programs|cli)\.js$/.test(spec));
  assert.deepEqual(nodeOnly.map(([file, spec]) => `${file.slice(DIST.length + 1)} -> ${spec}`), []);
});

test("unbrowse/tools loads nothing of Node's either", () => {
  const nodeOnly = staticImports("adapters/core.js").filter(([, spec]) => spec.startsWith("node:"));
  assert.deepEqual(nodeOnly, []);
});
