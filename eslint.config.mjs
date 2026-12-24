// ESLint flat config: the browser front-end (ui/) and the Node build scripts (scripts/).
import js from "@eslint/js";
import globals from "globals";

export default [
  { ignores: ["node_modules/", "ui/vendor/", "src-tauri/target/", "src-tauri/gen/", ".claude/", "scratch/"] },
  js.configs.recommended,
  {
    files: ["ui/**/*.js"],
    languageOptions: {
      sourceType: "script",
      // xterm.js and its fit addon are loaded as plain <script> tags (ui/vendor/).
      globals: {
        ...globals.browser,
        Terminal: "readonly",
        FitAddon: "readonly",
        WebglAddon: "readonly",
        Unicode11Addon: "readonly",
        DOMPurify: "readonly",
        toastui: "readonly",
      },
    },
    rules: {
      "no-unused-vars": ["error", { caughtErrors: "none" }],
      eqeqeq: ["error", "smart"],
      "prefer-const": "error",
      "no-var": "error",
    },
  },
  {
    // ui/i18n.js is loaded before app.js and defines these.
    files: ["ui/app.js"],
    languageOptions: {
      globals: {
        T: "readonly",
        tn: "readonly",
        applyI18n: "readonly",
        setLang: "readonly",
        getLang: "readonly",
        IS_MAC: "readonly",
        keyLabel: "readonly",
      },
    },
  },
  { files: ["ui/voice-worklet.js"], languageOptions: { globals: globals.audioWorklet } },
  {
    files: ["**/*.mjs"],
    languageOptions: { sourceType: "module", globals: globals.node },
  },
  { files: ["tests/ui/stub.js"], languageOptions: { sourceType: "script", globals: globals.browser } },
  // Its functions run in the page, among app.js's own names, which ESLint cannot see from here.
  { files: ["tests/ui/*.test.mjs"], rules: { "no-undef": "off" } },
  { files: ["tests/ui/harness.mjs"], languageOptions: { globals: { window: "readonly" } } },
];
