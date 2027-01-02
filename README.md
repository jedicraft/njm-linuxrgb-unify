# rgb-master (`njm-linuxrgb-unify`)

Unified Linux RGB lighting for ASUS Aura, ENE DRAM, Razer Goliathus, Logitech G512/G513, and Lian Li Galahad II hardware.

One tray icon and one control window. The daemon, OpenRGB SDK server, and backends stay in the background.

## Architecture

```
rgb-master-ui (tray + window)
        │  Unix socket JSON
        ▼
   rgb-masterd  ── Engine::apply_profile ──┐
        │                                  │
        ├── rgb-openrgb  → OpenRGB SDK :6742
        │     ASUS Z790 Dark Hero, 4x ENE DRAM, Razer Goliathus
        ├── rgb-g512     → Logitech G512/G513 hidraw (046d:c33c)
        └── rgb-lianli   → lianli-daemon Unix socket
              Galahad II RGB zones + 480x480 LCD
```

Principles:

- One owner per device. The G512 is owned by `rgb-g512`; OpenRGB skips it. The Galahad II stays owned by `lianli-daemon-system.service`.
- One write path: `Engine::apply_profile`, used by boot, resume, USB hotplug, CLI, and the GUI.
- The UI talks only to `rgb-masterd`. It never opens HID, I2C, or the Lian Li socket.
- `lianli-daemon` remains the only writer to the Galahad II. The Lian Li tab asks `rgb-masterd` to read and write AIO fan, pump, and LCD settings through that daemon. The UI never opens the Lian Li socket.
- CoolerControl (`coolercontrold`) remains the only process that drives motherboard fan headers. rgb-master talks to its loopback REST API and never writes hwmon PWM. The Galahad radiator fans and pump are wired to the AIO, so they are controlled on the Lian Li tab.

## Hardware map

| Device | Owner | Notes |
| --- | --- | --- |
| ASUS ROG MAXIMUS Z790 DARK HERO | OpenRGB | 5 Aura zones |
| 4x ENE DRAM (I2C addresses `0x70`–`0x73`) | OpenRGB | 8 LEDs each; matched by address, not bus number |
| Razer Goliathus Extended Chroma | OpenRGB | 1 strip zone |
| Logitech G512 (`046d:c33c`, USB string G513) | rgb-g512 | per-key + logo + indicators + media |
| Lian Li Galahad II LCD (`0416:7395`) | lianli-daemon | pump, radiator fans, 24 fan LEDs, LCD brightness/media |

## Build

```bash
cargo build --workspace
cargo test --workspace
cargo clippy --workspace --all-targets -- -D warnings
```

Binaries:

- `target/debug/rgb-masterd`
- `target/debug/rgb-master`
- `target/debug/rgb-master-ui`

The GUI uses `eframe`/`egui` because it ships a native Wayland backend, a built-in color picker, and a small control-panel surface. The tray uses StatusNotifierItem through `ksni`, which Plasma 6, Wayland, X11, and GNOME AppIndicator all speak.

## Run locally

```bash
# Terminal 1
cargo run -p rgb-daemon -- --config deploy/config.toml --profile-dir profiles --socket /tmp/rgb-master.sock --no-openrgb-launch

# Terminal 2
cargo run -p rgb-cli -- --socket /tmp/rgb-master.sock status
cargo run -p rgb-ui -- --socket /tmp/rgb-master.sock --window
```

CLI commands: `status`, `devices`, `apply <profile>`, `set-color <device> <#RRGGBB>`, `import-lianli`, `import-openrgb`, `reload`, `smoke`, `doctor`.

`rgb-master doctor` is read-only. It checks the user lighting services and socket, `lianli-daemon-system`, CoolerControl reachability and token, the OpenRGB SDK server, detected devices, processes holding the G512 hidraw node, nct6798 hwmon, and journal red flags since the current rgb-masterd start. `--since` widens that window. `-v` prints the matching journal lines indented under the check they belong to. Each line is pass, warn, or fail, with a one-line fix. If rgb-masterd has just started OpenRGB and the SDK port is not listening yet, doctor reports `WARN` `OpenRGB starting` instead of `FAIL`. The OpenRGB instance rgb-masterd launches uses `$XDG_CONFIG_HOME/rgb-master/openrgb` (or `~/.config/rgb-master/openrgb`) with the `Logitech G512` and `Logitech G512 RGB` detectors disabled, and it copies `sizes.ors` from the user's OpenRGB directory. The user's own OpenRGB GUI settings stay untouched. Wine `winedevice.exe` holding the G512 hidraw node is listed as harmless HID enumeration.

The UI polls `state` on the control socket. Live color and mode changes apply immediately and, after a short settle, persist to the active profile. **Save profile** writes a new named TOML under the daemon profile directory.

The control window opens on a **Dashboard** with lighting, fan RPM, key temperatures, and backend health. **Lighting** shows device cards; click a card for modes, color, and collapsible zone or per-key settings. Presets for sync color, brightness, profiles, and All off/on stay at the top. **Fans** lists every CoolerControl fan and pump as a selectable card, including 0 RPM and automatic headers. On a known board, default header names come from DMI `board_vendor` and `board_name`; names and pump flags saved in `cooling.toml` override those defaults. **Lian Li** controls the Galahad II Vision radiator fans, pump, and LCD through `lianli-daemon`. **Temperatures** is monitoring only, including AIO liquid temperature when the daemon reports it. A channel marked **This is the pump** warns before a speed below 60% or Follow temperature. The AIO pump cannot be stopped; Vision firmware keeps a 20% floor, and lowering the pump asks for confirmation.

The UI talks to CoolerControl on `127.0.0.1:11987` (host and port overridable in `$XDG_CONFIG_HOME/rgb-master/cooling.toml`). First-run setup asks once for the CoolerControl password used in the CoolerControl web UI, mints a write-capable access token labelled `rgb-master`, and stores that token in the Secret Service keyring when `secret-tool` is available. The fallback is `$XDG_CONFIG_HOME/rgb-master/coolercontrol.token` with mode `0600`. `RGB_MASTER_COOLERCONTROL_TOKEN` overrides both. The password is never stored. If CoolerControl is missing or stopped, Cooling shows a non-fatal message and lighting keeps working. Channel friendly names are stored in `cooling.toml`, keyed by CoolerControl device UID and channel.

The tray runs as `rgb-master-tray.service` and stays up while `rgb-master.service` is running. **Open window** starts a `rgb-master-ui --window` child in the tray service cgroup. If a window is already open, the tray asks it to raise and focus, including a KDE Wayland activation token when the tray click provides one. A leftover lock holder that does not answer, or whose executable was replaced after install, is terminated and a fresh window is opened. Closing that window exits only the child; the tray stays. Stopping or restarting the tray also stops the window. **Stop lighting service** runs `systemctl --user stop rgb-master.service`, which also removes the tray. If the daemon socket is unreachable, the tray menu shows **Lighting service unreachable**. A second `rgb-master-ui` launch, including the desktop `--window` entry, asks the running tray to open or raise the control window.

## Keyboard (G512/G513)

The control window has a **Keyboard** section for the G512/G513: a clickable ANSI key grid, named groups (WASD, arrows, F-row, number row, and others), and an effect picker for Static, Echo press, and Ripple.

- **Static** paints a solid color or a per-key layout.
- **Echo press** lights the pressed key in a chosen color, then fades back to the base layer. Options: fade time, press color, optional random color.
- **Ripple** draws a ring that spreads from the pressed key across the physical key grid.

Per-key colors and named groups are stored in the profile TOML. Older profiles without a `[devices.g512.keyboard]` section still load.

Example:

```toml
[devices.g512.effect]
type = "echo-press"
fade_ms = 700
press_color = { r = 255, g = 255, b = 0 }
random_color = false
fill = { r = 90, g = 35, b = 120 }

[devices.g512.keyboard.keys]
w = { r = 0, g = 180, b = 255 }

[devices.g512.keyboard.groups]
wasd = ["w", "a", "s", "d"]
```

### Privacy

Wayland does not provide global key events, so reactive effects read the G512/G513 evdev node (`/dev/input/event*`). The daemon:

- discovers that node by USB VID/PID through sysfs (no hardcoded event numbers)
- opens the input device **only while** Echo press or Ripple is active
- never grabs the device (`EVIOCGRAB` stays off), so typing is unaffected
- never logs, stores, buffers, or transmits key codes
- maps a press to an LED id, renders, and drops the event

The daemon frame loop targets 16 ms (~62 fps). Software render cost on this tree is about 8 µs for echo press and 68 µs for ripple. An echo-press frame writes one 14-key packet plus commit (2 HID reports). USB full-speed polling is typically 1 ms per report, so that frame has about 2 ms of bus time and idle frames write nothing. The older per-packet 20 ms reply wait is skipped on the reactive path.

`sudo ./deploy/install.sh --hooks` installs a udev rule that grants the active seat user read access to the G512/G513 keyboard event node only (`TAG+="uaccess"`). Users are not added to the `input` group.

Cycle and Breathing run on the keyboard. Echo press and Ripple first switch keys and logo back to native Static, then write per-key frames. The daemon logs loop start/stop, the hidraw and evdev paths, and frames written each second. To capture those counters on hardware:

```bash
rgb-master keyboard-test
journalctl --user -u rgb-master -n 80 --no-pager
```

## Install

Run as your desktop user. Paths come from `$HOME`, `$XDG_CONFIG_HOME`, `$XDG_DATA_HOME`, and `$XDG_RUNTIME_DIR`.

```bash
./deploy/install.sh
sudo ./deploy/install.sh --hooks
```

That enables the systemd **user** units `rgb-master.service` and `rgb-master-tray.service`, starts the daemon, and adds a launcher item. The tray unit is bound to the daemon: stopping the lighting service removes the icon, and starting the service brings it back. Install removes the old `~/.config/autostart/rgb-master-ui.desktop` entry. The daemon launches OpenRGB headless (`--server`) with a dedicated config directory under the user's XDG config home, copies `sizes.ors` from the OpenRGB GUI directory, disables the G512 detectors for that instance, and never starts a second instance if OpenRGB is already running. The saved default profile is applied at start, after resume, and on hotplug.

`--hooks` installs the hidraw hotplug rule, the G512/G513 input `uaccess` rule, the systemd-sleep resume hook, and `/var/lib/rgb-master/lcd-media` for LCD files that user `lianli` must keep reading. The media directory is owned by the desktop user who ran sudo and is group-readable by `lianli` when that group exists. It does not install `rgb-master`, `rgb-masterd`, or `rgb-master-ui` into `/usr/local/bin`. Those binaries stay in the desktop user's prefix, and `--hooks` removes stale `/usr/local/bin/rgb-master*` copies left by earlier installers.

The installer does **not** disable existing OpenRGB autostart or `g810-led` services. After rgb-master is working, opt in with:

```bash
./deploy/install.sh --cutover
sudo ./deploy/install.sh --cutover
```

`--cutover` prints every autostart file, systemd unit, and udev hook it will disable, including `g810-led.service` and `g810-led-reboot.service`, then disables them. System units and udev rules need root. As root, cutover also masks any package udev rule under `/lib/udev/rules.d` or `/usr/lib/udev/rules.d` that invokes `g810-led`, by creating a same-named symlink to `/dev/null` in `/etc/udev/rules.d` when that name is free, then reloads udev. `sudo ./deploy/uninstall.sh` removes only the mask links it created.

If another process still writes the keyboard LED interface, `rgb-masterd` logs a best-effort warning.

Uninstall:

```bash
./deploy/uninstall.sh
sudo ./deploy/uninstall.sh
```

Profiles under `$XDG_CONFIG_HOME/rgb-master` are preserved.

## Tests

Workspace tests cover:

- OpenRGB SDK v5 packet framing against a mock TCP server
- Lian Li JSON IPC framing against a mock Unix socket
- G512 HID report encoding for Static, Off, Breathing, Cycle, and per-key Direct
- G512 typed key map (HID usage / Linux key code / LED id), ANSI layout, and named groups
- Echo-press and ripple renderers (time-stepped, deterministic) and minimal per-frame HID writes
- G512 evdev discovery against a fake sysfs tree
- Profile TOML/JSON round-trip and Lian Li `config.json` import
- Engine single-owner dispatch and partial-failure resilience
- OpenRGB auto-discovery precedence, AppImage selection, and `/tmp/.mount_OpenRG*` rejection
- UI client driving `rgb-masterd` against a mock OpenRGB dummy device
- Echo-press live state persisting across a daemon restart
- Tray stays with the lighting service; window close does not stop the tray
- Hardware-free integration scenarios against fake lianli-daemon, CoolerControl, OpenRGB, hidraw, and hwmon
