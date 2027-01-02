#!/bin/sh
# udev helper: notify every running user rgb-masterd that hardware changed.
# Paths are derived from the environment; no usernames are hardcoded.
set -eu

user_bin() {
  user="$1"
  if [ -n "${RGB_MASTER_BIN:-}" ] && [ -x "$RGB_MASTER_BIN" ]; then
    echo "$RGB_MASTER_BIN"
    return
  fi
  home="$(getent passwd "$user" | cut -d: -f6 || true)"
  if [ -n "$home" ] && [ -x "$home/.local/bin/rgb-master" ]; then
    echo "$home/.local/bin/rgb-master"
    return
  fi
  if command -v rgb-master >/dev/null 2>&1; then
    command -v rgb-master
  fi
}

for sock in /run/user/*/rgb-master.sock /run/rgb-master/rgb-master.sock; do
  [ -S "$sock" ] || continue
  runtime_dir="$(dirname "$sock")"
  case "$runtime_dir" in
    /run/user/*)
      uid="${runtime_dir#/run/user/}"
      case "$uid" in
        *[!0-9]*|"") continue ;;
      esac
      user="$(getent passwd "$uid" | cut -d: -f1 || true)"
      [ -n "$user" ] || continue
      BIN="$(user_bin "$user")"
      [ -n "$BIN" ] && [ -x "$BIN" ] || continue
      case "$BIN$sock" in
        *\'*|*\"*|*'
'*) continue ;;
      esac
      if command -v runuser >/dev/null 2>&1; then
        runuser -u "$user" -- env "XDG_RUNTIME_DIR=$runtime_dir" "$BIN" --socket "$sock" hotplug >/dev/null 2>&1 || true
      else
        su -s /bin/sh "$user" -c "XDG_RUNTIME_DIR=$runtime_dir '$BIN' --socket '$sock' hotplug" >/dev/null 2>&1 || true
      fi
      ;;
    *)
      BIN="${RGB_MASTER_BIN:-}"
      if [ -z "$BIN" ] && command -v rgb-master >/dev/null 2>&1; then
        BIN="$(command -v rgb-master)"
      fi
      [ -n "$BIN" ] && [ -x "$BIN" ] || continue
      "$BIN" --socket "$sock" hotplug >/dev/null 2>&1 || true
      ;;
  esac
done
