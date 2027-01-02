#!/bin/sh
# systemd-sleep hook: re-apply the active profile after resume.
# Talks to user-session daemons first, then a system socket if present.

case "$1" in
  post)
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
          home="$(getent passwd "$uid" | cut -d: -f6 || true)"
          BIN="${RGB_MASTER_BIN:-}"
          if [ -z "$BIN" ] && [ -n "$home" ] && [ -x "$home/.local/bin/rgb-master" ]; then
            BIN="$home/.local/bin/rgb-master"
          fi
          [ -n "$BIN" ] && [ -x "$BIN" ] || continue
          if command -v runuser >/dev/null 2>&1; then
            runuser -u "$user" -- env "XDG_RUNTIME_DIR=$runtime_dir" "$BIN" --socket "$sock" reload >/dev/null 2>&1 || true
          else
            su -s /bin/sh "$user" -c "XDG_RUNTIME_DIR=$runtime_dir '$BIN' --socket '$sock' reload" >/dev/null 2>&1 || true
          fi
          ;;
        *)
          BIN="${RGB_MASTER_BIN:-}"
          if [ -z "$BIN" ] && command -v rgb-master >/dev/null 2>&1; then
            BIN="$(command -v rgb-master)"
          fi
          [ -n "$BIN" ] && [ -x "$BIN" ] || continue
          "$BIN" --socket "$sock" reload >/dev/null 2>&1 || true
          ;;
      esac
    done
    ;;
esac
