#!/usr/bin/env node
/**
 * Builds and installs the Unbrowse Raycast extension into Nanolight
 * (`~/Library/Application Support/Nanolight/extensions/unbrowse`).
 *
 * Uses Nanolight's cached esbuild (or local node_modules/.bin/esbuild) to compile each command
 * in `package.json` into CommonJS under `commands/<name>.js`, keeping `@raycast/api`,
 * `react`, and `react/jsx-runtime` external so Nanolight's host runtime supplies them.
 */

import { execFileSync } from "node:child_process";
import { cpSync, existsSync, mkdirSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { homedir } from "node:os";
import { dirname, join, resolve } from "node:path";
import { fileURLToPath } from "node:url";

const HERE = dirname(fileURLToPath(import.meta.url));
const EXT_ROOT = resolve(HERE, "..");
const NANOLIGHT_EXTS =
  process.env.NANOLIGHT_EXTENSIONS_DIR || join(homedir(), "Library", "Application Support", "Nanolight", "extensions");
const DEST = join(NANOLIGHT_EXTS, "unbrowse");

const manifest = JSON.parse(readFileSync(join(EXT_ROOT, "package.json"), "utf8"));
const commands = Array.isArray(manifest.commands) ? manifest.commands : [];
if (commands.length === 0) {
  console.error("No commands found in package.json");
  process.exit(1);
}

const esbuildCandidates = [
  join(NANOLIGHT_EXTS, ".cache", "node_modules", ".bin", "esbuild"),
  join(EXT_ROOT, "node_modules", ".bin", "esbuild"),
];
const esbuild = esbuildCandidates.find((p) => existsSync(p));
if (!esbuild) {
  console.error("Could not find esbuild. Run `npm install` in integrations/raycast first.");
  process.exit(1);
}

rmSync(DEST, { recursive: true, force: true });
mkdirSync(join(DEST, "commands"), { recursive: true });
cpSync(join(EXT_ROOT, "assets"), join(DEST, "assets"), { recursive: true });

// Write a clean manifest for Nanolight (commands, preferences, icon, metadata).
const nlManifest = {
  $schema: manifest.$schema,
  name: manifest.name,
  title: manifest.title,
  description: manifest.description,
  icon: manifest.icon,
  author: manifest.author,
  categories: manifest.categories,
  license: manifest.license,
  preferences: manifest.preferences,
  commands: manifest.commands,
};
writeFileSync(join(DEST, "package.json"), JSON.stringify(nlManifest, null, 2) + "\n", "utf8");

for (const cmd of commands) {
  const entryTsx = join(EXT_ROOT, "src", `${cmd.name}.tsx`);
  const entryTs = join(EXT_ROOT, "src", `${cmd.name}.ts`);
  const entry = existsSync(entryTsx) ? entryTsx : entryTs;
  if (!existsSync(entry)) {
    console.error(`Missing entry point for command ${cmd.name}`);
    process.exit(1);
  }
  const outfile = join(DEST, "commands", `${cmd.name}.js`);
  execFileSync(
    esbuild,
    [
      entry,
      "--bundle",
      "--format=cjs",
      "--platform=node",
      "--target=node20",
      "--jsx=automatic",
      "--external:@raycast/api",
      "--external:react",
      "--external:react/jsx-runtime",
      `--outfile=${outfile}`,
    ],
    { stdio: "inherit" },
  );
  console.log(`bundled ${cmd.name} -> ${outfile}`);
}

console.log(`\nInstalled Unbrowse for Nanolight at:\n  ${DEST}`);
