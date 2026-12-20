# Battery

A small GTK4/libadwaita app for FuriOS phones (only tested on FLX1s) that lets you limit charging to a chosen percentage and cap the battery charging current.

## Disclaimer

Use it at your own risk. I tested it and everything seems to work as intended, but if your phone blows up or something, I won't take any responsibility for it.

## Download

You can download the bundle from this repos release page or add either my flatpak repo or FuriHub flatpak repo if you are also interested in automatic updates or other apps.

Refer to this if you want my flatpak repo: https://github.com/nico359/flatpak-repo

Or this of you want to add FuriHub: https://github.com/FuriHub/repo

## Screenshots

<div style="display: flex; flex-wrap: wrap; gap: 20px;">
  <img src="data/overview.png" width="200" style="flex: 1; min-width: 250px;" />
</div>

## How it works

The app is split into two pieces:

- `battery` - the sandboxed Flatpak GUI. It shows live battery status and talks
  to the daemon over a Unix socket.
- `battery-controld` - a small root daemon running as a systemd service. It
  enforces the settings through the MediaTek charger interfaces:
  - charge limit via `/proc/mtk_battery_cmd/current_cmd`
  - charging current via `/sys/devices/platform/charger/chg1_current`

On first launch, if the daemon is not running, the app offers to install and
start `battery-control.service` outside the Flatpak sandbox using
`flatpak-spawn --host` and Polkit (`pkexec`). This follows the same general
approach as LACT's Flatpak setup. When the service is running, a "Remove
background service" row is available in the app to stop and uninstall it.

The daemon config is stored in `/var/lib/battery-control/config`, and its
socket is `/run/battery-control.sock`. After the service is installed from the
app, the app restarts itself once so the Flatpak sandbox picks up the new
socket mount.

Changes apply without replugging a charger: the charge limit cutoff/restart is
applied directly, and the current cap is picked up by the charger polling loop
within about 10 seconds.

## Credits

- Flatpak service setup approach inspired by [LACT](https://github.com/ilya-zlobintsev/LACT)

## AI Disclosure

This application was built with the assistance of AI (OpenCode with DeepSeek V4.1 Flash). In other terms, it's hella vibe coded.

## Building

Build and install the Flatpak with `flatpak-builder` (or GNOME Builder):

```sh
flatpak-builder --user --install --force-clean build-dir io.github.nico359.battery.json
```

## Uninstalling the service

Use the "Remove background service" row in the app, or manually run:

```sh
sudo systemctl disable --now battery-control.service
sudo rm /etc/systemd/system/battery-control.service
sudo rm -rf /var/lib/battery-control
sudo rm -f /run/battery-control.sock
sudo systemctl daemon-reload
```
