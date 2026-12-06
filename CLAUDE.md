# Odesk — project guide

Desktop app (Tauri 2, Linux + macOS) driving `odev ai` for BAs / Sales. See `README.md` for what it does and how
to install it. This file is what an agent needs to work on the code.

## Layout

- `src-tauri/src/*.rs`: the Rust backend. One module per concern (`pty` terminals, `sessions` conversations,
  `git/` source control, `system` + `setup` environment checks and first-run wizard, `netguard` sandbox network
  questions, `profiles`, `skills`, `updates`, …). Commands are `#[tauri::command]` and registered in `lib.rs`.
- `ui/`: the front-end, **no bundler, no framework**: `index.html`, `app.js` (one script), `i18n.js`, `style.css`.
  Libraries (xterm, Toast UI) are copied to `ui/vendor/` by `npm run vendor` (generated, git-ignored).
- `scripts/`: the commit-message check and the vendor script. `.forgejo/workflows/build.yml`: CI, packages on `main`.

## Commands

    npm install          # also installs the git hooks (lefthook)
    npm run dev          # dev window (vendors the libs, then tauri dev)
    npm run lint         # eslint + prettier + cargo fmt --check + clippy -D warnings
    npm run format       # the same tools, fixing
    npm run quality      # polyscan HTML report (complexity, dead code, cycles)

Run `cargo` as `PATH="$HOME/.cargo/bin:$PATH" cargo …`. In an `odev ai` sandbox without Rust, cargo hooks skip
themselves: say so, never claim the Rust code was compiled.

## Rules

- **Commits**: one concern per commit, `[TAG] scope: what changed` (tags: ADD FIX IMP REF REM REV MOV REL I18N PERF
  CLN LINT MERGE), enforced by `scripts/check-commit-msg.mjs`. Never `--no-verify`; fix what the hooks report.
- **Hooks** (`lefthook.yml`): commit = prettier, eslint, rustfmt, clippy, gitleaks on staged files; push = version bump
  (`scripts/check-version.mjs`), polyscan, eslint, prettier, rust on the whole tree. Same checks as the CI.
- **Version**: semver, identical in `package.json`, `src-tauri/Cargo.toml` (+ `Cargo.lock`) and
  `src-tauri/tauri.conf.json`. A push changing `ui/` or `src-tauri/src` needs a bump: minor if it holds an `[ADD]`
  commit, patch otherwise. Each bump adds its entry on top of `ui/changelog.json` (the app's "What's new", `en` +
  `fr`, user-facing changes only); `check-version.mjs` refuses a push without it.
- **Polyscan ratchet**: `max_complexity` in `.polyscan.toml` only goes down. A function over the limit is split,
  the limit is never raised.
- **Pinned dependencies**: exact versions in `package.json`, no `^`. A new dependency needs a reason; npm is a
  supply-chain risk, so nothing installs Node packages on the user's machine (see `system.rs`).
- **i18n**: every user-visible string is a key in both `en` and `fr` of `ui/i18n.js`, read with `T("key", vars)`
  or `data-i18n*` in the HTML. No new literal text in `app.js`.
- **Security first**: Odesk adds no privilege to the odev sandbox. Anything that reaches the network, runs a
  command or reads outside the conversation's folders must be explicit, narrow and visible to the user.
- **Comments**: only where the code needs clarification; say why, not what. Code and comments in English.
- **Style**: Prettier at 120 columns, ESLint `--max-warnings=0`, clippy `-D warnings`. Prefer small functions
  over flags; extract a helper before a function grows past the polyscan limit.
- **Docs**: a user-facing change updates `README.md`; a new setting or file under `~/.config/odev-desk/` is added
  to its "Fichiers utilisés" table.

## Things to know

- Conversations are read from `~/.claude/projects` (read-only); Odesk's own state lives in `~/.config/odev-desk/`.
- The terminal runs `odev ai`, so the bwrap / seatbelt sandbox is odev's. Odesk never weakens it.
- UI state is one `state` object in `app.js`; tabs, the list and the git panel re-render from it. Tabs redraw
  often: keep `tabEl` and its helpers cheap and idempotent.
- Tauri 2 on Linux uses WebKitGTK: test layout there (native `<select>` popups, scroll, `color-mix` are the usual
  surprises).
