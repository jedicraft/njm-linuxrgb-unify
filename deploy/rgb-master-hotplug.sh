#!/bin/sh
# udev helper: notify every running user rgb-masterd that hardware changed.
# Paths are derived from the environment; no usernames are hardcoded.
set -eu

BIN="${RGB_MASTER_BIN:-}"
if [ -z "$BIN" ]; then
  if [ -x /usr/local/bin/rgb-master ]; then
    BIN=/usr/local/bin/rgb-master
  elif command -v rgb-master >/dev/null 2>&1; then
    BIN="$(command -v rgb-master)"
  else
    exit 0
  fi
fi

for sock in /run/user/*/rgb-master.sock /run/rgb-master/rgb-master.sock; do
  [ -S "$sock" ] || continue
  runtime_dir="$(dirname "$sock")"
  case "$runtime_dir" in
    /run/user/*)
      uid="${runtime_dir#/run/user/}"
      user="$(getent passwd "$uid" | cut -d: -f1 || true)"
      [ -n "$user" ] || continue
      if command -v runuser >/dev/null 2>&1; then
        runuser -u "$user" -- env "XDG_RUNTIME_DIR=$runtime_dir" "$BIN" --socket "$sock" hotplug >/dev/null 2>&1 || true
      else
        su -s /bin/sh "$user" -c "XDG_RUNTIME_DIR=$runtime_dir '$BIN' --socket '$sock' hotplug" >/dev/null 2>&1 || true
      fi
      ;;
    *)
      "$BIN" --socket "$sock" hotplug >/dev/null 2>&1 || true
      ;;
  esac
done
