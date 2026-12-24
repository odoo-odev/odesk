// Put the browser builds of the front-end libraries into ui/vendor (no bundler for the app itself).
// - xterm.js and its addons (fit, WebGL renderer, Unicode 11 widths): copied as they are, but for
//   one fix to xterm.js (accented letters, below).
// - Toast UI Editor: its npm build expects ProseMirror as separate modules, so it is bundled
//   here into one script exposing `window.toastui.Editor` (the all-in-one file only exists on its CDN).
import { copyFileSync, mkdirSync, readFileSync, writeFileSync } from "node:fs";
import { build } from "esbuild";

// Toast UI carries its own DOMPurify, 2.3.3 from 2021, with known holes: it cleans the HTML of the AI's
// answers and of what is pasted in the editor. The one of package.json takes its place everywhere.
const OLD_PURIFY = "var purify = createDOMPurify();";
const freshPurify = {
  name: "fresh-dompurify",
  setup: (b) =>
    b.onLoad({ filter: /@toast-ui[\\/]editor[\\/]dist[\\/]esm[\\/]index\.js$/ }, ({ path }) => {
      const src = readFileSync(path, "utf8");
      if (src.split(OLD_PURIFY).length !== 2)
        throw new Error("scripts/vendor.mjs: Toast UI's code changed, review how its DOMPurify is replaced");
      return { contents: src.replace(OLD_PURIFY, 'import purify from "dompurify";'), loader: "js" };
    }),
};

const out = new URL("../ui/vendor/", import.meta.url);
const mod = (f) => new URL(`../node_modules/${f}`, import.meta.url);
mkdirSync(out, { recursive: true });

for (const f of [
  "@xterm/xterm/lib/xterm.js",
  "@xterm/xterm/css/xterm.css",
  "@xterm/addon-fit/lib/addon-fit.js",
  "@xterm/addon-webgl/lib/addon-webgl.js",
  "@xterm/addon-unicode11/lib/addon-unicode11.js",
  "@toast-ui/editor/dist/toastui-editor.css",
  "@toast-ui/editor/dist/theme/toastui-editor-dark.css",
])
  copyFileSync(mod(f), new URL(f.split("/").pop(), out));

// xterm 5.5 drops an accented letter typed through the input method (é, è, à on Linux) when the next
// one starts before it is sent, then sends what was held back all at once: its end comes from a stale
// position. xterm 6.0's fix (end at the new composition's start), kept until Odesk moves to 6.0, whose
// rewritten scrolling the fit and margin code here would need to follow.
const xtermJs = new URL("xterm.js", out);
const staleEnd = "this._isComposing?this._textarea.value.substring(e.start,e.end)";
const xterm = readFileSync(xtermJs, "utf8");
if (!xterm.includes(staleEnd))
  throw new Error("scripts/vendor.mjs: xterm's composition code changed, review the accented-letters patch");
writeFileSync(
  xtermJs,
  xterm.replace(staleEnd, "this._isComposing?this._textarea.value.substring(e.start,this._compositionPosition.start)"),
);

await build({
  stdin: {
    // DOMPurify for app.js too, which says what the HTML of an answer may hold.
    contents: `import Editor from "@toast-ui/editor"; import DOMPurify from "dompurify";
      window.toastui = { Editor }; window.DOMPurify = DOMPurify;`,
    resolveDir: new URL("..", import.meta.url).pathname,
  },
  bundle: true,
  plugins: [freshPurify],
  minify: true,
  format: "iife",
  target: "es2020",
  legalComments: "eof",
  outfile: new URL("toastui-editor-all.js", out).pathname,
  logLevel: "warning",
});
