# Battery

A small GTK4/libadwaita app for FuriOS phones that lets you limit charging to a
chosen percentage and cap the battery charging current.

## How it works

The app is split into two pieces:

- `battery` — the sandboxed Flatpak GUI. It shows live battery status and talks
  to the daemon over a Unix socket.
- `battery-controld` — a small root daemon running as a systemd service. It
  enforces the settings through the MediaTek charger interfaces:
  - charge limit via `/proc/mtk_battery_cmd/current_cmd`
  - charging current via `/sys/devices/platform/charger/chg1_current`

On first launch, if the daemon is not running, the app offers to install and
start `battery-control.service` outside the Flatpak sandbox using
`flatpak-spawn --host` and Polkit (`pkexec`). This follows the same general
approach as LACT's Flatpak setup.

The daemon config is stored in `/var/lib/battery-control/config`, and its
socket is `/run/battery-control.sock`. After the service is installed from the
app, the app restarts itself once so the Flatpak sandbox picks up the new
socket mount.

## Credits

- Flatpak service setup approach inspired by [LACT](https://github.com/ilya-zlobintsev/LACT)

## AI Disclosure

This application was built with the assistance of AI (OpenCode with DeepSeek V4.1 Flash).

## Building

Build and install the Flatpak with `flatpak-builder` (or GNOME Builder):

```sh
flatpak-builder --user --install --force-clean build-dir io.github.nico359.battery.json
```

## Uninstalling the service

```sh
sudo systemctl disable --now battery-control.service
sudo rm /etc/systemd/system/battery-control.service
sudo rm -rf /var/lib/battery-control
sudo systemctl daemon-reload
```
