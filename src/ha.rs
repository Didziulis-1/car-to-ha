// SPDX-License-Identifier: GPL-3.0-only
//! Publishes the telemetry snapshot to Home Assistant over its REST API (POST /api/states/<id>
//! with a long-lived bearer token). GPS becomes a device_tracker entity (so it shows on the HA
//! map); speed, heading and gear become sensors. Runs on a worker thread - http/net block - so the
//! GUI thread only hands it a snapshot and the config.

use alloc::format;
use alloc::string::{String, ToString};
use alloc::vec::Vec;

use crate::http;
use crate::telemetry::Telemetry;
use crate::unit;

/// Where to publish. Saved in the "ha" record as five lines: host, port, token, prefix, enabled.
#[derive(Clone)]
pub struct Config {
    pub host: String,
    pub port: u16,
    pub token: String,
    pub prefix: String,
    pub enabled: bool,
}

impl Config {
    /// The saved settings exactly as entered (for the settings screen), or None if never saved.
    pub fn stored() -> Option<Config> {
        let raw = unit::load("ha")?;
        let s = String::from_utf8(raw).ok()?;
        let mut lines = s.lines();
        let host = lines.next().unwrap_or("").trim().to_string();
        let port = lines.next().unwrap_or("").trim().parse().unwrap_or(8123);
        let token = lines.next().unwrap_or("").trim().to_string();
        let prefix = {
            let p = lines.next().unwrap_or("").trim();
            if p.is_empty() { "volvo" } else { p }.to_string()
        };
        let enabled = lines.next().unwrap_or("").trim() == "1";
        Some(Config { host, port, token, prefix, enabled })
    }

    /// The settings to publish with: present only when enabled and complete.
    pub fn active() -> Option<Config> {
        Self::stored().filter(|c| c.enabled && !c.host.is_empty() && !c.token.is_empty())
    }

    pub fn to_record(&self) -> Vec<u8> {
        format!(
            "{}\n{}\n{}\n{}\n{}",
            self.host, self.port, self.token, self.prefix, if self.enabled { 1 } else { 0 }
        )
        .into_bytes()
    }
}

/// Publish one snapshot. Returns the first error, so the caller can show the link state.
pub fn publish(cfg: &Config, t: &Telemetry) -> Result<(), http::Error> {
    if t.has_fix {
        // any entity with latitude/longitude attributes shows on the HA map; source_type gps marks
        // it a tracker. Simulated fixes report "not_home" so they are obvious.
        let body = format!(
            "{{\"state\":\"{}\",\"attributes\":{{\"source_type\":\"gps\",\"latitude\":{:.6},\"longitude\":{:.6},\"gps_accuracy\":15,\"friendly_name\":\"Volvo\"}}}}",
            if t.live { "home" } else { "not_home" },
            t.lat,
            t.lon,
        );
        post(cfg, &format!("device_tracker.{}_gps", cfg.prefix), &body)?;
    }
    post(
        cfg,
        &format!("sensor.{}_speed", cfg.prefix),
        &format!(
            "{{\"state\":{:.0},\"attributes\":{{\"unit_of_measurement\":\"km/h\",\"icon\":\"mdi:speedometer\",\"friendly_name\":\"Speed\"}}}}",
            t.speed_kmh
        ),
    )?;
    post(
        cfg,
        &format!("sensor.{}_heading", cfg.prefix),
        &format!(
            "{{\"state\":{:.0},\"attributes\":{{\"unit_of_measurement\":\"\\u00b0\",\"icon\":\"mdi:compass\",\"friendly_name\":\"Heading\"}}}}",
            t.heading_deg
        ),
    )?;
    post(
        cfg,
        &format!("sensor.{}_gear", cfg.prefix),
        &format!(
            "{{\"state\":\"{}\",\"attributes\":{{\"icon\":\"mdi:car-shift-pattern\",\"friendly_name\":\"Gear\"}}}}",
            t.gear.label()
        ),
    )?;
    Ok(())
}

fn post(cfg: &Config, entity: &str, json: &str) -> Result<(), http::Error> {
    let path = format!("/api/states/{entity}");
    let r = http::post_json(&cfg.host, cfg.port, &path, &cfg.token, json.as_bytes(), 8000)?;
    if r.ok() {
        Ok(())
    } else {
        Err(http::Error::BadResponse)
    }
}
