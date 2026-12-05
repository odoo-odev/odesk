// Regenerates the README badges in docs/badges/*.svg from the code itself (lefthook pre-commit).
// Self-contained SVGs, no badge service: the repository is private, and the output is deterministic
// (no date), so a commit that changes no metric changes no badge.
import { execFileSync } from "node:child_process";
import { mkdirSync, readFileSync, writeFileSync } from "node:fs";

const read = (f) => readFileSync(new URL(`../${f}`, import.meta.url), "utf8");
const out = new URL("../docs/badges/", import.meta.url);
mkdirSync(out, { recursive: true });

const files = execFileSync("git", ["ls-files"], { encoding: "utf8" }).split("\n").filter(Boolean);
const lines = (re) =>
  files
    .filter((f) => re.test(f))
    .reduce(
      (n, f) =>
        n +
        read(f)
          .split("\n")
          .filter((l) => l.trim()).length,
      0,
    );
const rust = lines(/\.rs$/);
const front = lines(/^ui\/.*\.(js|css|html)$/);
const k = (n) => (n >= 1000 ? `${(n / 1000).toFixed(1)}k` : String(n));

const polyscan = JSON.parse(
  execFileSync("npx", ["--no-install", "polyscan", "analyze", "--format", "json", "."], {
    encoding: "utf8",
    maxBuffer: 1 << 28,
    stdio: ["ignore", "pipe", "ignore"],
  }),
);
const health = polyscan.summary.health_score;
const maxComplexity = polyscan.complexity.summary.max_complexity;

const pkg = JSON.parse(read("package.json"));
const cargo = read("src-tauri/Cargo.toml");
const tauriMajor = /^tauri = \{ version = "(\d+)"/m.exec(cargo)?.[1];
const edition = /^edition = "(\d+)"/m.exec(cargo)?.[1];

const COLORS = { green: "#3fb950", yellow: "#d29922", red: "#e5534b", blue: "#388bfd", gray: "#6e7681" };
const grade = (v, good, ok) => (v >= good ? COLORS.green : v >= ok ? COLORS.yellow : COLORS.red);
const width = (text) => Math.round(text.length * 6.6 + 12);

function badge(name, label, value, color) {
  const lw = width(label);
  const vw = width(value);
  const svg = `<svg xmlns="http://www.w3.org/2000/svg" width="${lw + vw}" height="20" role="img" aria-label="${label}: ${value}">
<title>${label}: ${value}</title>
<clipPath id="r"><rect width="${lw + vw}" height="20" rx="3"/></clipPath>
<g clip-path="url(#r)"><rect width="${lw}" height="20" fill="#555"/><rect x="${lw}" width="${vw}" height="20" fill="${color}"/></g>
<g fill="#fff" text-anchor="middle" font-family="Verdana,Geneva,DejaVu Sans,sans-serif" font-size="11">
<text x="${lw / 2}" y="14">${label}</text><text x="${lw + vw / 2}" y="14">${value}</text></g>
</svg>
`;
  writeFileSync(new URL(`${name}.svg`, out), svg);
}

badge("loc", "lines of code", k(rust + front), COLORS.blue);
badge("rust", "rust", k(rust), COLORS.gray);
badge("frontend", "front-end", k(front), COLORS.gray);
badge("polyscan", "polyscan", `${health}/100`, grade(health, 90, 75));
badge("complexity", "max complexity", String(maxComplexity), grade(30 - maxComplexity, 5, 0));
badge("tauri", "tauri", tauriMajor ?? "?", COLORS.blue);
badge("edition", "rust edition", edition ?? "?", COLORS.gray);
badge("xterm", "xterm.js", pkg.devDependencies["@xterm/xterm"], COLORS.gray);
badge("version", "version", pkg.version, COLORS.blue);
