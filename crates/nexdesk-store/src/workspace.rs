use std::net::IpAddr;

use nexdesk_directory::DirectoryProxy;
use nexdesk_session::{collaboration::Quality, pairing::HostIdentity};
use rusqlite::{OptionalExtension, Transaction, TransactionBehavior, params};
use serde::{Deserialize, Serialize, de::IgnoredAny};
use zeroize::Zeroizing;

use crate::{Store, StoreError, delete_secret, entry, read_secret};

#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum WorkspaceThemeMode {
    Dark,
    Light,
    #[default]
    System,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields)]
pub struct WorkspacePreferences {
    // Accept persisted settings and requests from clients that still send this key.
    #[serde(rename = "theme_preset", skip_serializing)]
    _legacy_theme_preset: IgnoredAny,
    pub theme_mode: WorkspaceThemeMode,
    pub fullscreen: bool,
    pub remember_presets: bool,
    pub quality: Option<u8>,
    pub actual_pixels: bool,
    pub fps: Option<u16>,
    pub match_local_resolution: bool,
    pub low_latency: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub chroma_444: Option<bool>,
    pub play_sound: bool,
    pub clipboard: Option<bool>,
    pub scale_cursor: bool,
    pub fixed_fps: bool,
    pub vsync: bool,
    pub accelerated_rendering: bool,
    pub hardware_decode: bool,
    pub bandwidth: Option<u16>,
    pub sharpness: u16,
    pub forward_shortcuts: bool,
    pub map_modifiers: bool,
    pub unicode_input: bool,
    pub wheel_speed: u16,
    pub invert_wheel: bool,
    pub swap_buttons: bool,
    pub save_passwords: bool,
    pub shortcuts: [Option<WorkspaceShortcut>; 5],
    pub proxy: WorkspaceProxy,
}

impl Default for WorkspacePreferences {
    fn default() -> Self {
        Self {
            _legacy_theme_preset: IgnoredAny,
            theme_mode: WorkspaceThemeMode::default(),
            fullscreen: false,
            remember_presets: true,
            quality: None,
            actual_pixels: false,
            fps: None,
            match_local_resolution: false,
            low_latency: false,
            chroma_444: None,
            play_sound: true,
            clipboard: None,
            scale_cursor: true,
            fixed_fps: false,
            vsync: false,
            accelerated_rendering: true,
            hardware_decode: true,
            bandwidth: None,
            sharpness: 100,
            forward_shortcuts: true,
            map_modifiers: false,
            unicode_input: true,
            wheel_speed: 100,
            invert_wheel: false,
            swap_buttons: false,
            save_passwords: true,
            shortcuts: [None; 5],
            proxy: WorkspaceProxy::default(),
        }
    }
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct WorkspaceShortcut {
    pub key: u64,
    pub modifiers: u8,
}

#[derive(Clone, Debug, Default, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields)]
pub struct WorkspaceProxy {
    pub enabled: bool,
    pub socks5: bool,
    pub host: String,
    pub port: Option<u16>,
    pub username: String,
}

#[derive(Clone, Debug, Default, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields)]
pub struct SessionPreset {
    pub fullscreen: Option<bool>,
    pub scale: Option<u8>,
    pub zoom_percent: Option<u16>,
    pub lift_shadows: Option<bool>,
    pub quality: Option<Quality>,
    pub volume: Option<u8>,
}

impl WorkspaceProxy {
    fn valid(&self) -> bool {
        self.host.len() <= 253
            && (self.host.is_empty() || valid_proxy_host(&self.host))
            && self.port != Some(0)
            && self.username.len() <= 128
            && !self.username.chars().any(char::is_control)
            && (!self.enabled || !self.host.is_empty() && self.port.is_some())
    }

    fn account(&self) -> String {
        // Tie the credential to its authority and account. It is never serialized.
        use sha2::{Digest, Sha256};
        let identity = format!(
            "{}\n{}\n{}\n{}",
            self.socks5,
            self.host.to_ascii_lowercase(),
            self.port.unwrap_or_default(),
            self.username,
        );
        format!("workspace-proxy-{:x}", Sha256::digest(identity.as_bytes()))
    }
}

fn valid_proxy_host(host: &str) -> bool {
    let address = host
        .strip_prefix('[')
        .and_then(|value| value.strip_suffix(']'))
        .unwrap_or(host);
    address.parse::<IpAddr>().is_ok()
        || host.trim_end_matches('.').split('.').all(|label| {
            !label.is_empty()
                && label.len() <= 63
                && !label.starts_with('-')
                && !label.ends_with('-')
                && label
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-')
        })
}

impl WorkspacePreferences {
    fn valid(&self) -> bool {
        self.quality.is_none_or(|value| value <= 4)
            && self
                .fps
                .is_none_or(|fps| matches!(fps, 30 | 60 | 144 | 160 | 240))
            && self
                .bandwidth
                .is_none_or(|rate| matches!(rate, 0 | 1 | 3 | 5 | 10 | 20 | 30 | 40 | 50))
            && self.sharpness <= 300
            && (50..=200).contains(&self.wheel_speed)
            && self
                .shortcuts
                .iter()
                .flatten()
                .all(|shortcut| shortcut.key != 0 && (1..=15).contains(&shortcut.modifiers))
            && self.proxy.valid()
    }
}

impl Store {
    pub fn workspace_preferences(&self) -> Result<WorkspacePreferences, StoreError> {
        let saved: Option<String> = self
            .db
            .query_row(
                "SELECT json FROM workspace_preferences WHERE id=1",
                [],
                |row| row.get(0),
            )
            .optional()?;
        let settings: WorkspacePreferences = saved
            .as_deref()
            .map(serde_json::from_str)
            .transpose()
            .map_err(|_| StoreError::Invalid)?
            .unwrap_or_default();
        settings
            .valid()
            .then_some(settings)
            .ok_or(StoreError::Invalid)
    }

    pub fn save_workspace_preferences(
        &self,
        settings: WorkspacePreferences,
    ) -> Result<WorkspacePreferences, StoreError> {
        self.save_workspace_with_proxy(settings, None)
    }

    pub fn save_workspace_with_proxy(
        &self,
        settings: WorkspacePreferences,
        password: Option<&str>,
    ) -> Result<WorkspacePreferences, StoreError> {
        if !settings.valid() {
            return Err(StoreError::Invalid);
        }
        let _lock = self.lock_credentials()?;
        let value = serde_json::to_string(&settings).map_err(|_| StoreError::Invalid)?;
        if let Some(password) = password {
            settings.proxy.validate_password(password)?;
        }
        let previous = self.workspace_preferences()?.proxy;
        let next_account = settings.proxy.account();
        let old_account = previous.account();
        let retire = !previous.username.is_empty()
            && (old_account != next_account || previous.enabled && !settings.proxy.enabled);
        let mut changes = Vec::with_capacity(2);
        if retire {
            let backup = read_secret(&old_account)?;
            if backup.is_some() {
                changes.push((old_account, backup, ""));
            }
        }
        if let Some(password) = password
            && (settings.proxy.enabled || !retire)
        {
            let backup = read_secret(&next_account)?;
            changes.push((next_account, backup, password));
        }
        let write = Transaction::new_unchecked(&self.db, TransactionBehavior::Immediate)?;
        write.execute(
            "INSERT INTO workspace_preferences VALUES (1,?1)
             ON CONFLICT(id) DO UPDATE SET json=excluded.json",
            [value],
        )?;
        let mut applied = 0;
        let result = (|| {
            for (account, _, password) in &changes {
                applied += 1;
                write_proxy_password(account, password)?;
            }
            write.commit().map_err(StoreError::from)
        })();
        if result.is_err() {
            for (account, backup, _) in changes.into_iter().take(applied).rev() {
                let _ = match backup {
                    Some(bytes) => entry(&account)
                        .and_then(|entry| entry.set_secret(&bytes).map_err(StoreError::from)),
                    None => delete_secret(&account),
                };
            }
        }
        result?;
        Ok(settings)
    }

    pub fn directory_proxy(&self) -> Result<Option<DirectoryProxy>, StoreError> {
        let _lock = self.lock_credentials()?;
        let proxy = self.workspace_preferences()?.proxy;
        if !proxy.enabled {
            return Ok(None);
        }
        let bytes = if proxy.username.is_empty() {
            None
        } else {
            read_secret(&proxy.account())?
        };
        let password = Zeroizing::new(
            bytes
                .as_deref()
                .map(|value| std::str::from_utf8(value))
                .transpose()
                .map_err(|_| StoreError::Invalid)?
                .unwrap_or_default()
                .to_owned(),
        );
        DirectoryProxy::new(
            proxy.socks5,
            &proxy.host,
            proxy.port.ok_or(StoreError::Invalid)?,
            proxy.username,
            password,
        )
        .map(Some)
        .map_err(|_| StoreError::Invalid)
    }

    pub fn set_workspace_proxy_password(
        &self,
        proxy: WorkspaceProxy,
        password: &str,
    ) -> Result<(), StoreError> {
        proxy.validate_password(password)?;
        let _lock = self.lock_credentials()?;
        write_proxy_password(&proxy.account(), password)
    }

    pub fn session_preset(
        &self,
        mode: &str,
        identity: &str,
    ) -> Result<Option<SessionPreset>, StoreError> {
        check_preset_key(mode, identity)?;
        let value: Option<String> = self
            .db
            .query_row(
                "SELECT json FROM device_session_presets WHERE mode=?1 AND identity=?2",
                params![mode, identity],
                |row| row.get(0),
            )
            .optional()?;
        value
            .as_deref()
            .map(serde_json::from_str)
            .transpose()
            .map_err(|_| StoreError::Invalid)
    }

    pub fn save_session_preset(
        &self,
        mode: &str,
        identity: &str,
        preset: SessionPreset,
    ) -> Result<(), StoreError> {
        check_preset_key(mode, identity)?;
        if preset.scale.is_some_and(|scale| scale > 2)
            || preset
                .zoom_percent
                .is_some_and(|zoom| !(100..=400).contains(&zoom))
            || preset.volume.is_some_and(|volume| volume > 100)
            || preset.quality.is_some_and(|quality| !quality.valid())
        {
            return Err(StoreError::Invalid);
        }
        let write = self.db.unchecked_transaction()?;
        write.execute(
            "INSERT INTO device_session_presets VALUES (?1,?2,?3,unixepoch())
             ON CONFLICT(mode,identity) DO UPDATE SET json=excluded.json,updated_at=excluded.updated_at",
            params![mode, identity, serde_json::to_string(&preset).map_err(|_| StoreError::Invalid)?],
        )?;
        write.execute(
            "DELETE FROM device_session_presets WHERE rowid IN
             (SELECT rowid FROM device_session_presets ORDER BY updated_at DESC,rowid DESC LIMIT -1 OFFSET 128)",
            [],
        )?;
        write.commit()?;
        Ok(())
    }

    pub fn clear_session_presets(&self) -> Result<(), StoreError> {
        self.db.execute("DELETE FROM device_session_presets", [])?;
        Ok(())
    }
}

impl WorkspaceProxy {
    fn validate_password(&self, password: &str) -> Result<(), StoreError> {
        if !self.valid()
            || self.host.is_empty()
            || self.port.is_none()
            || password.len() > if self.socks5 { 255 } else { 512 }
            || password.chars().any(char::is_control)
            || !self.socks5 && self.username.contains(':')
            || self.username.is_empty() && !password.is_empty()
        {
            return Err(StoreError::Invalid);
        }
        Ok(())
    }
}

fn write_proxy_password(account: &str, password: &str) -> Result<(), StoreError> {
    if password.is_empty() {
        delete_secret(account)
    } else {
        entry(account)?
            .set_secret(password.as_bytes())
            .map_err(StoreError::from)
    }
}

fn check_preset_key(mode: &str, identity: &str) -> Result<(), StoreError> {
    if matches!(mode, "lan" | "id") && identity.parse::<HostIdentity>().is_ok() {
        Ok(())
    } else {
        Err(StoreError::Invalid)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::DesktopPreferences;
    use nexdesk_session::pairing::{AccessCode, HostPairing};

    #[test]
    fn workspace_preferences_roundtrip_without_changing_existing_defaults()
    -> Result<(), Box<dyn std::error::Error>> {
        let scratch = tempfile::tempdir()?;
        let path = scratch.path().join("desktop.sqlite3");
        let store = Store::open_at(&path)?;
        assert!(!store.desktop_preferences()?.id_receive_disabled);
        store.save_desktop_preferences(DesktopPreferences {
            id_receive_disabled: true,
            ..DesktopPreferences::default()
        })?;
        let legacy = serde_json::from_str::<WorkspacePreferences>("{}")?;
        assert!(!legacy.vsync);
        assert_eq!(legacy.theme_mode, WorkspaceThemeMode::System);
        let old_theme: WorkspacePreferences =
            serde_json::from_str(r#"{"theme_preset":"warm_paper","theme_mode":"dark"}"#)?;
        assert_eq!(old_theme.theme_mode, WorkspaceThemeMode::Dark);
        assert!(
            serde_json::to_value(&old_theme)?
                .get("theme_preset")
                .is_none()
        );
        let settings = WorkspacePreferences {
            theme_mode: WorkspaceThemeMode::System,
            vsync: true,
            fps: Some(240),
            save_passwords: false,
            wheel_speed: 140,
            proxy: WorkspaceProxy {
                enabled: true,
                socks5: true,
                host: "proxy.example.test".into(),
                port: Some(1080),
                username: "fixture".into(),
            },
            ..WorkspacePreferences::default()
        };
        store.save_workspace_preferences(settings)?;
        drop(store);
        let restored = Store::open_at(&path)?;
        let settings = restored.workspace_preferences()?;
        assert_eq!(settings.theme_mode, WorkspaceThemeMode::System);
        assert!(settings.vsync);
        assert_eq!(settings.fps, Some(240));
        assert_eq!(settings.wheel_speed, 140);
        assert!(!settings.save_passwords);
        assert!(restored.desktop_preferences()?.id_receive_disabled);
        assert!(restored.desktop_preferences()?.lan_allowed);
        assert_eq!(settings.proxy.host, "proxy.example.test");
        assert!(
            serde_json::to_value(settings)?["proxy"]
                .get("password")
                .is_none()
        );
        assert!(
            restored
                .save_workspace_preferences(WorkspacePreferences {
                    wheel_speed: 1000,
                    ..WorkspacePreferences::default()
                })
                .is_err()
        );
        Ok(())
    }

    #[test]
    fn session_presets_are_separate_for_each_transport() -> Result<(), StoreError> {
        let store = Store::open_at(std::path::Path::new(":memory:"))?;
        let identity = HostPairing::enroll(&AccessCode::parse(b"Yr6kN5")?)?
            .identity()
            .to_string();
        store.save_session_preset(
            "id",
            &identity,
            SessionPreset {
                scale: Some(2),
                ..SessionPreset::default()
            },
        )?;
        assert!(store.session_preset("lan", &identity)?.is_none());
        assert_eq!(
            store
                .session_preset("id", &identity)?
                .and_then(|preset| preset.scale),
            Some(2)
        );
        store.clear_session_presets()?;
        assert!(store.session_preset("id", &identity)?.is_none());
        Ok(())
    }
}
