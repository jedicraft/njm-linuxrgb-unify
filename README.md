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
- `lianli-daemon` remains the hardware keeper for cooling and LCD playback. LCD media and brightness stay unchanged unless a profile sets those fields. Fan and pump settings are never written.

## Hardware map

| Device | Owner | Notes |
| --- | --- | --- |
| ASUS ROG MAXIMUS Z790 DARK HERO | OpenRGB | 5 Aura zones |
| 4x ENE DRAM (I2C addresses `0x70`–`0x73`) | OpenRGB | 8 LEDs each; matched by address, not bus number |
| Razer Goliathus Extended Chroma | OpenRGB | 1 strip zone |
| Logitech G512 (`046d:c33c`, USB string G513) | rgb-g512 | per-key + logo + indicators + media |
| Lian Li Galahad II LCD (`0416:7395`) | lianli-daemon | pump + 24 fan LEDs, LCD brightness/media |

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

CLI commands: `status`, `devices`, `apply <profile>`, `set-color <device> <#RRGGBB>`, `import-lianli`, `import-openrgb`, `reload`, `smoke`.

The UI polls `state` on the control socket. Live color and mode changes apply immediately. **Save profile** writes TOML under the daemon profile directory.

## Install

Run as your desktop user. Paths come from `$HOME`, `$XDG_CONFIG_HOME`, `$XDG_DATA_HOME`, and `$XDG_RUNTIME_DIR`.

```bash
./deploy/install.sh
sudo ./deploy/install.sh --hooks
```

That enables a systemd **user** service, starts the daemon, installs an XDG autostart entry for the tray, and adds a launcher item. The daemon launches OpenRGB headless (`--server`) with your OpenRGB config directory and never starts a second instance if OpenRGB is already running. The saved default profile is applied at start, after resume, and on hotplug.

`--hooks` installs the udev rule and the systemd-sleep resume hook so they talk to the user-session socket under `/run/user/<uid>/rgb-master.sock`.

The installer does **not** disable existing OpenRGB autostart or `g810-led` services. After rgb-master is working, opt in with:

```bash
./deploy/install.sh --cutover
```

`--cutover` prints every autostart file and unit it will disable, then disables them.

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
- Profile TOML/JSON round-trip and Lian Li `config.json` import
- Engine single-owner dispatch and partial-failure resilience
- OpenRGB auto-discovery precedence, AppImage selection, and `/tmp/.mount_OpenRG*` rejection
- UI client driving `rgb-masterd` against a mock OpenRGB dummy device
