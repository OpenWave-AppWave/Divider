# Source before any cargo/zig command: `. scripts/dev-env.sh`
# Keeps every build output, cache, tool and temp file inside the repo under .dev/ (gitignored);
# release artifacts go to artifacts/ (gitignored).
# The target dir is shared by all checkouts that source this file; path crates get the same
# artifact names in each, so never build two checkouts at the same time.
# Worktrees (e.g. .dev/worktrees/NNN) resolve to the main checkout so they share one .dev/.
_here="$(cd "$(dirname "${BASH_SOURCE[0]:-$0}")/.." && pwd)"
_common="$(git -C "$_here" rev-parse --path-format=absolute --git-common-dir 2>/dev/null)"
DIVIDER_ROOT="${_common:+$(dirname "$_common")}"
DIVIDER_ROOT="${DIVIDER_ROOT:-$_here}"
unset _here _common
export CARGO_TARGET_DIR="$DIVIDER_ROOT/.dev/target"
export CARGO_HOME="$DIVIDER_ROOT/.dev/cargo-home"
export XWIN_CACHE_DIR="$DIVIDER_ROOT/.dev/cache/xwin"
export ZIG_GLOBAL_CACHE_DIR="$DIVIDER_ROOT/.dev/cache/zig"
export TMPDIR="$DIVIDER_ROOT/.dev/tmp"
export DIVIDER_ARTIFACTS="$DIVIDER_ROOT/artifacts"
export PATH="$DIVIDER_ROOT/.dev/tools/zig:$CARGO_HOME/bin:$HOME/.cargo/bin:$PATH"
mkdir -p "$TMPDIR"
# An empty bare repository ends git's discovery at TMPDIR: test daemons whose sessions run in
# temp folders find no work tree (no git children, no checkpoint refs written into this
# repository), while git commands that need no work tree (ls-remote, init, clone) still work.
[ -d "$TMPDIR/.git" ] || { rm -f "$TMPDIR/.git"; git init -q --bare "$TMPDIR/.git"; }
