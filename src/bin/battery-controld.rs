/* battery-controld.rs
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

use std::env;
use std::fs;
use std::io::{BufRead, BufReader, Write};
use std::os::unix::fs::{chown, PermissionsExt};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

const SOCKET_PATH: &str = "/run/battery-control.sock";
const CONFIG_DIR: &str = "/var/lib/battery-control";
const CONFIG_PATH: &str = "/var/lib/battery-control/config";

const CAPACITY_PATH: &str = "/sys/class/power_supply/battery/capacity";
const STATUS_PATH: &str = "/sys/class/power_supply/battery/status";
const CURRENT_NOW_PATH: &str = "/sys/class/power_supply/battery/current_now";
const VOLTAGE_NOW_PATH: &str = "/sys/class/power_supply/battery/voltage_now";
const TEMP_PATH: &str = "/sys/class/power_supply/battery/temp";
const ONLINE_PATHS: &[&str] = &[
    "/sys/class/power_supply/usb/online",
    "/sys/class/power_supply/ac/online",
    "/sys/class/power_supply/charger/online",
];

const CURRENT_CMD_PATH: &str = "/proc/mtk_battery_cmd/current_cmd";
const CHARGE_CURRENT_PATH: &str = "/sys/devices/platform/charger/chg1_current";

const MIN_CURRENT_UA: u32 = 300_000;
const MAX_CURRENT_UA: u32 = 2_200_000;
const MIN_LIMIT_SOC: u8 = 50;
const MAX_LIMIT_SOC: u8 = 100;
const POLL_INTERVAL: Duration = Duration::from_secs(2);

#[derive(Clone, Debug)]
struct Config {
    limit_enabled: bool,
    limit_soc: u8,
    hysteresis: u8,
    current_enabled: bool,
    current_limit_ua: u32,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            limit_enabled: false,
            limit_soc: 80,
            hysteresis: 5,
            current_enabled: false,
            current_limit_ua: 1_000_000,
        }
    }
}

impl Config {
    fn sanitize(&mut self) {
        self.limit_soc = self.limit_soc.clamp(MIN_LIMIT_SOC, MAX_LIMIT_SOC);
        self.hysteresis = self.hysteresis.clamp(1, 20);
        self.current_limit_ua = self
            .current_limit_ua
            .clamp(MIN_CURRENT_UA, MAX_CURRENT_UA);
    }

    fn load() -> Self {
        let mut config = Config::default();
        let Ok(contents) = fs::read_to_string(rooted(CONFIG_PATH)) else {
            return config;
        };

        for line in contents.lines() {
            let line = line.trim();
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            let Some((key, value)) = line.split_once('=') else {
                continue;
            };
            match key.trim() {
                "limit_enabled" => {
                    if let Ok(v) = value.trim().parse::<u8>() {
                        config.limit_enabled = v != 0;
                    }
                }
                "limit_soc" => {
                    if let Ok(v) = value.trim().parse::<u8>() {
                        config.limit_soc = v;
                    }
                }
                "hysteresis" => {
                    if let Ok(v) = value.trim().parse::<u8>() {
                        config.hysteresis = v;
                    }
                }
                "current_enabled" => {
                    if let Ok(v) = value.trim().parse::<u8>() {
                        config.current_enabled = v != 0;
                    }
                }
                "current_limit_ua" => {
                    if let Ok(v) = value.trim().parse::<u32>() {
                        config.current_limit_ua = v;
                    }
                }
                _ => {}
            }
        }

        config.sanitize();
        config
    }

    fn save(&self) -> std::io::Result<()> {
        let dir = rooted(CONFIG_DIR);
        fs::create_dir_all(&dir)?;
        let contents = format!(
            "limit_enabled={}\nlimit_soc={}\nhysteresis={}\ncurrent_enabled={}\ncurrent_limit_ua={}\n",
            bool_to_u8(self.limit_enabled),
            self.limit_soc,
            self.hysteresis,
            bool_to_u8(self.current_enabled),
            self.current_limit_ua,
        );
        let path = rooted(CONFIG_PATH);
        let tmp = path.with_extension("tmp");
        fs::write(&tmp, contents)?;
        fs::rename(tmp, path)?;
        Ok(())
    }
}

fn bool_to_u8(value: bool) -> u8 {
    if value { 1 } else { 0 }
}

fn rooted(path: &str) -> PathBuf {
    if let Some(root) = env::var_os("BATTERY_CONTROL_ROOT") {
        Path::new(&root).join(path.trim_start_matches('/'))
    } else {
        PathBuf::from(path)
    }
}

fn read_trimmed(path: &str) -> Option<String> {
    fs::read_to_string(rooted(path))
        .ok()
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty())
}

fn read_u64(path: &str) -> Option<u64> {
    read_trimmed(path)?.parse::<u64>().ok()
}

fn read_i64(path: &str) -> Option<i64> {
    read_trimmed(path)?.parse::<i64>().ok()
}

fn read_capacity() -> Option<u8> {
    read_u64(CAPACITY_PATH).map(|value| value.min(100) as u8)
}

fn read_online() -> bool {
    ONLINE_PATHS
        .iter()
        .filter_map(|path| read_u64(path))
        .any(|value| value != 0)
}

/// Returns `(usb_unlimited, cmd_discharging)` from
/// `/proc/mtk_battery_cmd/current_cmd`.
fn read_current_cmd() -> Option<(u8, bool)> {
    let value = read_trimmed(CURRENT_CMD_PATH)?;
    let mut parts = value.split_whitespace();
    let usb_unlimited = parts.next()?.parse::<u8>().ok()?;
    let cmd_discharging = parts
        .next()
        .and_then(|part| part.parse::<u8>().ok())
        .unwrap_or(0);
    Some((usb_unlimited, cmd_discharging != 0))
}

fn write_current_cmd(usb_unlimited: u8, disable_charging: bool) -> std::io::Result<()> {
    let path = rooted(CURRENT_CMD_PATH);
    fs::write(
        path,
        format!("{} {}\n", usb_unlimited, bool_to_u8(disable_charging)),
    )
}

fn read_hw_charge_current() -> Option<u64> {
    read_u64(CHARGE_CURRENT_PATH)
}

fn write_hw_charge_current(current_ua: u32) -> std::io::Result<()> {
    let path = rooted(CHARGE_CURRENT_PATH);
    // The MediaTek charger sysfs store handler parses base-16 input.
    fs::write(path, format!("{:x}\n", current_ua))
}

fn apply_config(config: &Config) {
    let capacity = read_capacity();
    let current_cmd = read_current_cmd();

    if let Some((usb_unlimited, currently_stopped)) = current_cmd {
        let desired_stopped = if config.limit_enabled {
            match capacity {
                Some(capacity) if capacity >= config.limit_soc => true,
                Some(capacity)
                    if capacity
                        <= config.limit_soc.saturating_sub(config.hysteresis) =>
                {
                    false
                }
                _ => currently_stopped,
            }
        } else {
            false
        };

        if desired_stopped != currently_stopped {
            if let Err(err) = write_current_cmd(usb_unlimited, desired_stopped) {
                eprintln!("battery-controld: failed to update current_cmd: {err}");
            }
        }
    } else {
        eprintln!("battery-controld: unable to read {CURRENT_CMD_PATH}");
    }

    let desired_current = if config.current_enabled {
        config.current_limit_ua
    } else {
        u32::MAX
    };
    let current_hw = read_hw_charge_current();
    if current_hw != Some(desired_current as u64) {
        if let Err(err) = write_hw_charge_current(desired_current) {
            eprintln!("battery-controld: failed to update charging current: {err}");
        }
    }
}

fn status_line(config: &Config) -> String {
    let capacity = read_capacity()
        .map(|value| value.to_string())
        .unwrap_or_else(|| "-1".to_string());
    let status = read_trimmed(STATUS_PATH)
        .unwrap_or_else(|| "Unknown".to_string())
        .replace(' ', "_");
    let current_now = read_i64(CURRENT_NOW_PATH).unwrap_or(0);
    let voltage_now = read_i64(VOLTAGE_NOW_PATH).unwrap_or(0);
    let temp = read_i64(TEMP_PATH).unwrap_or(0);
    let online = bool_to_u8(read_online());
    let charging_stopped = read_current_cmd()
        .map(|(_, stopped)| bool_to_u8(stopped))
        .unwrap_or(0);
    let hw_current = read_hw_charge_current()
        .map(|value| value.to_string())
        .unwrap_or_else(|| "-1".to_string());

    format!(
        "OK limit_enabled={} limit_soc={} hysteresis={} current_enabled={} current_limit={} capacity={} status={} current_now={} voltage_now={} temp={} online={} charging_stopped={} hw_current_limit={}",
        bool_to_u8(config.limit_enabled),
        config.limit_soc,
        config.hysteresis,
        bool_to_u8(config.current_enabled),
        config.current_limit_ua,
        capacity,
        status,
        current_now,
        voltage_now,
        temp,
        online,
        charging_stopped,
        hw_current
    )
}

fn parse_bool(value: &str) -> Result<bool, String> {
    match value {
        "1" | "true" | "yes" | "on" => Ok(true),
        "0" | "false" | "no" | "off" => Ok(false),
        _ => Err(format!("invalid boolean: {value}")),
    }
}

fn handle_set(config: &mut Config, key: &str, value: &str) -> Result<(), String> {
    match key {
        "limit_enabled" => config.limit_enabled = parse_bool(value)?,
        "limit_soc" => {
            let parsed = value
                .parse::<u8>()
                .map_err(|_| format!("invalid charge limit: {value}"))?;
            config.limit_soc = parsed.clamp(MIN_LIMIT_SOC, MAX_LIMIT_SOC);
        }
        "hysteresis" => {
            let parsed = value
                .parse::<u8>()
                .map_err(|_| format!("invalid hysteresis: {value}"))?;
            config.hysteresis = parsed.clamp(1, 20);
        }
        "current_enabled" => config.current_enabled = parse_bool(value)?,
        "current_limit" => {
            let parsed = value
                .parse::<u32>()
                .map_err(|_| format!("invalid current limit: {value}"))?;
            config.current_limit_ua = parsed.clamp(MIN_CURRENT_UA, MAX_CURRENT_UA);
        }
        _ => return Err(format!("unknown setting: {key}")),
    }
    Ok(())
}

fn handle_client(mut stream: UnixStream, config: &Arc<Mutex<Config>>) {
    let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
    let _ = stream.set_write_timeout(Some(Duration::from_secs(2)));

    let mut reader = BufReader::new(match stream.try_clone() {
        Ok(clone) => clone,
        Err(err) => {
            eprintln!("battery-controld: failed to clone client stream: {err}");
            return;
        }
    });

    let mut line = String::new();
    match reader.read_line(&mut line) {
        Ok(0) | Err(_) => return,
        Ok(_) => {}
    }

    let parts: Vec<&str> = line.split_whitespace().collect();
    if parts.is_empty() {
        let _ = writeln!(stream, "ERR empty command");
        return;
    }

    match parts[0] {
        "PING" => {
            let _ = writeln!(stream, "PONG");
        }
        "GET" => {
            let config = config.lock().unwrap();
            let _ = writeln!(stream, "{}", status_line(&config));
        }
        "SET" => {
            if parts.len() < 3 {
                let _ = writeln!(stream, "ERR usage: SET <key> <value>");
                return;
            }
            let key = parts[1];
            let value = parts[2];
            let mut config = config.lock().unwrap();
            match handle_set(&mut config, key, value) {
                Ok(()) => {
                    if let Err(err) = config.save() {
                        eprintln!("battery-controld: failed to save config: {err}");
                        let _ = writeln!(stream, "ERR failed to save config");
                        return;
                    }
                    apply_config(&config);
                    let _ = writeln!(stream, "{}", status_line(&config));
                }
                Err(err) => {
                    let _ = writeln!(stream, "ERR {err}");
                }
            }
        }
        _ => {
            let _ = writeln!(stream, "ERR unknown command");
        }
    }
}

fn prepare_socket() -> std::io::Result<UnixListener> {
    let path = rooted(SOCKET_PATH);
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    if path.exists() {
        let _ = fs::remove_file(&path);
    }

    let listener = UnixListener::bind(&path)?;
    let mut perms = fs::metadata(&path)?.permissions();
    perms.set_mode(0o660);
    fs::set_permissions(&path, perms)?;

    if let (Ok(uid), Ok(gid)) = (
        env::var("BATTERY_UI_UID").and_then(|v| {
            v.parse::<u32>()
                .map_err(|_| env::VarError::NotPresent)
        }),
        env::var("BATTERY_UI_GID").and_then(|v| {
            v.parse::<u32>()
                .map_err(|_| env::VarError::NotPresent)
        }),
    ) {
        if let Err(err) = chown(&path, Some(uid), Some(gid)) {
            eprintln!("battery-controld: failed to chown socket: {err}");
        }
    } else {
        // Fallback for manual testing without the systemd unit.
        let mut perms = fs::metadata(&path)?.permissions();
        perms.set_mode(0o666);
        fs::set_permissions(&path, perms)?;
    }

    Ok(listener)
}

fn main() {
    let mut initial_config = Config::load();
    initial_config.sanitize();
    let config = Arc::new(Mutex::new(initial_config));

    apply_config(&config.lock().unwrap());

    let listener = match prepare_socket() {
        Ok(listener) => listener,
        Err(err) => {
            eprintln!("battery-controld: failed to create socket: {err}");
            std::process::exit(1);
        }
    };

    let listener_config = Arc::clone(&config);
    thread::spawn(move || {
        for stream in listener.incoming() {
            match stream {
                Ok(stream) => {
                    let config = Arc::clone(&listener_config);
                    thread::spawn(move || handle_client(stream, &config));
                }
                Err(err) => {
                    eprintln!("battery-controld: accept failed: {err}");
                    thread::sleep(Duration::from_millis(200));
                }
            }
        }
    });

    loop {
        thread::sleep(POLL_INTERVAL);
        let config = config.lock().unwrap();
        apply_config(&config);
    }
}
