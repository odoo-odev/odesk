// Writes latest.json, the manifest Odesk reads to offer its own update (src-tauri/src/self_update.rs):
// the version, its notes, and for each kind of install the file of the GitHub release and its signature.
//
//   node scripts/updater-manifest.mjs <dir> <version> [<repository>] > latest.json
//
// <dir> holds the release files and their .sig (`tauri signer sign`). The keys match self_update::target.
import { readdirSync, readFileSync } from "node:fs";
import { join } from "node:path";

const [dir, version, repo = process.env.GITHUB_REPOSITORY || "odoo-odev/odesk"] = process.argv.slice(2);
if (!dir || !version) {
  console.error("usage: updater-manifest.mjs <dir> <version> [<owner/repo>]");
  process.exit(2);
}

const DEB_ARCH = { amd64: "x86_64", arm64: "aarch64" };

/** The manifest key of a release file, or null for a file Odesk does not update from. */
function targetOf(name) {
  let m = name.match(/\.(x86_64|aarch64)\.rpm$/);
  if (m) return `linux-${m[1]}-rpm`;
  m = name.match(/_(amd64|arm64)\.deb$/);
  if (m) return `linux-${DEB_ARCH[m[1]]}-deb`;
  if (name.endsWith("_universal.app.tar.gz")) return "darwin-universal";
  return null;
}

const files = readdirSync(dir);
const platforms = {};
for (const name of files) {
  const target = targetOf(name);
  if (!target) continue;
  // One file per kind of install: a second one is a leftover of another build, and could be the one offered.
  if (platforms[target]) {
    console.error(`${name}: a second file for ${target}`);
    process.exit(1);
  }
  if (!files.includes(`${name}.sig`)) {
    console.error(`${name}: no signature (${name}.sig)`);
    process.exit(1);
  }
  platforms[target] = {
    url: `https://github.com/${repo}/releases/download/v${version}/${encodeURIComponent(name)}`,
    signature: readFileSync(join(dir, `${name}.sig`), "utf8").trim(),
  };
}

const changelog = JSON.parse(readFileSync(new URL("../ui/changelog.json", import.meta.url), "utf8"));
const entry = changelog.find((e) => e.version === version);
const notes = entry ? entry.items.map((i) => `- ${i.en}`).join("\n") : "";

console.log(JSON.stringify({ version, notes, pub_date: new Date().toISOString(), platforms }, null, 2));
