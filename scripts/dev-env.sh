# Source before any cargo/zig command: `. scripts/dev-env.sh`
# Keeps every build output, cache, tool and temp file inside the repo under .dev/ (gitignored);
# release artifacts go to artifacts/ (gitignored).
# The target dir is shared by all checkouts that source this file; path crates get the same
# artifact names in each, so never build two checkouts at the same time.
DIVIDER_ROOT="$(cd "$(dirname "${BASH_SOURCE[0]:-$0}")/.." && pwd)"
export CARGO_TARGET_DIR="$DIVIDER_ROOT/.dev/target"
export CARGO_HOME="$DIVIDER_ROOT/.dev/cargo-home"
export XWIN_CACHE_DIR="$DIVIDER_ROOT/.dev/cache/xwin"
export ZIG_GLOBAL_CACHE_DIR="$DIVIDER_ROOT/.dev/cache/zig"
export TMPDIR="$DIVIDER_ROOT/.dev/tmp"
export DIVIDER_ARTIFACTS="$DIVIDER_ROOT/artifacts"
export PATH="$DIVIDER_ROOT/.dev/tools/zig:$CARGO_HOME/bin:$HOME/.cargo/bin:$PATH"
mkdir -p "$TMPDIR"
