# rgb-master review rules

Flag changes that break these project invariants.

- Do not hardcode usernames, home directories, or machine-specific paths. Resolve paths from `$HOME`, XDG variables, `$XDG_RUNTIME_DIR`, or explicit config.
- Keep a single writer per device. The G512/G513 is owned by `rgb-g512`. OpenRGB must skip it. The Galahad II stays owned by `lianli-daemon`. CoolerControl remains the only writer of motherboard fan headers.
- The AIO pump floor is 20%. Do not allow a pump duty below that floor.
- Do not add duplicate or over-frequent hardware writes. Lighting, LCD, and fan updates must go through the existing single write path and skip identical repeats.
- Never log secrets: CoolerControl passwords, access tokens, or the contents of the token file. Doctor output may name the token source, never the token.
- The UI never touches hardware directly. `rgb-master-ui` talks to `rgb-masterd` over the control socket and must not open HID, I2C, the Lian Li socket, or hwmon PWM.
- The control socket is owner-only. Do not widen its mode or accept peers from another uid.
- Profile names are file stems. Reject path separators and `..`.
- LCD media copies must not follow a destination symlink, and copied files stay group-readable for `lianli` without becoming world-writable.
- CoolerControl and OpenRGB clients stay on loopback.
