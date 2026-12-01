// Put the browser builds of the front-end libraries into ui/vendor (no bundler for the app itself).
// - xterm.js and its addons (fit, WebGL renderer, Unicode 11 widths): copied as they are.
// - Toast UI Editor: its npm build expects ProseMirror as separate modules, so it is bundled
//   here into one script exposing `window.toastui.Editor` (the all-in-one file only exists on its CDN).
import { copyFileSync, mkdirSync } from "node:fs";
import { build } from "esbuild";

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

await build({
  stdin: {
    contents: 'import Editor from "@toast-ui/editor"; window.toastui = { Editor };',
    resolveDir: new URL("..", import.meta.url).pathname,
  },
  bundle: true,
  minify: true,
  format: "iife",
  target: "es2020",
  legalComments: "eof",
  outfile: new URL("toastui-editor-all.js", out).pathname,
  logLevel: "warning",
});
