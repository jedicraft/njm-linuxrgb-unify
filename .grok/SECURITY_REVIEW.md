# rgb-master threat model

This repository is a local Linux RGB daemon and UI. There is no network service beyond loopback clients.

## Trust boundaries

- Untrusted: JSON lines on the `rgb-masterd` Unix socket, window/tray IPC, profile names, import paths, LCD media paths, OpenRGB SDK packets, lianli-daemon IPC replies, CoolerControl HTTP responses, and files chosen by the desktop user.
- Trusted for the installing user: `$HOME`, XDG config, and the user systemd session.
- Privileged: `sudo ./deploy/install.sh --hooks` writes udev rules, a sleep hook, and `/var/lib/rgb-master/lcd-media`.

## Required controls

- The control socket is mode `0600` and accepts only the daemon uid or root.
- IPC lines are size-limited. Oversized or malformed requests must not panic the daemon.
- Profile names cannot escape the profile directory.
- LCD media import copies into the shared media directory without following a destination symlink. Destination files are `0640`.
- The CoolerControl token is stored in Secret Service or a `0600` file, never logged, and never sent off loopback.
- CoolerControl is plain HTTP on loopback only. There is no TLS because the API is local.
- OpenRGB is launched by absolute path with fixed arguments and a loopback SDK bind.
- `zenity`, `kdialog`, `secret-tool`, `systemctl`, and `journalctl` are invoked by absolute path.
- The UI never opens HID, I2C, the Lian Li socket, or hwmon PWM.
- One writer per device. Pump floor is 20%. Skip duplicate hardware writes.
- Do not hardcode usernames, home directories, or machine-specific paths.

## Safe by design

- Wine opening the G512 hidraw node for HID enumeration is not a lighting writer.
- Reactive keyboard effects read evdev only while those effects are active and never log key codes.
