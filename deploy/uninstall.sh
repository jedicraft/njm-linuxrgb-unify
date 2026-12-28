#!/bin/sh
# Removes rgb-master units, udev rule, and binaries.
# Leaves /etc/rgb-master profiles and lianli-daemon-system.service in place.
set -eu

if [ "$(id -u)" -ne 0 ]; then
  echo "uninstall.sh must run as root" >&2
  exit 1
fi

systemctl disable --now rgb-master.service rgb-master-resume.service 2>/dev/null || true
rm -f /etc/systemd/system/rgb-master.service
rm -f /etc/systemd/system/rgb-master-resume.service
rm -f /usr/lib/systemd/system-sleep/rgb-master
rm -f /etc/udev/rules.d/99-rgb-master-hotplug.rules
rm -f /usr/local/bin/rgb-masterd /usr/local/bin/rgb-master
systemctl daemon-reload
udevadm control --reload-rules || true

echo "Removed rgb-master binaries and units."
echo "Profiles in /etc/rgb-master were preserved."
echo "lianli-daemon-system.service was left untouched."
