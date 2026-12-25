#!/usr/bin/env sh
# Run cargo with a shared on-disk CARGO_TARGET_DIR when invoked from a linked
# git worktree whose main checkout is writable (outside Odesk's git jail).
# Keeps worktrees from duplicating multi-GB Rust/Tauri targets or using /tmp.
set -eu

PATH="$HOME/.cargo/bin:$PATH"
export PATH

if [ -z "${CARGO_TARGET_DIR:-}" ]; then
  common_dir=$(git rev-parse --path-format=absolute --git-common-dir 2>/dev/null || true)
  top_dir=$(git rev-parse --path-format=absolute --show-toplevel 2>/dev/null || true)
  if [ -n "$common_dir" ] && [ -n "$top_dir" ]; then
    main_dir=$(dirname "$common_dir")
    if [ "$main_dir" != "$top_dir" ] && [ -w "$main_dir/src-tauri" ]; then
      CARGO_TARGET_DIR="$main_dir/src-tauri/target"
      export CARGO_TARGET_DIR
    fi
  fi
fi

exec cargo "$@"
