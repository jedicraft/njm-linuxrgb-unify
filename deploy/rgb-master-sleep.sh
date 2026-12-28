#!/bin/sh
# systemd-sleep hook: re-apply the active profile after resume.
# Installed to /usr/lib/systemd/system-sleep/rgb-master

case "$1" in
  post)
    /usr/local/bin/rgb-master reload >/dev/null 2>&1 || true
    ;;
esac
