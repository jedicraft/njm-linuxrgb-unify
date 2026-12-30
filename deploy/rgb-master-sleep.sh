#!/bin/sh
# systemd-sleep hook: re-apply the active profile after resume.
# Talks to user-session daemons first, then a system socket if present.

case "$1" in
  post)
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
            runuser -u "$user" -- env "XDG_RUNTIME_DIR=$runtime_dir" "$BIN" --socket "$sock" reload >/dev/null 2>&1 || true
          else
            su -s /bin/sh "$user" -c "XDG_RUNTIME_DIR=$runtime_dir '$BIN' --socket '$sock' reload" >/dev/null 2>&1 || true
          fi
          ;;
        *)
          "$BIN" --socket "$sock" reload >/dev/null 2>&1 || true
          ;;
      esac
    done
    ;;
esac
