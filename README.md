# rgb-master (`njm-linuxrgb-unify`)

Unified Linux RGB lighting and Lian Li Galahad II LCD control for ASUS Aura, ENE DRAM, Razer Goliathus, Logitech G512/G513, and Lian Li Galahad II LCD hardware.

Phase 1 provides a Rust workspace, a single-owner lighting engine, OpenRGB / Lian Li / G512 backends, a system daemon, a CLI, profile importers, and systemd/udev deploy assets.

## Architecture

```
CLI / future KDE GUI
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
- One write path: `Engine::apply_profile`, used by boot, resume, USB hotplug, CLI, and the future GUI.
- `lianli-daemon` remains the hardware keeper for cooling and LCD playback. rgb-master talks to it with `GetDaemonInfo` plus `Guarded` writes.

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

## Run locally

```bash
# Terminal 1 — socket is available immediately; backends that appear later still receive the active profile
cargo run -p rgb-daemon -- --config deploy/config.toml --profile-dir profiles --socket /tmp/rgb-master.sock --no-openrgb-launch

# Terminal 2
cargo run -p rgb-cli -- --socket /tmp/rgb-master.sock status
cargo run -p rgb-cli -- --socket /tmp/rgb-master.sock apply default
```

CLI commands: `status`, `devices`, `apply <profile>`, `set-color <device> <#RRGGBB>`, `import-lianli`, `import-openrgb`, `reload`, `smoke`.

## Unprivileged smoke test

This does not install anything system-wide and does not apply the default profile. Build first (`cargo build --workspace`). On NTFS checkouts, run the binaries with `cargo run` rather than relying on `chmod`.

```bash
cargo build --workspace
cargo run -p rgb-cli -- --socket /tmp/rgb-master-smoke.sock smoke --restore-g512 '#FFFFFF'
```

The command reports each backend (including why a backend is down), lists discovered devices, shows `#FF00AA` briefly, then restores OpenRGB and Lian Li lighting from a snapshot. The G512/G513 cannot read back its previous colors, so `--restore-g512` is applied afterwards. LCD media and brightness are left unchanged.

If the OpenRGB GUI is already open without its SDK server, status explains that and rgb-masterd will not start a second OpenRGB process.

## Profiles

Ready-to-edit example: [`profiles/default.toml`](profiles/default.toml)

Import helpers:

```bash
rgb-master import-lianli --path /var/lib/lianli/config.json --save-as from-lianli
rgb-master import-openrgb --path ~/.config/OpenRGB/main4.orp --save-as from-openrgb
rgb-master import-openrgb   # live OpenRGB SDK snapshot
```

## Install

```bash
sudo ./deploy/install.sh
sudo systemctl start rgb-master.service
```

The installer is non-destructive: it does not stop `lianli-daemon-system.service`, and it keeps existing files under `/etc/rgb-master`. Root is not required for lighting control when hidraw, I2C, and the lianli-daemon socket are already accessible to the logged-in user. Prefer `deploy/rgb-master.user.service` so a daemon-started OpenRGB keeps that user's `sizes.ors` and detector settings.

Deployed assets:

- `rgb-master.service` (`After=lianli-daemon-system.service`)
- `rgb-master-resume.service` plus `/usr/lib/systemd/system-sleep/rgb-master`
- `99-rgb-master-hotplug.rules`

Uninstall with `sudo ./deploy/uninstall.sh`. Profiles are preserved.

OpenRGB is launched headless (`--server --server-port 6742 --config <user OpenRGB dir>`) from an auto-discovered binary or AppImage only when no OpenRGB process is already running. If the GUI is open without an SDK server, the daemon reports that and does not spawn a competing instance. Discovery checks `PATH`, standard system locations, then `OpenRGB*.AppImage` under `$HOME/Applications` and `/opt`. Override with `openrgb_bin`, `openrgb_appimage`, or `RGB_MASTER_OPENRGB_BIN`. Temporary `/tmp/.mount_OpenRG*` paths are rejected.

## Tests

Workspace tests cover:

- OpenRGB SDK v5 packet framing against a mock TCP server
- Lian Li JSON IPC framing against a mock Unix socket
- G512 HID report encoding for Static, Off, Breathing, Cycle, and per-key Direct
- Profile TOML/JSON round-trip and Lian Li `config.json` import
- Engine single-owner dispatch and partial-failure resilience
- OpenRGB auto-discovery precedence, AppImage selection, and `/tmp/.mount_OpenRG*` rejection
