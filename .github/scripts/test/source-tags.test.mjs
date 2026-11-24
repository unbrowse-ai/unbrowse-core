// UNB-296: every link core publishes to unbrowse.ai carries a source tag, so the landing site can count which channel
// brings visits, downloads and installs. A link with no tag counts as "direct", and a channel nobody can see is a
// channel nobody can pay for. This reads the text of each place a link lives:
//   README.md                                  ?src=github, `unbrowse start --from github`, /dl/<os>?src=github
//   unbrowse-sdk/typescript/README.md (npm)    ?src=npm,    `unbrowse start --from npm`,    /dl/<os>?src=npm
//   .github/workflows/release.yml notes        /dl/<os>?src=gh-release
//   the node's links a person opens or reads   src=node
//   unbrowse-telemetry/README.md               the closed list of tags and the tag shape
// The tag list is unbrowse-landing's src/lib/from-tag.ts SOURCES.
import assert from "node:assert/strict";
import { readFileSync, readdirSync, statSync } from "node:fs";
import { dirname, join, relative, resolve } from "node:path";
import { test } from "node:test";
import { fileURLToPath } from "node:url";

const repo = resolve(dirname(fileURLToPath(import.meta.url)), "..", "..", "..");
const read = (p) => readFileSync(join(repo, p), "utf8");

const SITE_URL = /https?:\/\/(?:www\.)?unbrowse\.ai(?:[/?#][^\s)\]>`"'\\]*)?/g;
const query = (url) => new URLSearchParams(url.split("#")[0].split("?")[1] ?? "");
const DL = ["mac", "windows", "linux", "linux-arm"];

/** Every unbrowse.ai page link in a text: not a host of its own (telemetry., rpc., api., v3.), which the regex skips. */
const siteLinks = (text) => [...text.matchAll(SITE_URL)].map((m) => m[0]);

function assertTagged(file, src) {
  const links = siteLinks(read(file));
  assert.ok(links.length > 0, `${file} links unbrowse.ai somewhere`);
  const bare = links.filter((u) => query(u).get("src") !== src);
  assert.deepEqual(bare, [], `${file}: every unbrowse.ai link carries src=${src}`);
}

function assertDownloads(text, file, src) {
  for (const os of DL) assert.ok(text.includes(`https://unbrowse.ai/dl/${os}?src=${src}`), `${file}: the ${os} download is https://unbrowse.ai/dl/${os}?src=${src}`);
  const assets = text.match(/github\.com\/[^\s)]*\/releases\/latest\/download\/[^\s)]+/g) ?? [];
  assert.deepEqual(assets, [], `${file}: no installer is linked straight at a GitHub release asset: that download is never counted`);
}

test("README.md: unbrowse.ai links carry src=github, the installers go through /dl, the install line says where it came from", () => {
  assertTagged("README.md", "github");
  const text = read("README.md");
  assertDownloads(text, "README.md", "github");
  assert.ok(text.includes("https://github.com/unbrowse-ai/unbrowse/releases/latest"), "the release page, with every file and checksum, stays linked");
  assert.ok(/`unbrowse start --from github`/.test(text), "the install line is `unbrowse start --from github`");
});

test("npm README (unbrowse-sdk/typescript/README.md): unbrowse.ai links carry src=npm, the install line says --from npm", () => {
  const file = "unbrowse-sdk/typescript/README.md";
  assertTagged(file, "npm");
  const text = read(file);
  assertDownloads(text, file, "npm");
  assert.ok(text.includes("https://github.com/unbrowse-ai/unbrowse/releases/latest"), "the release page stays linked");
  assert.ok(/unbrowse start --from npm/.test(text), "the install line is `unbrowse start --from npm`");
});

test("release notes: the download links go through unbrowse.ai/dl/<os>?src=gh-release", () => {
  const yml = read(".github/workflows/release.yml");
  const at = yml.indexOf('cat > "$RUNNER_TEMP/notes.md" <<EOF');
  assert.ok(at > 0, "the notes.md heredoc is in release.yml");
  const notes = yml.slice(at, yml.indexOf("\n          EOF", at));
  assertDownloads(notes, "release.yml notes", "gh-release");
});

/** The Rust the node ships (not its tests): everything before a file's first `#[cfg(test)]`, no `tests.rs`. */
function nodeSources(dir = join(repo, "unbrowse-node")) {
  const out = [];
  for (const name of readdirSync(dir)) {
    if (["target", "node_modules", "tests", "contracts", "lib"].includes(name)) continue;
    const p = join(dir, name);
    if (statSync(p).isDirectory()) out.push(...nodeSources(p));
    else if (name.endsWith(".rs") && !/tests?\.rs$|_tests\.rs$/.test(name)) out.push(p);
  }
  return out;
}

test("the node: a link it prints, opens or hands a person carries src=node (its API calls do not)", () => {
  // A page a person opens or reads. /mcp and /p/<peer>/mcp are addresses an agent calls, a bare origin is a base the node
  // builds a page from, and a host of its own (telemetry., rpc.) is not matched at all.
  const callsOrBase = (u) => /^https?:\/\/(?:www\.)?unbrowse\.ai\/?$/.test(u) || /unbrowse\.ai\/(mcp|p\/)/.test(u);
  const bad = [];
  for (const file of nodeSources()) {
    const text = readFileSync(file, "utf8");
    const code = text.includes("#[cfg(test)]") ? text.slice(0, text.indexOf("#[cfg(test)]")) : text;
    for (const line of code.split("\n")) {
      if (line.trimStart().startsWith("//")) continue; // a comment names a page, it does not open it
      for (const u of siteLinks(line)) if (!callsOrBase(u) && query(u).get("src") !== "node") bad.push(`${relative(repo, file)}: ${u}`);
    }
  }
  assert.deepEqual(bad, [], "node links with no src=node");

  // The pages it builds from the site's address: the sign-in, the signing and the funding page, the account link. The
  // landing reads the fragment alone for what the page does, so the query goes before it.
  const link = read("unbrowse-node/app/src/link.rs");
  assert.ok(link.includes('format!("{site}/link/?src=node#node={}&nonce='), "the sign-in page link");
  assert.ok(link.includes('format!("{site}/link/?src=node#node={}&wallet='), "the signing page link");
  assert.ok(link.includes('format!("{site}/fund/?src=node#node={}&chain='), "the funding page link");
  assert.ok(read("unbrowse-node/app/src/remote.rs").includes('format!("{}/link/?src=node#own={}"'), "the account link");
});

test("telemetry README lists the closed source list and the tag shape", () => {
  const text = read("unbrowse-telemetry/README.md");
  const list = ["direct", "other", "github", "github-readme", "gh-release", "npm", "node", "docs", "discord", "telegram", "newsletter", "email",
    "x", "linkedin", "reddit", "hn", "youtube", "producthunt", "bluesky", "threads", "google", "bing", "meta", "connect", "build", "earn", "site", "design"];
  const missing = list.filter((s) => !text.includes(`\`${s}\``));
  assert.deepEqual(missing, [], "sources the telemetry README does not name");
  assert.ok(text.includes("ai-<assistant>"), "names ai-<assistant>");
  assert.ok(text.includes("<source>[-<campaign>]-<arm>"), "names the tag shape");
  assert.ok(text.includes("src/lib/from-tag.ts"), "points at the landing's copy of the list");
});
