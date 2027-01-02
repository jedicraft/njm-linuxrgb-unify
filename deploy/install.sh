#!/bin/sh
# Idempotent installer for rgb-master.
# User session: daemon, tray, desktop files. System hooks need root.
# Does not stop lianli-daemon, OpenRGB autostart, or g810-led unless --cutover.
set -eu

ROOT="$(CDPATH= cd -- "$(dirname "$0")/.." && pwd)"
CUTOVER=0
HOOKS_ONLY=0
for arg in "$@"; do
  case "$arg" in
    --cutover) CUTOVER=1 ;;
    --hooks) HOOKS_ONLY=1 ;;
    -h|--help)
      echo "Usage: $0 [--hooks] [--cutover]"
      echo "  (no args)  install user daemon, tray service, and launcher"
      echo "  --hooks    install udev rule, resume hook, and LCD media directory (root)"
      echo "  --cutover  disable existing OpenRGB autostart and g810-led after printing the changes"
      exit 0
      ;;
    *)
      echo "unknown argument: $arg" >&2
      exit 1
      ;;
  esac
done

escape_sed() {
  printf '%s' "$1" | sed 's/[\\|&]/\\&/g'
}

need_home() {
  if [ -z "${HOME:-}" ]; then
    echo "HOME is not set" >&2
    exit 1
  fi
}

xdg_config() {
  echo "${XDG_CONFIG_HOME:-$HOME/.config}"
}

xdg_data() {
  echo "${XDG_DATA_HOME:-$HOME/.local/share}"
}

user_prefix() {
  echo "${PREFIX:-$HOME/.local}"
}

runtime_dir() {
  if [ -n "${XDG_RUNTIME_DIR:-}" ]; then
    echo "$XDG_RUNTIME_DIR"
  else
    echo "/run/user/$(id -u)"
  fi
}

list_g810_hooks() {
  found_g810=0
  if command -v systemctl >/dev/null 2>&1; then
    for unit in g810-led.service g810-led-reboot.service; do
      if systemctl cat "$unit" >/dev/null 2>&1 || systemctl --user cat "$unit" >/dev/null 2>&1; then
        echo "  systemd unit: $unit"
        found_g810=1
      fi
    done
    systemctl list-unit-files --no-legend 'g810-led*' 2>/dev/null | while read -r unit _; do
      [ -n "$unit" ] || continue
      echo "  systemd unit file: $unit"
    done
  fi
  for rules in /etc/udev/rules.d/*g810* /lib/udev/rules.d/*g810* /usr/lib/udev/rules.d/*g810* \
    /etc/udev/rules.d/*g810-led* /lib/udev/rules.d/*g810-led*; do
    [ -e "$rules" ] || continue
    echo "  udev rule: $rules"
    found_g810=1
  done
  if command -v grep >/dev/null 2>&1; then
    for rules in /etc/udev/rules.d/*.rules /lib/udev/rules.d/*.rules /usr/lib/udev/rules.d/*.rules; do
      [ -f "$rules" ] || continue
      if grep -q 'g810-led' "$rules" 2>/dev/null; then
        echo "  udev rule invoking g810-led: $rules"
        found_g810=1
      fi
    done
  fi
  CONFIG_HOME="$(xdg_config)"
  for desktop in "$CONFIG_HOME/autostart/"*g810*.desktop "$CONFIG_HOME/autostart/"*G810*.desktop; do
    [ -e "$desktop" ] || continue
    echo "  disable autostart file: $desktop"
    found_g810=1
  done
  return 0
}

print_cutover() {
  CONFIG_HOME="$(xdg_config)"
  echo "Cutover will change the following if they exist:"
  found=0
  for desktop in "$CONFIG_HOME/autostart/"*[Oo]penRGB*.desktop "$CONFIG_HOME/autostart/"*openrgb*.desktop; do
    [ -e "$desktop" ] || continue
    echo "  disable autostart file: $desktop"
    found=1
  done
  if command -v systemctl >/dev/null 2>&1; then
    if systemctl --user cat openrgb.service >/dev/null 2>&1; then
      echo "  systemctl --user disable --now openrgb.service"
      found=1
    fi
    if [ "$(id -u)" -eq 0 ]; then
      for unit in g810-led.service g810-led-reboot.service openrgb.service; do
        if systemctl cat "$unit" >/dev/null 2>&1; then
          echo "  systemctl disable --now $unit"
          found=1
        fi
      done
    else
      echo "  if those units are system services, re-run with sudo $0 --cutover to disable g810-led.service / g810-led-reboot.service / openrgb.service"
    fi
  fi
  echo "g810-led hooks:"
  list_g810_hooks
  if [ "$found" -eq 0 ]; then
    echo "  (no OpenRGB autostart units were found for this user)"
  fi
}

run_cutover() {
  print_cutover
  CONFIG_HOME="$(xdg_config)"
  for desktop in "$CONFIG_HOME/autostart/"*[Oo]penRGB*.desktop "$CONFIG_HOME/autostart/"*openrgb*.desktop; do
    [ -e "$desktop" ] || continue
    if grep -q '^Hidden=' "$desktop"; then
      sed -i 's/^Hidden=.*/Hidden=true/' "$desktop"
    else
      printf '\nHidden=true\n' >> "$desktop"
    fi
    echo "Disabled $desktop"
  done
  if command -v systemctl >/dev/null 2>&1; then
    systemctl --user disable --now openrgb.service >/dev/null 2>&1 || true
    systemctl --user disable --now g810-led.service >/dev/null 2>&1 || true
    systemctl --user disable --now g810-led-reboot.service >/dev/null 2>&1 || true
    if [ "$(id -u)" -eq 0 ]; then
      systemctl disable --now g810-led.service >/dev/null 2>&1 || true
      systemctl disable --now g810-led-reboot.service >/dev/null 2>&1 || true
      systemctl disable --now openrgb.service >/dev/null 2>&1 || true
      for rules in /etc/udev/rules.d/*g810* /etc/udev/rules.d/*g810-led*; do
        [ -e "$rules" ] || continue
        mv "$rules" "$rules.disabled-by-rgb-master"
        echo "Disabled udev rule $rules"
      done
      if command -v grep >/dev/null 2>&1; then
        for rules in /etc/udev/rules.d/*.rules; do
          [ -f "$rules" ] || continue
          if grep -q 'g810-led' "$rules" 2>/dev/null; then
            mv "$rules" "$rules.disabled-by-rgb-master"
            echo "Disabled udev rule $rules"
          fi
        done
      fi
      mask_package_g810_rules
    fi
  fi
  CONFIG_HOME="$(xdg_config)"
  for desktop in "$CONFIG_HOME/autostart/"*g810*.desktop "$CONFIG_HOME/autostart/"*G810*.desktop; do
    [ -e "$desktop" ] || continue
    if grep -q '^Hidden=' "$desktop"; then
      sed -i 's/^Hidden=.*/Hidden=true/' "$desktop"
    else
      printf '\nHidden=true\n' >> "$desktop"
    fi
    echo "Disabled $desktop"
  done
}

mask_package_g810_rules() {
  stamp="/etc/udev/rules.d/.rgb-master-g810-masks"
  found=0
  echo "Masking package udev rules that invoke g810-led:"
  for dir in /lib/udev/rules.d /usr/lib/udev/rules.d; do
    [ -d "$dir" ] || continue
    for rules in "$dir"/*.rules; do
      [ -f "$rules" ] || continue
      if ! grep -q 'g810-led' "$rules" 2>/dev/null; then
        continue
      fi
      name="$(basename "$rules")"
      dest="/etc/udev/rules.d/$name"
      found=1
      if [ -e "$dest" ] || [ -L "$dest" ]; then
        echo "  skip $rules: $dest already exists"
        continue
      fi
      ln -s /dev/null "$dest"
      echo "  masked $rules -> $dest -> /dev/null"
      if [ ! -f "$stamp" ] || ! grep -qx "$name" "$stamp" 2>/dev/null; then
        printf '%s\n' "$name" >> "$stamp"
      fi
    done
  done
  if [ "$found" -eq 0 ]; then
    echo "  (no package udev rules invoking g810-led were found)"
  fi
  if command -v udevadm >/dev/null 2>&1; then
    udevadm control --reload
    echo "Ran udevadm control --reload"
  else
    echo "udevadm is not available; skipped reload"
  fi
}

remove_stale_system_binaries() {
  SYSTEM_PREFIX="${SYSTEM_PREFIX:-/usr/local}"
  for name in rgb-masterd rgb-master rgb-master-ui; do
    path="$SYSTEM_PREFIX/bin/$name"
    if [ -e "$path" ]; then
      rm -f "$path"
      echo "Removed stale $path"
    fi
  done
}

install_lcd_media_dir() {
  desktop_user="${SUDO_USER:-}"
  if [ -z "$desktop_user" ] || [ "$desktop_user" = "root" ]; then
    echo "Skipping LCD media directory: run --hooks with sudo from the desktop user." >&2
    return 0
  fi
  case "$desktop_user" in
    *[!A-Za-z0-9._-]*)
      echo "Skipping LCD media directory: SUDO_USER is not a simple account name." >&2
      return 0
      ;;
  esac
  desktop_group="$(id -gn "$desktop_user")"
  install -d -m 0755 /var/lib/rgb-master
  install -d -m 2750 /var/lib/rgb-master/lcd-media
  if getent group lianli >/dev/null 2>&1; then
    chown "$desktop_user:lianli" /var/lib/rgb-master/lcd-media
    chmod 2750 /var/lib/rgb-master/lcd-media
    echo "Created /var/lib/rgb-master/lcd-media owned by $desktop_user, readable by group lianli."
  else
    chown "$desktop_user:$desktop_group" /var/lib/rgb-master/lcd-media
    chmod 2750 /var/lib/rgb-master/lcd-media
    echo "Created /var/lib/rgb-master/lcd-media owned by $desktop_user. Group lianli was not found, so only that user and group can read it."
  fi
}

install_hooks() {
  if [ "$(id -u)" -ne 0 ]; then
    echo "install.sh --hooks must run as root" >&2
    exit 1
  fi
  SYSTEM_PREFIX="${SYSTEM_PREFIX:-/usr/local}"
  install -d "$SYSTEM_PREFIX/lib/rgb-master"
  remove_stale_system_binaries
  install -m 0755 "$ROOT/deploy/rgb-master-hotplug.sh" "$SYSTEM_PREFIX/lib/rgb-master/hotplug"
  install -d /usr/lib/systemd/system-sleep
  install -m 0755 "$ROOT/deploy/rgb-master-sleep.sh" /usr/lib/systemd/system-sleep/rgb-master
  tmp_rules="$(mktemp)"
  sed "s|/usr/local/lib/rgb-master/hotplug|$SYSTEM_PREFIX/lib/rgb-master/hotplug|g" \
    "$ROOT/deploy/99-rgb-master-hotplug.rules" > "$tmp_rules"
  install -m 0644 "$tmp_rules" /etc/udev/rules.d/99-rgb-master-hotplug.rules
  rm -f "$tmp_rules"
  install -m 0644 "$ROOT/deploy/99-rgb-master-input.rules" /etc/udev/rules.d/99-rgb-master-input.rules
  if command -v udevadm >/dev/null 2>&1; then
    udevadm control --reload-rules || true
  fi
  if command -v systemctl >/dev/null 2>&1; then
    systemctl disable --now rgb-master.service rgb-master-resume.service >/dev/null 2>&1 || true
  fi
  install_lcd_media_dir
  echo "Installed udev hotplug rule, G512 input uaccess rule, and resume hook for user-session daemons."
  echo "User binaries stay in the desktop user's prefix; --hooks does not install /usr/local/bin copies."
  echo "The input rule grants the active seat user read access to the G512/G513 event node only."
  echo "Users are not added to the input group. Replug the keyboard or log out/in if the node is not yet readable."
}

install_icons() {
  DATA_HOME="$1"
  for size in 32 48 64 128 256; do
    src="$ROOT/deploy/icons/hicolor/${size}x${size}/apps/rgb-master.png"
    if [ -f "$src" ]; then
      install -d "$DATA_HOME/icons/hicolor/${size}x${size}/apps"
      install -m 0644 "$src" "$DATA_HOME/icons/hicolor/${size}x${size}/apps/rgb-master.png"
    fi
  done
  if [ -f "$ROOT/deploy/icons/hicolor/scalable/apps/rgb-master.svg" ]; then
    install -d "$DATA_HOME/icons/hicolor/scalable/apps"
    install -m 0644 "$ROOT/deploy/icons/hicolor/scalable/apps/rgb-master.svg" \
      "$DATA_HOME/icons/hicolor/scalable/apps/rgb-master.svg"
  fi
  if command -v gtk-update-icon-cache >/dev/null 2>&1; then
    gtk-update-icon-cache -f "$DATA_HOME/icons/hicolor" >/dev/null 2>&1 || true
  fi
}

warn_if_shadowed() {
  BINDIR="$1"
  case ":$PATH:" in
    *":$BINDIR:"*) ;;
    *)
      echo "warning: $BINDIR is not on PATH; add it so shells run the user install instead of an older copy" >&2
      ;;
  esac
  for name in rgb-masterd rgb-master rgb-master-ui; do
    found="$(command -v "$name" 2>/dev/null || true)"
    if [ -n "$found" ] && [ "$found" != "$BINDIR/$name" ]; then
      echo "warning: $found is earlier in PATH than $BINDIR/$name and will shadow the user install" >&2
    fi
  done
}

install_user() {
  need_home
  PREFIX_DIR="$(user_prefix)"
  CONFIG_HOME="$(xdg_config)"
  DATA_HOME="$(xdg_data)"
  RUNTIME="$(runtime_dir)"
  BINDIR="$PREFIX_DIR/bin"
  CONFIG_DIR="$CONFIG_HOME/rgb-master"
  PROFILE_DIR="$CONFIG_DIR/profiles"
  SOCKET="%t/rgb-master.sock"
  USER_UNIT_DIR="$CONFIG_HOME/systemd/user"

  echo "Building release binaries..."
  cargo build --release --workspace --manifest-path "$ROOT/Cargo.toml"

  install -d "$BINDIR" "$PROFILE_DIR" "$USER_UNIT_DIR" \
    "$CONFIG_HOME/autostart" \
    "$DATA_HOME/applications" \
    "$DATA_HOME/icons/hicolor/32x32/apps"

  install -m 0755 "$ROOT/target/release/rgb-masterd" "$BINDIR/rgb-masterd"
  install -m 0755 "$ROOT/target/release/rgb-master" "$BINDIR/rgb-master"
  install -m 0755 "$ROOT/target/release/rgb-master-ui" "$BINDIR/rgb-master-ui"

  if [ ! -f "$CONFIG_DIR/config.toml" ]; then
    {
      echo "socket_path = \"$RUNTIME/rgb-master.sock\""
      echo "profile_dir = \"$PROFILE_DIR\""
      cat "$ROOT/deploy/config.user.toml"
    } > "$CONFIG_DIR/config.toml"
    echo "Wrote $CONFIG_DIR/config.toml"
  else
    echo "Keeping existing $CONFIG_DIR/config.toml"
  fi

  if [ ! -f "$PROFILE_DIR/default.toml" ]; then
    install -m 0644 "$ROOT/profiles/default.toml" "$PROFILE_DIR/default.toml"
    echo "Wrote $PROFILE_DIR/default.toml"
  else
    echo "Keeping existing default.toml"
  fi

  sed -e "s|@BINDIR@|$(escape_sed "$BINDIR")|g" \
      -e "s|@CONFIG@|$(escape_sed "$CONFIG_DIR/config.toml")|g" \
      -e "s|@PROFILE_DIR@|$(escape_sed "$PROFILE_DIR")|g" \
      -e "s|@SOCKET@|$(escape_sed "$SOCKET")|g" \
      "$ROOT/deploy/rgb-master.user.service" > "$USER_UNIT_DIR/rgb-master.service"
  sed -e "s|@BINDIR@|$(escape_sed "$BINDIR")|g" \
      "$ROOT/deploy/rgb-master-tray.user.service" > "$USER_UNIT_DIR/rgb-master-tray.service"

  sed -e "s|@BINDIR@|$(escape_sed "$BINDIR")|g" \
      "$ROOT/deploy/rgb-master-ui.desktop" > "$DATA_HOME/applications/rgb-master.desktop"
  # Migrate away from XDG autostart. The tray now follows the lighting service.
  rm -f "$CONFIG_HOME/autostart/rgb-master-ui.desktop"

  install_icons "$DATA_HOME"
  warn_if_shadowed "$BINDIR"

  if command -v systemctl >/dev/null 2>&1; then
    systemctl --user daemon-reload || true
    systemctl --user enable --now rgb-master.service || true
    systemctl --user enable --now rgb-master-tray.service || true
  fi
  if command -v update-desktop-database >/dev/null 2>&1; then
    update-desktop-database "$DATA_HOME/applications" >/dev/null 2>&1 || true
  fi

  echo
  echo "Installed rgb-master for this user."
  echo "Daemon socket: $RUNTIME/rgb-master.sock"
  echo "Profiles: $PROFILE_DIR"
  echo "Tray service: rgb-master-tray.service"
  echo "OpenRGB autostart and g810-led were left unchanged."
  echo "To install udev and resume hooks: sudo $ROOT/deploy/install.sh --hooks"
  echo "To disable the old OpenRGB/g810-led startup later: $0 --cutover"
}

if [ "$CUTOVER" -eq 1 ] && [ "$HOOKS_ONLY" -eq 0 ] && [ "$#" -eq 1 ]; then
  need_home
  run_cutover
  exit 0
fi

if [ "$HOOKS_ONLY" -eq 1 ]; then
  install_hooks
  if [ "$CUTOVER" -eq 1 ]; then
    run_cutover
  fi
  exit 0
fi

if [ "$(id -u)" -eq 0 ] && [ -n "${SUDO_USER:-}" ] && [ "${SUDO_USER}" != "root" ]; then
  echo "Run install.sh as your desktop user, not root. Use sudo only for --hooks." >&2
  exit 1
fi

if [ "$(id -u)" -eq 0 ]; then
  echo "Run install.sh as your desktop user. Then: sudo $0 --hooks" >&2
  exit 1
fi

install_user
if [ "$CUTOVER" -eq 1 ]; then
  run_cutover
fi
