#!/bin/sh
# Removes rgb-master user units, desktop files, hooks, and binaries.
# Leaves profiles and lianli-daemon-system.service in place.
set -eu

need_home() {
  if [ -z "${HOME:-}" ]; then
    echo "HOME is not set" >&2
    exit 1
  fi
}

if [ "$(id -u)" -eq 0 ]; then
  systemctl disable --now rgb-master.service rgb-master-resume.service >/dev/null 2>&1 || true
  rm -f /etc/systemd/system/rgb-master.service
  rm -f /etc/systemd/system/rgb-master-resume.service
  rm -f /usr/lib/systemd/system-sleep/rgb-master
  rm -f /etc/udev/rules.d/99-rgb-master-hotplug.rules
  rm -f /etc/udev/rules.d/99-rgb-master-input.rules
  stamp="/etc/udev/rules.d/.rgb-master-g810-masks"
  if [ -f "$stamp" ]; then
    while IFS= read -r name; do
      [ -n "$name" ] || continue
      dest="/etc/udev/rules.d/$name"
      if [ -L "$dest" ] && [ "$(readlink "$dest")" = "/dev/null" ]; then
        rm -f "$dest"
        echo "Removed rgb-master udev mask $dest"
      fi
    done < "$stamp"
    rm -f "$stamp"
  fi
  rm -rf /var/lib/rgb-master/lcd-media
  rmdir /var/lib/rgb-master >/dev/null 2>&1 || true
  rm -f /usr/local/bin/rgb-masterd /usr/local/bin/rgb-master /usr/local/bin/rgb-master-ui
  rm -f /usr/local/lib/rgb-master/hotplug
  systemctl daemon-reload >/dev/null 2>&1 || true
  udevadm control --reload-rules >/dev/null 2>&1 || true
  echo "Removed system hooks and /usr/local binaries."
  echo "Re-run as your desktop user to remove the user service and tray."
  exit 0
fi

need_home
CONFIG_HOME="${XDG_CONFIG_HOME:-$HOME/.config}"
DATA_HOME="${XDG_DATA_HOME:-$HOME/.local/share}"
PREFIX_DIR="${PREFIX:-$HOME/.local}"

systemctl --user disable --now rgb-master-tray.service >/dev/null 2>&1 || true
systemctl --user disable --now rgb-master.service >/dev/null 2>&1 || true
rm -f "$CONFIG_HOME/systemd/user/rgb-master-tray.service"
rm -f "$CONFIG_HOME/systemd/user/rgb-master.service"
rm -f "$CONFIG_HOME/autostart/rgb-master-ui.desktop"
rm -f "$DATA_HOME/applications/rgb-master.desktop"
rm -f "$DATA_HOME/icons/hicolor/32x32/apps/rgb-master.png"
rm -f "$DATA_HOME/icons/hicolor/48x48/apps/rgb-master.png"
rm -f "$DATA_HOME/icons/hicolor/64x64/apps/rgb-master.png"
rm -f "$DATA_HOME/icons/hicolor/128x128/apps/rgb-master.png"
rm -f "$DATA_HOME/icons/hicolor/256x256/apps/rgb-master.png"
rm -f "$DATA_HOME/icons/hicolor/scalable/apps/rgb-master.svg"
rm -f "$PREFIX_DIR/bin/rgb-masterd" "$PREFIX_DIR/bin/rgb-master" "$PREFIX_DIR/bin/rgb-master-ui"
systemctl --user daemon-reload >/dev/null 2>&1 || true

echo "Removed rgb-master user service, tray service, and binaries."
echo "Profiles in $CONFIG_HOME/rgb-master were preserved."
echo "System hooks remain until: sudo $0"
