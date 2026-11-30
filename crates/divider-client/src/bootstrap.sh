# Divider bootstrap (contracts/bootstrap.md). Read whole by `sh -s` before it runs:
# everything is inside main, called on the last line, and the client writes nothing
# until a step asks for it, so no shell or `head` can swallow the next step's bytes.
main() {
  set -u
  login_umask=$(umask)
  umask 077
  d="$HOME/.divider"
  say() { printf 'DIVIDER1 %s\n' "$*"; }
  os=$(uname -s)
  arch=$(uname -m)
  user=$(id -un)
  kup=no
  linger=no
  if [ "$os" = Linux ] && command -v loginctl >/dev/null 2>&1; then
    # Without arguments, show-session prints the manager's properties.
    case $(loginctl show-session 2>/dev/null | grep '^KillUserProcesses=') in
      *=yes) kup=yes ;;
    esac
    case $(loginctl show-user "$user" -p Linger 2>/dev/null) in
      *=yes) linger=yes ;;
    esac
  fi
  say HELLO "$os" "$arch" "$kup" "$linger"

  IFS= read -r want || exit 1
  set -- $want
  [ $# -eq 3 ] || [ $# -eq 4 ] || { say ERROR "bad install request"; exit 1; }
  id=$1 size=$2 sum=$3 from=
  if [ $# -eq 4 ]; then
    # WSL: the binary's Windows path follows; try copying it before streaming.
    [ "$4" = copy ] || { say ERROR "bad install request"; exit 1; }
    IFS= read -r from || exit 1
  fi
  case $id in */* | .* | '') say ERROR "bad install id"; exit 1 ;; esac
  sha() {
    if command -v sha256sum >/dev/null 2>&1; then
      h=$(sha256sum "$1")
    else
      h=$(shasum -a 256 "$1")
    fi
    printf '%s' "${h%% *}"
  }
  bin="$d/bin/$id/divider"
  if [ -x "$bin" ]; then
    say PRESENT
  else
    mkdir -p "$d/bin" || { say ERROR "cannot create $d/bin"; exit 1; }
    # Leftovers of transfers killed hard (no trap ran).
    find "$d/bin" -maxdepth 1 -name '.tmp.*' -mmin +10 -exec rm -f {} + 2>/dev/null
    tmp="$d/bin/.tmp.$$"
    trap 'rm -f "$tmp"' EXIT
    trap 'exit 1' HUP INT TERM PIPE
    if [ -n "$from" ] && src=$(wslpath -u "$from" 2>/dev/null) && cp "$src" "$tmp" 2>/dev/null &&
      [ "$(wc -c <"$tmp" | tr -d ' ')" = "$size" ] && [ "$(sha "$tmp")" = "$sum" ]; then
      :
    else
      rm -f "$tmp"
      say SEND
      head -c "$size" >"$tmp" 2>/dev/null
      got=$(wc -c <"$tmp" | tr -d ' ')
      [ "$got" = "$size" ] || { say ERROR "transfer incomplete: $got of $size bytes (disk full?)"; exit 1; }
      [ "$(sha "$tmp")" = "$sum" ] || { say ERROR "checksum mismatch"; exit 1; }
    fi
    chmod 755 "$tmp" && mkdir -p "$d/bin/$id" && mv -f "$tmp" "$bin" ||
      { say ERROR "cannot install $bin (disk full?)"; exit 1; }
    trap - EXIT HUP INT TERM PIPE
    say INSTALLED
  fi

  if [ "$kup" = yes ] && [ "$linger" = no ]; then
    say ASK-LINGER
    IFS= read -r answer || exit 1
    if [ "$answer" = yes ]; then
      if loginctl enable-linger "$user" >/dev/null 2>&1; then say LINGER on; else say LINGER failed; fi
    fi
  fi
  # The daemon tightens its own umask but gives sessions this one.
  umask "$login_umask"
  exec "$bin" proxy --stdio
}
main
