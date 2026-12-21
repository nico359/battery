/* window.rs
 *
 * Copyright 2026 nico359
 *
 * This program is free software: you can redistribute it and/or modify
 * it under the terms of the GNU General Public License as published by
 * the Free Software Foundation, either version 3 of the License, or
 * (at your option) any later version.
 *
 * This program is distributed in the hope that it will be useful,
 * but WITHOUT ANY WARRANTY; without even the implied warranty of
 * MERCHANTABILITY or FITNESS FOR A PARTICULAR PURPOSE.  See the
 * GNU General Public License for more details.
 *
 * You should have received a copy of the GNU General Public License
 * along with this program.  If not, see <https://www.gnu.org/licenses/>.
 *
 * SPDX-License-Identifier: GPL-3.0-or-later
 */

use std::cell::Cell;
use std::collections::HashMap;
use std::env;
use std::fs;
use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::UnixStream;
use std::process::{Command, Stdio};
use std::rc::Rc;
use std::thread;
use std::time::Duration;

use adw::prelude::*;
use gtk::{gio, glib};

const SOCKET_PATH: &str = "/run/battery-control.sock";
const MIN_CURRENT_UA: u32 = 300_000;
const MAX_CURRENT_UA: u32 = 2_200_000;
const CURRENT_STEP_UA: u32 = 100_000;
const MIN_LIMIT_SOC: u8 = 50;
const MAX_LIMIT_SOC: u8 = 100;
const LIMIT_SOC_STEP: u8 = 5;

#[derive(Clone, Debug)]
struct DaemonState {
    limit_enabled: bool,
    limit_soc: u8,
    hysteresis: u8,
    current_enabled: bool,
    current_limit: u32,
    capacity: i32,
    status: String,
    current_now: i64,
    voltage_now: i64,
    temp: i64,
    online: bool,
    charging_stopped: bool,
}

fn socket_path() -> String {
    env::var("BATTERY_CONTROL_SOCKET").unwrap_or_else(|_| SOCKET_PATH.to_string())
}

fn parse_state(line: &str) -> Result<DaemonState, String> {
    let line = line
        .trim()
        .strip_prefix("OK ")
        .ok_or_else(|| line.trim().to_string())?;
    let mut values = HashMap::new();
    for item in line.split_whitespace() {
        if let Some((key, value)) = item.split_once('=') {
            values.insert(key.to_string(), value.to_string());
        }
    }

    fn get(values: &HashMap<String, String>, key: &str) -> Result<String, String> {
        values
            .get(key)
            .cloned()
            .ok_or_else(|| format!("missing field: {key}"))
    }

    fn get_bool(values: &HashMap<String, String>, key: &str) -> Result<bool, String> {
        Ok(get(values, key)? == "1")
    }

    fn get_i64(values: &HashMap<String, String>, key: &str) -> Result<i64, String> {
        get(values, key)?
            .parse::<i64>()
            .map_err(|_| format!("invalid field: {key}"))
    }

    Ok(DaemonState {
        limit_enabled: get_bool(&values, "limit_enabled")?,
        limit_soc: get(&values, "limit_soc")?
            .parse::<u8>()
            .map_err(|_| "invalid limit_soc".to_string())?,
        hysteresis: get(&values, "hysteresis")?
            .parse::<u8>()
            .map_err(|_| "invalid hysteresis".to_string())?,
        current_enabled: get_bool(&values, "current_enabled")?,
        current_limit: get(&values, "current_limit")?
            .parse::<u32>()
            .map_err(|_| "invalid current_limit".to_string())?,
        capacity: get_i64(&values, "capacity")? as i32,
        status: get(&values, "status")?,
        current_now: get_i64(&values, "current_now")?,
        voltage_now: get_i64(&values, "voltage_now")?,
        temp: get_i64(&values, "temp")?,
        online: get_bool(&values, "online")?,
        charging_stopped: get_bool(&values, "charging_stopped")?,
    })
}

fn request(command: &str) -> Result<DaemonState, String> {
    let mut stream = UnixStream::connect(socket_path())
        .map_err(|err| format!("service unavailable: {err}"))?;
    stream
        .set_read_timeout(Some(Duration::from_millis(800)))
        .map_err(|err| err.to_string())?;
    stream
        .set_write_timeout(Some(Duration::from_millis(800)))
        .map_err(|err| err.to_string())?;
    writeln!(stream, "{command}").map_err(|err| err.to_string())?;
    stream.flush().map_err(|err| err.to_string())?;

    let mut reader = BufReader::new(stream);
    let mut line = String::new();
    reader.read_line(&mut line).map_err(|err| err.to_string())?;
    parse_state(&line)
}

fn get_state() -> Result<DaemonState, String> {
    request("GET")
}

fn set_config(key: &str, value: &str) -> Result<DaemonState, String> {
    request(&format!("SET {key} {value}"))
}

fn format_current(current_ua: i64) -> String {
    if current_ua.abs() >= 1_000_000 {
        format!("{:.2} A", current_ua as f64 / 1_000_000.0)
    } else {
        format!("{:.0} mA", current_ua as f64 / 1000.0)
    }
}

fn format_limit(current_ua: u32) -> String {
    format!("{:.1} A", current_ua as f64 / 1_000_000.0)
}

fn human_status(status: &str) -> String {
    match status {
        "Not_charging" => "Not charging".to_string(),
        "Discharging" => "Discharging".to_string(),
        "Charging" => "Charging".to_string(),
        "Full" => "Full".to_string(),
        other => other.replace('_', " "),
    }
}

fn value_label() -> gtk::Label {
    let label = gtk::Label::new(Some("—"));
    label.add_css_class("numeric");
    label.set_valign(gtk::Align::Center);
    label
}

fn step_button(icon_name: &str, tooltip: &str) -> gtk::Button {
    let button = gtk::Button::from_icon_name(icon_name);
    button.set_tooltip_text(Some(tooltip));
    button.set_valign(gtk::Align::Center);
    button.add_css_class("circular");
    button.add_css_class("flat");
    button
}

struct UiState {
    updating: Cell<bool>,
    limit_soc: Cell<u8>,
    hysteresis: Cell<u8>,
    current_limit: Cell<u32>,
}

#[derive(Clone)]
struct Widgets {
    setup_group: adw::PreferencesGroup,
    setup_row: adw::ActionRow,
    setup_button: gtk::Button,
    level_label: gtk::Label,
    status_label: gtk::Label,
    current_label: gtk::Label,
    voltage_label: gtk::Label,
    temp_label: gtk::Label,
    limit_switch: adw::SwitchRow,
    limit_row: adw::ActionRow,
    limit_value_label: gtk::Label,
    speed_switch: adw::SwitchRow,
    speed_row: adw::ActionRow,
    speed_value_label: gtk::Label,
    service_group: adw::PreferencesGroup,
    remove_row: adw::ActionRow,
    remove_button: gtk::Button,
    ui: Rc<UiState>,
}

impl Widgets {
    fn apply_state(&self, state: &DaemonState) {
        self.setup_group.set_visible(false);
        self.setup_row.set_title("Background service is not running");
        self.setup_row.set_subtitle(
            "Battery needs a small privileged helper to control charging. Install it once outside the sandbox.",
        );
        self.setup_button.set_sensitive(true);
        self.service_group.set_visible(true);
        self.remove_button.set_sensitive(true);

        self.level_label.set_label(&format!("{}%", state.capacity));
        let status_text = if !state.online {
            "Discharging".to_string()
        } else if state.charging_stopped {
            "Charging paused (limit)".to_string()
        } else {
            human_status(&state.status)
        };
        self.status_label.set_label(&status_text);
        self.current_label.set_label(&format_current(state.current_now));
        self.voltage_label
            .set_label(&format!("{:.2} V", state.voltage_now as f64 / 1_000_000.0));
        self.temp_label
            .set_label(&format!("{:.1} °C", state.temp as f64 / 10.0));

        self.ui.limit_soc.set(state.limit_soc);
        self.ui.hysteresis.set(state.hysteresis);
        self.ui.current_limit.set(state.current_limit);

        self.ui.updating.set(true);
        self.limit_switch.set_active(state.limit_enabled);
        self.speed_switch.set_active(state.current_enabled);
        self.ui.updating.set(false);

        self.limit_value_label
            .set_label(&format!("{}%", state.limit_soc));
        self.speed_value_label
            .set_label(&format_limit(state.current_limit));
        self.limit_switch.set_sensitive(true);
        self.speed_switch.set_sensitive(true);
        self.limit_row.set_sensitive(state.limit_enabled);
        self.speed_row.set_sensitive(state.current_enabled);
    }

    fn show_disconnected(&self) {
        self.setup_group.set_visible(true);
        self.service_group.set_visible(false);
        self.level_label.set_label("—");
        self.status_label.set_label("Service unavailable");
        self.current_label.set_label("—");
        self.voltage_label.set_label("—");
        self.temp_label.set_label("—");
        self.ui.updating.set(true);
        self.limit_switch.set_active(false);
        self.speed_switch.set_active(false);
        self.ui.updating.set(false);
        self.limit_switch.set_sensitive(false);
        self.speed_switch.set_sensitive(false);
        self.limit_row.set_sensitive(false);
        self.speed_row.set_sensitive(false);
    }

    fn send_set(&self, key: &str, value: &str) {
        match set_config(key, value) {
            Ok(state) => self.apply_state(&state),
            Err(err) => {
                self.setup_group.set_visible(true);
                self.setup_row.set_title("Background service is unavailable");
                self.setup_row.set_subtitle(&format!("Could not talk to the service: {err}"));
                self.setup_button.set_sensitive(true);
                self.show_disconnected();
            }
        }
    }
}

fn parse_flatpak_info() -> Result<(String, String), String> {
    let contents = fs::read_to_string("/.flatpak-info")
        .map_err(|err| format!("not running from a Flatpak application: {err}"))?;
    let mut app_path = None;
    let mut app_commit = None;
    for line in contents.lines() {
        if let Some(value) = line.strip_prefix("app-path=") {
            app_path = Some(value.trim().to_string());
        } else if let Some(value) = line.strip_prefix("app-commit=") {
            app_commit = Some(value.trim().to_string());
        }
    }
    Ok((
        app_path.ok_or_else(|| "app-path missing from /.flatpak-info".to_string())?,
        app_commit.ok_or_else(|| "app-commit missing from /.flatpak-info".to_string())?,
    ))
}

fn current_uid_gid() -> (u32, u32) {
    let mut uid = 0;
    let mut gid = 0;
    if let Ok(status) = fs::read_to_string("/proc/self/status") {
        for line in status.lines() {
            if let Some(rest) = line.strip_prefix("Uid:") {
                if let Some(value) = rest.split_whitespace().next() {
                    uid = value.parse().unwrap_or(0);
                }
            } else if let Some(rest) = line.strip_prefix("Gid:") {
                if let Some(value) = rest.split_whitespace().next() {
                    gid = value.parse().unwrap_or(0);
                }
            }
        }
    }
    (uid, gid)
}

fn run_host_root(script: &str) -> Result<(), String> {
    let has_pkexec = Command::new("flatpak-spawn")
        .args(["--host", "sh", "-c", "command -v pkexec >/dev/null 2>&1"])
        .status()
        .map(|status| status.success())
        .unwrap_or(false);

    let mut command = Command::new("flatpak-spawn");
    command.arg("--host");
    if has_pkexec {
        command.arg("pkexec");
    } else {
        command.args(["run0", "--pipe"]);
    }
    command.args(["sh", "-c", script]);

    let output = command
        .output()
        .map_err(|err| format!("failed to run flatpak-spawn: {err}"))?;

    if output.status.success() {
        Ok(())
    } else {
        let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
        if stderr.is_empty() {
            Err(format!("host command failed ({})", output.status))
        } else {
            Err(stderr)
        }
    }
}

fn install_service() -> Result<(), String> {
    let (app_path, app_commit) = parse_flatpak_info()?;
    let active_path = app_path.replace(&app_commit, "active");
    let daemon_path = format!("{}/bin/battery-controld", active_path.trim_end_matches('/'));
    let (uid, gid) = current_uid_gid();

    let unit = format!(
        "[Unit]\n\
         Description=Battery Control Daemon\n\
         After=local-fs.target\n\
         \n\
         [Service]\n\
         Type=simple\n\
         ExecStart={daemon_path}\n\
         Environment=BATTERY_UI_UID={uid}\n\
         Environment=BATTERY_UI_GID={gid}\n\
         Restart=on-failure\n\
         RestartSec=2s\n\
         \n\
         [Install]\n\
         WantedBy=multi-user.target\n"
    );

    let script = format!(
        "set -eu\n\
         cat > /etc/systemd/system/battery-control.service <<'BATTERY_UNIT_EOF'\n\
         {unit}\
         BATTERY_UNIT_EOF\n\
         systemctl daemon-reload\n\
         systemctl enable battery-control.service\n\
         systemctl restart battery-control.service\n"
    );

    run_host_root(&script)
}

fn uninstall_service() -> Result<(), String> {
    let script = "set -eu\n\
         systemctl disable --now battery-control.service >/dev/null 2>&1 || true\n\
         rm -f /etc/systemd/system/battery-control.service\n\
         rm -rf /var/lib/battery-control\n\
         rm -f /run/battery-control.sock\n\
         systemctl daemon-reload\n\
         systemctl reset-failed battery-control.service >/dev/null 2>&1 || true\n";
    run_host_root(script)
}

fn spawn_relaunch() -> Result<(), String> {
    let script = "for i in $(seq 1 50); do [ -S /run/battery-control.sock ] && break; sleep 0.1; done; sleep 1; exec flatpak run io.github.nico359.battery";
    Command::new("flatpak-spawn")
        .args(["--host", "sh", "-c", script])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map(|_| ())
        .map_err(|err| format!("failed to relaunch the app: {err}"))
}

pub fn build_window<P: IsA<gtk::Application>>(application: &P) -> adw::ApplicationWindow {
    let window: adw::ApplicationWindow = glib::Object::builder()
        .property("application", application)
        .property("title", "Battery")
        .property("default-width", 400)
        .property("default-height", 720)
        .build();

    let toolbar = adw::ToolbarView::new();
    let header = adw::HeaderBar::new();
    header.set_title_widget(Some(&adw::WindowTitle::new("Battery", "Charging Control")));

    let menu = gio::Menu::new();
    menu.append(Some("_About Battery"), Some("app.about"));
    let menu_button = gtk::MenuButton::new();
    menu_button.set_icon_name("open-menu-symbolic");
    menu_button.set_menu_model(Some(&menu));
    menu_button.set_tooltip_text(Some("Main Menu"));
    header.pack_end(&menu_button);
    toolbar.add_top_bar(&header);

    let page = adw::PreferencesPage::new();
    toolbar.set_content(Some(&page));
    window.set_content(Some(&toolbar));

    // Background service setup group.
    let setup_group = adw::PreferencesGroup::builder()
        .title("Background Service")
        .build();
    let setup_row = adw::ActionRow::builder()
        .title("Background service is not running")
        .subtitle("Battery needs a small privileged helper to control charging. Install it once outside the sandbox.")
        .build();
    let setup_button = gtk::Button::with_label("Install Service");
    setup_button.add_css_class("suggested-action");
    setup_button.set_valign(gtk::Align::Center);
    setup_row.add_suffix(&setup_button);
    setup_group.add(&setup_row);
    page.add(&setup_group);

    // Battery status group.
    let status_group = adw::PreferencesGroup::builder().title("Battery").build();
    let level_label = value_label();
    let level_row = adw::ActionRow::builder().title("Charge level").build();
    level_row.add_suffix(&level_label);
    let status_label = value_label();
    let status_row = adw::ActionRow::builder().title("Status").build();
    status_row.add_suffix(&status_label);
    let current_label = value_label();
    let current_row = adw::ActionRow::builder().title("Current").build();
    current_row.add_suffix(&current_label);
    let voltage_label = value_label();
    let voltage_row = adw::ActionRow::builder().title("Voltage").build();
    voltage_row.add_suffix(&voltage_label);
    let temp_label = value_label();
    let temp_row = adw::ActionRow::builder().title("Temperature").build();
    temp_row.add_suffix(&temp_label);
    status_group.add(&level_row);
    status_group.add(&status_row);
    status_group.add(&current_row);
    status_group.add(&voltage_row);
    status_group.add(&temp_row);
    page.add(&status_group);

    // Charge limit group.
    let limit_group = adw::PreferencesGroup::builder()
        .title("Charging Limit")
        .build();
    let limit_switch = adw::SwitchRow::builder()
        .title("Limit charging")
        .subtitle("Stop charging at the selected level")
        .build();
    let limit_row = adw::ActionRow::builder()
        .title("Charge limit")
        .subtitle("Resumes 5% below target. Applies even while plugged in.")
        .build();
    let limit_value_label = gtk::Label::new(Some("80%"));
    limit_value_label.add_css_class("numeric");
    limit_value_label.set_width_chars(4);
    limit_value_label.set_xalign(0.5);
    let limit_minus = step_button("list-remove-symbolic", "Decrease charge limit");
    let limit_plus = step_button("list-add-symbolic", "Increase charge limit");
    let limit_controls = gtk::Box::new(gtk::Orientation::Horizontal, 6);
    limit_controls.set_valign(gtk::Align::Center);
    limit_controls.append(&limit_minus);
    limit_controls.append(&limit_value_label);
    limit_controls.append(&limit_plus);
    limit_row.add_suffix(&limit_controls);
    limit_group.add(&limit_switch);
    limit_group.add(&limit_row);
    page.add(&limit_group);

    // Charge current group.
    let speed_group = adw::PreferencesGroup::builder()
        .title("Charging Speed")
        .build();
    let speed_switch = adw::SwitchRow::builder()
        .title("Limit charging current")
        .subtitle("Slow down charging to reduce heat and battery wear")
        .build();
    let speed_row = adw::ActionRow::builder()
        .title("Maximum current")
        .subtitle("300 mA to 2.2 A. Applies within ~10 s, even while plugged in.")
        .build();
    let speed_value_label = gtk::Label::new(Some("1.0 A"));
    speed_value_label.add_css_class("numeric");
    speed_value_label.set_width_chars(6);
    speed_value_label.set_xalign(0.5);
    let speed_minus = step_button("list-remove-symbolic", "Decrease charging current");
    let speed_plus = step_button("list-add-symbolic", "Increase charging current");
    let speed_controls = gtk::Box::new(gtk::Orientation::Horizontal, 6);
    speed_controls.set_valign(gtk::Align::Center);
    speed_controls.append(&speed_minus);
    speed_controls.append(&speed_value_label);
    speed_controls.append(&speed_plus);
    speed_row.add_suffix(&speed_controls);
    speed_group.add(&speed_switch);
    speed_group.add(&speed_row);
    page.add(&speed_group);

    // Background service management group (shown when the service is running).
    let service_group = adw::PreferencesGroup::builder()
        .title("Background Service")
        .build();
    let remove_row = adw::ActionRow::builder()
        .title("Remove background service")
        .subtitle("Stop and delete battery-control.service and its configuration")
        .build();
    let remove_button = gtk::Button::with_label("Remove");
    remove_button.add_css_class("destructive-action");
    remove_button.set_valign(gtk::Align::Center);
    remove_row.add_suffix(&remove_button);
    service_group.add(&remove_row);
    service_group.set_visible(false);
    page.add(&service_group);

    let widgets = Widgets {
        setup_group,
        setup_row,
        setup_button,
        level_label,
        status_label,
        current_label,
        voltage_label,
        temp_label,
        limit_switch,
        limit_row,
        limit_value_label,
        speed_switch,
        speed_row,
        speed_value_label,
        service_group,
        remove_row,
        remove_button,
        ui: Rc::new(UiState {
            updating: Cell::new(false),
            limit_soc: Cell::new(80),
            hysteresis: Cell::new(5),
            current_limit: Cell::new(1_000_000),
        }),
    };

    // Limit switch.
    {
        let w = widgets.clone();
        widgets.limit_switch.connect_active_notify(move |row| {
            if w.ui.updating.get() {
                return;
            }
            w.limit_row.set_sensitive(row.is_active());
            let value = if row.is_active() { "1" } else { "0" };
            w.send_set("limit_enabled", value);
        });
    }

    // Limit minus.
    {
        let w = widgets.clone();
        widgets.limit_row.set_sensitive(false);
        limit_minus.connect_clicked(move |_| {
            let current = w.ui.limit_soc.get();
            let value = current.saturating_sub(LIMIT_SOC_STEP).max(MIN_LIMIT_SOC);
            if value != current {
                w.ui.limit_soc.set(value);
                w.limit_value_label.set_label(&format!("{value}%"));
                w.send_set("limit_soc", &value.to_string());
            }
        });
    }

    // Limit plus.
    {
        let w = widgets.clone();
        limit_plus.connect_clicked(move |_| {
            let current = w.ui.limit_soc.get();
            let value = current.saturating_add(LIMIT_SOC_STEP).min(MAX_LIMIT_SOC);
            if value != current {
                w.ui.limit_soc.set(value);
                w.limit_value_label.set_label(&format!("{value}%"));
                w.send_set("limit_soc", &value.to_string());
            }
        });
    }

    // Current switch.
    {
        let w = widgets.clone();
        widgets.speed_switch.connect_active_notify(move |row| {
            if w.ui.updating.get() {
                return;
            }
            w.speed_row.set_sensitive(row.is_active());
            let value = if row.is_active() { "1" } else { "0" };
            w.send_set("current_enabled", value);
        });
    }

    // Current minus.
    {
        let w = widgets.clone();
        widgets.speed_row.set_sensitive(false);
        speed_minus.connect_clicked(move |_| {
            let current = w.ui.current_limit.get();
            let value = current
                .saturating_sub(CURRENT_STEP_UA)
                .max(MIN_CURRENT_UA);
            if value != current {
                w.ui.current_limit.set(value);
                w.speed_value_label.set_label(&format_limit(value));
                w.send_set("current_limit", &value.to_string());
            }
        });
    }

    // Current plus.
    {
        let w = widgets.clone();
        speed_plus.connect_clicked(move |_| {
            let current = w.ui.current_limit.get();
            let value = current
                .saturating_add(CURRENT_STEP_UA)
                .min(MAX_CURRENT_UA);
            if value != current {
                w.ui.current_limit.set(value);
                w.speed_value_label.set_label(&format_limit(value));
                w.send_set("current_limit", &value.to_string());
            }
        });
    }

    // Service setup button.
    let gtk_app = window.application();
    {
        let w = widgets.clone();
        let gtk_app = gtk_app.clone();
        widgets.setup_button.connect_clicked(move |_| {
            let w = w.clone();
            let gtk_app = gtk_app.clone();
            w.setup_button.set_sensitive(false);
            w.setup_row.set_title("Installing background service…");
            w.setup_row
                .set_subtitle("Waiting for authorization to install the systemd unit.");

            let (sender, receiver) = std::sync::mpsc::channel();
            thread::spawn(move || {
                let _ = sender.send(install_service());
            });

            let w_poll = w.clone();
            glib::timeout_add_local(Duration::from_millis(100), move || {
                match receiver.try_recv() {
                    Ok(result) => {
                        w_poll.setup_button.set_sensitive(true);
                        match result {
                            Ok(()) => {
                                w_poll
                                    .setup_row
                                    .set_subtitle("Service installed. Restarting Battery…");
                                match spawn_relaunch() {
                                    Ok(()) => {
                                        if let Some(app) = gtk_app.as_ref() {
                                            app.quit();
                                        }
                                    }
                                    Err(err) => {
                                        w_poll.setup_row.set_title("Background service setup failed");
                                        w_poll.setup_row.set_subtitle(&format!(
                                            "Service installed, but {err}. Please reopen Battery."
                                        ));
                                    }
                                }
                            }
                            Err(err) => {
                                w_poll.setup_row.set_title("Background service setup failed");
                                w_poll.setup_row.set_subtitle(&err);
                            }
                        }
                        glib::ControlFlow::Break
                    }
                    Err(std::sync::mpsc::TryRecvError::Empty) => glib::ControlFlow::Continue,
                    Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                        w_poll.setup_button.set_sensitive(true);
                        w_poll.setup_row.set_title("Background service setup failed");
                        w_poll
                            .setup_row
                            .set_subtitle("The setup helper exited unexpectedly");
                        glib::ControlFlow::Break
                    }
                }
            });
        });
    }

    // Background service removal button.
    {
        let w = widgets.clone();
        widgets.remove_button.connect_clicked(move |_| {
            let w = w.clone();
            w.remove_button.set_sensitive(false);
            w.remove_row.set_title("Removing background service…");
            w.remove_row
                .set_subtitle("Waiting for authorization to remove the systemd unit.");

            let (sender, receiver) = std::sync::mpsc::channel();
            thread::spawn(move || {
                let _ = sender.send(uninstall_service());
            });

            let w_poll = w.clone();
            glib::timeout_add_local(Duration::from_millis(100), move || {
                match receiver.try_recv() {
                    Ok(result) => {
                        w_poll.remove_button.set_sensitive(true);
                        match result {
                            Ok(()) => {
                                w_poll.remove_row.set_title("Remove background service");
                                w_poll.remove_row.set_subtitle(
                                    "Stop and delete battery-control.service and its configuration",
                                );
                                w_poll.show_disconnected();
                                w_poll
                                    .setup_row
                                    .set_title("Background service is not running");
                                w_poll.setup_row.set_subtitle(
                                    "Service removed. Install it again if you want to use charging controls.",
                                );
                                w_poll.setup_button.set_sensitive(true);
                            }
                            Err(err) => {
                                w_poll
                                    .remove_row
                                    .set_title("Removing background service failed");
                                w_poll.remove_row.set_subtitle(&err);
                            }
                        }
                        glib::ControlFlow::Break
                    }
                    Err(std::sync::mpsc::TryRecvError::Empty) => glib::ControlFlow::Continue,
                    Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                        w_poll.remove_button.set_sensitive(true);
                        w_poll
                            .remove_row
                            .set_title("Removing background service failed");
                        w_poll
                            .remove_row
                            .set_subtitle("The helper exited unexpectedly");
                        glib::ControlFlow::Break
                    }
                }
            });
        });
    }

    // Initial state and periodic refresh.
    match get_state() {
        Ok(state) => widgets.apply_state(&state),
        Err(_) => widgets.show_disconnected(),
    }

    let refresh_widgets = widgets.clone();
    glib::timeout_add_seconds_local(1, move || {
        match get_state() {
            Ok(state) => refresh_widgets.apply_state(&state),
            Err(_) => refresh_widgets.show_disconnected(),
        }
        glib::ControlFlow::Continue
    });

    window
}
