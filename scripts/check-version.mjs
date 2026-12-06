// pre-push hook: a push that changes the app must bump its version (semver), the same in
// package.json, src-tauri/Cargo.toml and src-tauri/tauri.conf.json, with its entry on top of ui/changelog.json
// (the app's "What's new").
//   - any "[ADD]" commit asks for at least a minor bump, any other change for a patch;
//   - a push of documentation, tooling or tests only needs no bump.
// The base is the upstream branch (else origin/main, or $VERSION_BASE); with none, there is nothing to compare.
import { execFileSync } from "node:child_process";
import { readFileSync } from "node:fs";

const git = (...args) => execFileSync("git", args, { encoding: "utf8", stdio: ["ignore", "pipe", "ignore"] }).trim();
const tryGit = (...args) => {
  try {
    return git(...args);
  } catch {
    return null;
  }
};

const FILES = {
  "package.json": (t) => JSON.parse(t).version,
  "src-tauri/tauri.conf.json": (t) => JSON.parse(t).version,
  "src-tauri/Cargo.toml": (t) => /^version\s*=\s*"([^"]+)"/m.exec(t)?.[1],
};
const SEMVER = /^(\d+)\.(\d+)\.(\d+)(?:-[\w.]+)?$/;
const parse = (v) =>
  SEMVER.exec(v ?? "")
    ?.slice(1, 4)
    .map(Number);
const fail = (msg) => {
  console.error(`Version: ${msg}`);
  process.exit(1);
};

const here = Object.entries(FILES).map(([f, get]) => [f, get(readFileSync(f, "utf8"))]);
for (const [f, v] of here) if (!parse(v)) fail(`${f} has "${v}", not a semver (x.y.z).`);
const current = here[0][1];
const odd = here.filter(([, v]) => v !== current);
if (odd.length) fail(`the files disagree: ${here.map(([f, v]) => `${f}=${v}`).join(", ")}.`);
const news = JSON.parse(readFileSync("ui/changelog.json", "utf8"))[0];
if (news?.version !== current || !news.items?.length)
  fail(`ui/changelog.json has no entry for ${current} on top: add what changed, in "en" and "fr".`);

const base =
  process.env.VERSION_BASE ||
  tryGit("rev-parse", "--abbrev-ref", "@{u}") ||
  (tryGit("rev-parse", "--verify", "origin/main") && "origin/main");
if (!base) process.exit(0);
const changed = git("diff", "--name-only", `${base}...HEAD`).split("\n").filter(Boolean);
if (!changed.some((f) => /^(ui\/|src-tauri\/(src\/|capabilities\/|icons\/))/.test(f))) process.exit(0);

const old = parse(tryGit("show", `${base}:package.json`) && JSON.parse(git("show", `${base}:package.json`)).version);
if (!old) process.exit(0);
const cur = parse(current);
const wantsMinor = git("log", "--format=%s", `${base}..HEAD`)
  .split("\n")
  .some((s) => s.startsWith("[ADD]"));
const need = wantsMinor ? "minor" : "patch";
const ok = wantsMinor
  ? cur[0] > old[0] || (cur[0] === old[0] && cur[1] > old[1])
  : cur[0] > old[0] || (cur[0] === old[0] && (cur[1] > old[1] || (cur[1] === old[1] && cur[2] > old[2])));
if (!ok) {
  const next = wantsMinor ? `${old[0]}.${old[1] + 1}.0` : `${old[0]}.${old[1]}.${old[2] + 1}`;
  fail(`the app changed since ${base} (${old.join(".")}) and needs a ${need} bump at least, e.g. ${next}.
Bump it in package.json, src-tauri/Cargo.toml and src-tauri/tauri.conf.json (and run "cargo check" for Cargo.lock).`);
}
