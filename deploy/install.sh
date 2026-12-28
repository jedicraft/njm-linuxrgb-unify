#!/bin/sh
# Non-destructive installer for rgb-master.
# Does not stop or replace lianli-daemon-system.service.
set -eu

PREFIX="${PREFIX:-/usr/local}"
ROOT="$(CDPATH= cd -- "$(dirname "$0")/.." && pwd)"

if [ "$(id -u)" -ne 0 ]; then
  echo "install.sh must run as root" >&2
  exit 1
fi

echo "Building release binaries..."
cargo build --release --workspace --manifest-path "$ROOT/Cargo.toml"

install -d "$PREFIX/bin"
install -m 0755 "$ROOT/target/release/rgb-masterd" "$PREFIX/bin/rgb-masterd"
install -m 0755 "$ROOT/target/release/rgb-master" "$PREFIX/bin/rgb-master"

install -d /etc/rgb-master/profiles
if [ ! -f /etc/rgb-master/config.toml ]; then
  install -m 0644 "$ROOT/deploy/config.toml" /etc/rgb-master/config.toml
  echo "Wrote /etc/rgb-master/config.toml"
else
  echo "Keeping existing /etc/rgb-master/config.toml"
fi

if [ ! -f /etc/rgb-master/profiles/nick-default.toml ]; then
  install -m 0644 "$ROOT/profiles/nick-default.toml" /etc/rgb-master/profiles/nick-default.toml
  echo "Wrote /etc/rgb-master/profiles/nick-default.toml"
else
  echo "Keeping existing nick-default.toml"
fi

install -m 0644 "$ROOT/deploy/rgb-master.service" /etc/systemd/system/rgb-master.service
install -m 0644 "$ROOT/deploy/rgb-master-resume.service" /etc/systemd/system/rgb-master-resume.service
install -d /usr/lib/systemd/system-sleep
install -m 0755 "$ROOT/deploy/rgb-master-sleep.sh" /usr/lib/systemd/system-sleep/rgb-master
install -m 0644 "$ROOT/deploy/99-rgb-master-hotplug.rules" /etc/udev/rules.d/99-rgb-master-hotplug.rules

systemctl daemon-reload
udevadm control --reload-rules || true
systemctl enable rgb-master.service rgb-master-resume.service

echo
echo "Installed rgb-master."
echo "Edit /etc/rgb-master/config.toml if the OpenRGB AppImage path differs."
echo "Start with: systemctl start rgb-master.service"
echo "lianli-daemon-system.service was left untouched."
