// Says whether npm can take a release, before anything is built or tagged. Trusted publishing can't create a package, so
// each is published once by hand (docs/OPERATIONS.md §10), and npm-publish.sh stops at the first one missing, after every
// program is built and the tag is made: eleven missing packages would be eleven failed runs, each naming one. This names
// them all at once, from the machines pack-platforms.sh packs, so a machine added there is asked about here. Whether a
// package has a trusted publisher isn't public: npm-publish.sh says so when npm refuses.
//
//   node npm-preflight.mjs                      exits 1 with one ::error:: naming every package npm doesn't have
//
// UNBROWSE_REGISTRY stands in for npmjs.org. Reads only, with no key and no token: Node's own fetch.
import { readFileSync } from "node:fs";
import { dirname, join, resolve } from "node:path";
import { fileURLToPath } from "node:url";

const scripts = dirname(fileURLToPath(import.meta.url));

/** The machines in pack-platforms.sh's table: `<platform> <archive> <os> <cpu> <browser archive>` a line. */
export function machinesIn(text) {
  return [...text.matchAll(/^(?:machines=")?([a-z0-9]+-[a-z0-9]+) \S+ (?:darwin|linux|win32) \S+ \S+"?$/gm)].map((m) => m[1]);
}

/** Every package a release publishes, each machine's programs and browser add-on among them. */
export const packagesOf = (machines) => ["unbrowse", ...machines.flatMap((m) => [`@unbrowse/${m}`, `@unbrowse/browser-${m}`]), "@unbrowse/updates"];

/** What the registry says of each package: which it doesn't have, and which it couldn't say. `ask` answers a status. */
export async function survey(names, ask) {
  const missing = [];
  const unknown = [];
  await Promise.all(
    names.map(async (name) => {
      const status = await ask(name).catch(() => 0);
      if (status === 404) missing.push(name);
      else if (status < 200 || status >= 300) unknown.push(name);
    }),
  );
  return { missing: names.filter((n) => missing.includes(n)), unknown: names.filter((n) => unknown.includes(n)) };
}

/** The lines to print, and whether a release can go on. A registry that didn't answer stops nothing: the publish asks again. */
export function verdict({ missing, unknown }, repository) {
  const lines = [];
  if (unknown.length) lines.push(`::warning::the registry didn't say whether it has ${unknown.join(", ")}: going on, and npm-publish.sh asks again`);
  if (missing.length) {
    lines.push(
      `::error::npm has no ${missing.join(", ")} (${missing.length} packages), and trusted publishing can't create a package, so nothing is built or tagged. As a member of the npm org, publish each once by hand (npm publish --access public, any version), give each a trusted publisher (GitHub Actions, ${repository}, workflow release.yml, environment release; @unbrowse/updates also workflow updates.yml), then run this workflow again: docs/OPERATIONS.md §10`,
    );
  }
  return { lines, ok: missing.length === 0 };
}

if (process.argv[1] && resolve(process.argv[1]) === fileURLToPath(import.meta.url)) {
  const registry = (process.env.UNBROWSE_REGISTRY || "https://registry.npmjs.org").replace(/\/+$/, "");
  const names = packagesOf(machinesIn(readFileSync(join(scripts, "pack-platforms.sh"), "utf8")));
  const found = await survey(names, async (name) => (await fetch(`${registry}/${name.replace("/", "%2f")}`, { signal: AbortSignal.timeout(20_000) })).status);
  const { lines, ok } = verdict(found, process.env.GITHUB_REPOSITORY || "the repository");
  lines.forEach((l) => console.log(l));
  if (ok) console.log(`npm has all ${names.length - found.unknown.length} packages it was asked about`);
  process.exit(ok ? 0 : 1);
}
