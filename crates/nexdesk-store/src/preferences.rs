use std::{net::SocketAddr, path::Path};

use nexdesk_core::{DEFAULT_LAN_PORT, LanEndpoint, local_listener_ip};
use nexdesk_directory::ServerOrigin;
use nexdesk_session::collaboration::{Capabilities, Codec, EncodingPreference, ResolutionLimit};
use rusqlite::{OptionalExtension, Transaction, TransactionBehavior, params};
use serde::{Deserialize, Serialize};

use crate::{HostPreferences, Store, StoreError};

#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
#[repr(u8)]
pub enum ApprovalPolicy {
    // Values 0 and 1 preserve the previous desktop_access_policy toggle.
    #[default]
    Manual = 0,
    TrustedDevices = 1,
    Password = 2,
    TrustedOnly = 3,
}

fn read_approval_policy<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<ApprovalPolicy, D::Error> {
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum SavedPolicy {
        Policy(ApprovalPolicy),
        Unattended(bool),
    }
    Ok(match SavedPolicy::deserialize(deserializer)? {
        SavedPolicy::Policy(policy) => policy,
        SavedPolicy::Unattended(true) => ApprovalPolicy::TrustedDevices,
        SavedPolicy::Unattended(false) => ApprovalPolicy::Manual,
    })
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(default, deny_unknown_fields)]
pub struct DesktopPermissions {
    pub request_control: bool,
    pub request_capabilities: Capabilities,
    pub device_authorization: bool,
    pub allow_control: bool,
    pub allowed_capabilities: Capabilities,
}

impl Default for DesktopPermissions {
    fn default() -> Self {
        Self {
            request_control: true,
            request_capabilities: Capabilities::AUDIO
                .with(Capabilities::CLIPBOARD)
                .with(Capabilities::DISPLAY)
                .with(Capabilities::TEXT),
            device_authorization: false,
            allow_control: true,
            allowed_capabilities: Capabilities::ALL.without(Capabilities::SHELL),
        }
    }
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(default, deny_unknown_fields)]
pub struct DesktopPreferences {
    pub use_self_hosted: bool,
    pub directory: String,
    pub lan_allowed: bool,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub lan_discovery_disabled: bool,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub id_receive_disabled: bool,
    pub force_relay: bool,
    pub address: String,
    pub port: u16,
    pub source: String,
    pub share_root: String,
    pub allow_shell: bool,
    #[serde(alias = "unattended", deserialize_with = "read_approval_policy")]
    pub approval_policy: ApprovalPolicy,
    pub download_root: String,
    pub quality: String,
    pub fps: u16,
    pub video: DesktopVideoPreferences,
    pub permissions: DesktopPermissions,
}

#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(default, deny_unknown_fields)]
pub struct DesktopVideoPreferences {
    pub resolution: Option<ResolutionLimit>,
    pub max_mbps: Option<u16>,
    pub encoding: EncodingPreference,
}

impl Default for DesktopPreferences {
    fn default() -> Self {
        Self {
            use_self_hosted: false,
            directory: String::new(),
            lan_allowed: true,
            lan_discovery_disabled: false,
            id_receive_disabled: false,
            force_relay: false,
            address: String::new(),
            port: DEFAULT_LAN_PORT,
            source: String::new(),
            share_root: String::new(),
            allow_shell: false,
            approval_policy: ApprovalPolicy::Manual,
            download_root: String::new(),
            quality: "auto".into(),
            fps: 30,
            video: DesktopVideoPreferences::default(),
            permissions: DesktopPermissions::default(),
        }
    }
}

impl DesktopPreferences {
    pub fn validated(mut self) -> Result<Self, StoreError> {
        if self.approval_policy == ApprovalPolicy::TrustedOnly {
            self.allow_shell = false;
        }
        if !self.directory.trim().is_empty() {
            self.directory = self
                .directory
                .parse::<ServerOrigin>()
                .map_err(|_| StoreError::Invalid)?
                .to_string();
        } else if self.use_self_hosted {
            return Err(StoreError::Invalid);
        } else {
            self.directory.clear();
        }
        if self.port == 0
            || (!self.address.is_empty() && self.lan_endpoint(&self.address).is_err())
            || !(self.source.is_empty()
                || self.source == "picker"
                || self
                    .source
                    .strip_prefix("screen:")
                    .is_some_and(|id| id.len() <= 20 && id.parse::<u64>().is_ok()))
            || !valid_path(&self.share_root)
            || !valid_path(&self.download_root)
            || !matches!(self.quality.as_str(), "auto" | "clear" | "smooth")
            || !(10..=60).contains(&self.fps)
            || self
                .video
                .max_mbps
                .is_some_and(|rate| !(1..=80).contains(&rate))
            || !Capabilities::ALL.without(Capabilities::SHELL).includes(
                self.permissions
                    .request_capabilities
                    .with(self.permissions.allowed_capabilities),
            )
        {
            return Err(StoreError::Invalid);
        }
        if !self.address.is_empty() {
            self.address = self.lan_endpoint(&self.address)?.ip().to_string();
        }
        Ok(self)
    }

    pub fn active_origin(&self, default: &str) -> Result<Option<ServerOrigin>, StoreError> {
        let value = if self.use_self_hosted {
            &self.directory
        } else {
            default
        };
        if value.is_empty() {
            return Ok(None);
        }
        Ok(Some(value.parse().map_err(|_| StoreError::Invalid)?))
    }

    pub fn lan_endpoint(&self, address: &str) -> Result<SocketAddr, StoreError> {
        let endpoint = LanEndpoint::parse(address, &self.port.to_string())
            .map_err(|_| StoreError::Invalid)?
            .socket_addr();
        if !local_listener_ip(endpoint.ip()) {
            return Err(StoreError::Invalid);
        }
        Ok(endpoint)
    }
}

fn valid_path(path: &str) -> bool {
    path.is_empty() || (path.len() <= 2048 && !path.contains('\0') && Path::new(path).is_absolute())
}

impl Store {
    pub fn desktop_preferences(&self) -> Result<DesktopPreferences, StoreError> {
        // All helpers use this connection. Their reads therefore share the
        // snapshot established by the first SELECT in the transaction.
        let snapshot = Transaction::new_unchecked(&self.db, TransactionBehavior::Deferred)?;
        let settings = self.read_desktop_preferences()?;
        snapshot.commit()?;
        Ok(settings)
    }

    fn read_desktop_preferences(&self) -> Result<DesktopPreferences, StoreError> {
        let settings = self
            .db
            .query_row(
                "SELECT use_self_hosted,directory,lan_allowed,address,port,source,
                        share_root,allow_shell,download_root,quality,fps
                 FROM desktop_preferences WHERE id=1",
                [],
                |row| {
                    Ok(DesktopPreferences {
                        use_self_hosted: row.get(0)?,
                        directory: row.get(1)?,
                        lan_allowed: row.get(2)?,
                        lan_discovery_disabled: false,
                        address: row.get(3)?,
                        port: row.get(4)?,
                        source: row.get(5)?,
                        share_root: row.get(6)?,
                        allow_shell: row.get(7)?,
                        download_root: row.get(8)?,
                        quality: row.get(9)?,
                        fps: row.get(10)?,
                        approval_policy: ApprovalPolicy::Manual,
                        force_relay: false,
                        id_receive_disabled: false,
                        video: DesktopVideoPreferences::default(),
                        permissions: DesktopPermissions::default(),
                    })
                },
            )
            .optional()?;
        if let Some(mut settings) = settings {
            settings.approval_policy = self.approval_policy()?;
            settings.permissions = self.desktop_permissions()?;
            settings.video = self.desktop_video_preferences()?;
            settings.lan_discovery_disabled = !self
                .db
                .query_row(
                    "SELECT enabled FROM desktop_lan_discovery WHERE id=1",
                    [],
                    |row| row.get::<_, bool>(0),
                )
                .optional()?
                .unwrap_or(true);
            settings.id_receive_disabled = !self
                .db
                .query_row(
                    "SELECT enabled FROM desktop_id_receiver WHERE id=1",
                    [],
                    |row| row.get::<_, bool>(0),
                )
                .optional()?
                .unwrap_or(true);
            settings.force_relay = self
                .db
                .query_row(
                    "SELECT force_relay FROM desktop_transport WHERE id=1",
                    [],
                    |row| row.get(0),
                )
                .optional()?
                .unwrap_or_default();
            return settings.validated();
        }

        let Some(HostPreferences {
            address,
            port,
            source,
            share_root,
            directory,
        }) = self.host_preferences()?
        else {
            return Ok(DesktopPreferences::default());
        };
        DesktopPreferences {
            use_self_hosted: !directory.is_empty(),
            directory,
            address,
            port,
            source,
            share_root,
            ..DesktopPreferences::default()
        }
        .validated()
    }

    fn approval_policy(&self) -> Result<ApprovalPolicy, StoreError> {
        let value: u8 = self
            .db
            .query_row(
                "SELECT unattended FROM desktop_access_policy WHERE id=1",
                [],
                |row| row.get(0),
            )
            .optional()?
            .unwrap_or_default();
        match value {
            0 => Ok(ApprovalPolicy::Manual),
            1 => Ok(ApprovalPolicy::TrustedDevices),
            2 => Ok(ApprovalPolicy::Password),
            3 => Ok(ApprovalPolicy::TrustedOnly),
            _ => Err(StoreError::Invalid),
        }
    }

    fn desktop_permissions(&self) -> Result<DesktopPermissions, StoreError> {
        let saved = self
            .db
            .query_row(
                "SELECT request_control,request_capabilities,device_authorization,
                    allow_control,allowed_capabilities FROM desktop_permissions WHERE id=1",
                [],
                |row| {
                    Ok((
                        row.get(0)?,
                        row.get(1)?,
                        row.get(2)?,
                        row.get(3)?,
                        row.get(4)?,
                    ))
                },
            )
            .optional()?;
        let Some((request_control, request, device_authorization, allow_control, allowed)) = saved
        else {
            return Ok(DesktopPermissions::default());
        };
        Ok(DesktopPermissions {
            request_control,
            request_capabilities: Capabilities::from_bits(request).ok_or(StoreError::Invalid)?,
            device_authorization,
            allow_control,
            allowed_capabilities: Capabilities::from_bits(allowed).ok_or(StoreError::Invalid)?,
        })
    }

    pub fn save_desktop_preferences(
        &self,
        settings: DesktopPreferences,
    ) -> Result<DesktopPreferences, StoreError> {
        let settings = settings.validated()?;
        let transaction = Transaction::new_unchecked(&self.db, TransactionBehavior::Immediate)?;
        transaction.execute(
            "INSERT INTO desktop_preferences VALUES (1,?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11)
             ON CONFLICT(id) DO UPDATE SET use_self_hosted=excluded.use_self_hosted,
                directory=excluded.directory,lan_allowed=excluded.lan_allowed,
                address=excluded.address,port=excluded.port,source=excluded.source,
                share_root=excluded.share_root,allow_shell=excluded.allow_shell,
                download_root=excluded.download_root,quality=excluded.quality,fps=excluded.fps",
            params![
                settings.use_self_hosted,
                settings.directory,
                settings.lan_allowed,
                settings.address,
                settings.port,
                settings.source,
                settings.share_root,
                settings.allow_shell,
                settings.download_root,
                settings.quality,
                settings.fps,
            ],
        )?;
        transaction.execute(
            "INSERT INTO desktop_access_policy (id,unattended) VALUES (1,?1)
             ON CONFLICT(id) DO UPDATE SET unattended=excluded.unattended",
            [settings.approval_policy as u8],
        )?;
        transaction.execute(
            "INSERT INTO desktop_transport (id,force_relay) VALUES (1,?1)
             ON CONFLICT(id) DO UPDATE SET force_relay=excluded.force_relay",
            [settings.force_relay],
        )?;
        transaction.execute(
            "INSERT INTO desktop_id_receiver VALUES (1,?1)
             ON CONFLICT(id) DO UPDATE SET enabled=excluded.enabled",
            [!settings.id_receive_disabled],
        )?;
        transaction.execute(
            "INSERT INTO desktop_lan_discovery VALUES (1,?1)
             ON CONFLICT(id) DO UPDATE SET enabled=excluded.enabled",
            [!settings.lan_discovery_disabled],
        )?;
        transaction.execute(
            "INSERT INTO desktop_video (id,resolution,max_mbps,codec,software)
             VALUES (1,?1,?2,?3,?4)
             ON CONFLICT(id) DO UPDATE SET resolution=excluded.resolution,
                max_mbps=excluded.max_mbps,codec=excluded.codec,software=excluded.software",
            params![
                settings.video.resolution.map(|value| value as u8),
                settings.video.max_mbps,
                settings.video.encoding.codec.map(|value| value as u8),
                settings.video.encoding.software,
            ],
        )?;
        let permissions = settings.permissions;
        transaction.execute(
            "INSERT INTO desktop_permissions VALUES (1,?1,?2,?3,?4,?5)
             ON CONFLICT(id) DO UPDATE SET request_control=excluded.request_control,
                request_capabilities=excluded.request_capabilities,
                device_authorization=excluded.device_authorization,allow_control=excluded.allow_control,
                allowed_capabilities=excluded.allowed_capabilities",
            params![
                permissions.request_control,
                permissions.request_capabilities.bits(),
                permissions.device_authorization,
                permissions.allow_control,
                permissions.allowed_capabilities.bits(),
            ],
        )?;
        transaction.commit()?;
        Ok(settings)
    }

    fn desktop_video_preferences(&self) -> Result<DesktopVideoPreferences, StoreError> {
        let row = self
            .db
            .query_row(
                "SELECT resolution,max_mbps,codec,software FROM desktop_video WHERE id=1",
                [],
                |row| {
                    Ok((
                        row.get::<_, Option<u8>>(0)?,
                        row.get(1)?,
                        row.get::<_, Option<u8>>(2)?,
                        row.get(3)?,
                    ))
                },
            )
            .optional()?;
        let Some((resolution, max_mbps, codec, software)) = row else {
            return Ok(DesktopVideoPreferences::default());
        };
        Ok(DesktopVideoPreferences {
            resolution: resolution
                .map(|value| ResolutionLimit::from_value(value).ok_or(StoreError::Invalid))
                .transpose()?,
            max_mbps,
            encoding: EncodingPreference {
                codec: codec
                    .map(|value| Codec::from_value(value).ok_or(StoreError::Invalid))
                    .transpose()?,
                software,
            },
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn new_desktop_requests_display_but_preserves_saved_permission_masks() -> Result<(), StoreError>
    {
        let store = Store::open_at(Path::new(":memory:"))?;
        let mut settings = store.desktop_preferences()?;
        assert_eq!(settings.permissions.request_capabilities.bits(), 51);
        assert_eq!(settings.permissions.allowed_capabilities.bits(), 63);
        settings.permissions.request_capabilities = Capabilities::from_bits(35).unwrap();
        store.save_desktop_preferences(settings)?;
        assert_eq!(
            store
                .desktop_preferences()?
                .permissions
                .request_capabilities
                .bits(),
            35
        );
        Ok(())
    }

    #[test]
    fn discovery_can_be_disabled_without_disabling_the_lan_listener() -> Result<(), StoreError> {
        let store = Store::open_at(Path::new(":memory:"))?;
        assert!(!store.desktop_preferences()?.lan_discovery_disabled);
        store.save_desktop_preferences(DesktopPreferences {
            lan_discovery_disabled: true,
            ..DesktopPreferences::default()
        })?;
        let settings = store.desktop_preferences()?;
        assert!(settings.lan_discovery_disabled);
        assert!(settings.lan_allowed);
        store.save_desktop_preferences(DesktopPreferences {
            lan_allowed: false,
            lan_discovery_disabled: false,
            ..settings
        })?;
        assert!(!store.desktop_preferences()?.lan_discovery_disabled);
        assert!(!store.desktop_preferences()?.lan_allowed);
        Ok(())
    }

    #[test]
    fn approval_policy_preserves_legacy_values_and_persists_password_mode() -> Result<(), StoreError>
    {
        let store = Store::open_at(Path::new(":memory:"))?;
        store.save_desktop_preferences(DesktopPreferences::default())?;
        for (value, expected) in [
            (false, ApprovalPolicy::Manual),
            (true, ApprovalPolicy::TrustedDevices),
        ] {
            let legacy = DesktopPreferences::deserialize(serde::de::value::MapDeserializer::<
                _,
                serde::de::value::Error,
            >::new(
                [("unattended", value)].into_iter()
            ))
            .unwrap();
            assert_eq!(legacy.approval_policy, expected);
            store
                .db
                .execute("UPDATE desktop_access_policy SET unattended=?1", [value])?;
            assert_eq!(store.desktop_preferences()?.approval_policy, expected);
        }
        store.save_desktop_preferences(DesktopPreferences {
            approval_policy: ApprovalPolicy::Password,
            ..DesktopPreferences::default()
        })?;
        assert_eq!(
            store.desktop_preferences()?.approval_policy,
            ApprovalPolicy::Password
        );
        Ok(())
    }

    #[test]
    fn preserves_legacy_profile_and_remembers_inactive_directory() -> Result<(), StoreError> {
        let store = Store::open_at(Path::new(":memory:"))?;
        assert_eq!(store.desktop_preferences()?, DesktopPreferences::default());
        store.save_host_preferences(&HostPreferences {
            address: "192.168.12.15".into(),
            port: 55000,
            source: "screen:4".into(),
            share_root: String::new(),
            directory: "https://PRIVATE.example.test:443/".into(),
        })?;
        let mut migrated = store.desktop_preferences()?;
        assert!(migrated.use_self_hosted);
        assert_eq!(migrated.directory, "https://private.example.test");
        assert_eq!(migrated.port, 55000);
        assert_eq!(migrated.source, "screen:4");
        migrated.use_self_hosted = false;
        migrated.force_relay = true;
        migrated.video = DesktopVideoPreferences {
            resolution: Some(ResolutionLimit::Qhd),
            max_mbps: Some(16),
            encoding: EncodingPreference {
                codec: Some(Codec::Av1),
                software: true,
            },
        };
        migrated.permissions.device_authorization = true;
        migrated.permissions.allow_control = false;
        migrated.permissions.allowed_capabilities = Capabilities::AUDIO;
        assert_eq!(store.save_desktop_preferences(migrated.clone())?, migrated);
        assert_eq!(store.desktop_preferences()?, migrated);
        assert_eq!(
            migrated
                .active_origin("https://default.example.test")?
                .map(|origin| origin.to_string()),
            Some("https://default.example.test".into())
        );
        assert!(migrated.active_origin("")?.is_none());
        Ok(())
    }

    #[test]
    fn trusted_only_uses_existing_unexpired_grants_without_enrolling() -> Result<(), StoreError> {
        use nexdesk_session::controller::ControllerIdentity;

        let store = Store::open_at(Path::new(":memory:"))?;
        let mut settings = DesktopPreferences {
            approval_policy: ApprovalPolicy::TrustedDevices,
            ..DesktopPreferences::default()
        };
        store.save_desktop_preferences(settings.clone())?;
        let identity = ControllerIdentity::parse(&"A".repeat(43))?;
        let scope = "https://directory.example.test";
        store.trust_controller(scope, &identity, true, Capabilities::CLIPBOARD)?;
        settings.approval_policy = ApprovalPolicy::TrustedOnly;
        store.save_desktop_preferences(settings.clone())?;
        assert_eq!(store.desktop_preferences()?, settings);
        assert_eq!(
            store.controller_grant(scope, &identity)?,
            Some((true, Capabilities::CLIPBOARD)),
        );
        assert!(store.controller_grant("lan", &identity)?.is_none());
        assert!(
            store
                .trust_controller("lan", &identity, true, Capabilities::default())
                .is_err()
        );
        store
            .db
            .execute("UPDATE trusted_controller SET expires_at=unixepoch()", [])?;
        assert!(store.controller_grant(scope, &identity)?.is_none());
        Ok(())
    }

    #[test]
    fn trusted_only_clears_shell_on_save_and_when_reading_older_settings() -> Result<(), StoreError>
    {
        let store = Store::open_at(Path::new(":memory:"))?;
        let settings = DesktopPreferences {
            allow_shell: true,
            approval_policy: ApprovalPolicy::TrustedOnly,
            ..DesktopPreferences::default()
        };
        assert!(!store.save_desktop_preferences(settings)?.allow_shell);
        store
            .db
            .execute("UPDATE desktop_preferences SET allow_shell=1", [])?;
        assert!(!store.desktop_preferences()?.allow_shell);
        Ok(())
    }

    #[test]
    fn rejects_unrestricted_listeners_and_invalid_settings() {
        for address in ["0.0.0.0", "::", "8.8.8.8", "ff02::1"] {
            assert!(
                DesktopPreferences {
                    address: address.into(),
                    ..DesktopPreferences::default()
                }
                .validated()
                .is_err()
            );
        }
        assert!(
            DesktopPreferences {
                use_self_hosted: true,
                directory: "http://192.168.1.10".into(),
                ..DesktopPreferences::default()
            }
            .validated()
            .is_err()
        );
        let mut settings = DesktopPreferences::default();
        settings.permissions.allowed_capabilities = Capabilities::SHELL;
        assert!(settings.validated().is_err());
    }
}
