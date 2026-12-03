use nexdesk_session::pairing::{ConnectionSecret, CredentialKind, HostPairing};
use rusqlite::{OptionalExtension, params};
use serde::{Deserialize, Serialize};

use super::{Store, StoreError, delete_secret, entry, read_secret};

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PasswordMode {
    #[default]
    TempOnly,
    SecurityOnly,
    TempAndSecurity,
}

impl PasswordMode {
    const fn name(self) -> &'static str {
        match self {
            Self::TempOnly => "temp_only",
            Self::SecurityOnly => "security_only",
            Self::TempAndSecurity => "temp_and_security",
        }
    }

    fn parse(name: &str) -> Result<Self, StoreError> {
        match name {
            "temp_only" => Ok(Self::TempOnly),
            "security_only" => Ok(Self::SecurityOnly),
            "temp_and_security" => Ok(Self::TempAndSecurity),
            _ => Err(StoreError::Invalid),
        }
    }

    pub const fn allows(self, kind: CredentialKind) -> bool {
        match kind {
            CredentialKind::Temporary => !matches!(self, Self::SecurityOnly),
            CredentialKind::Security => !matches!(self, Self::TempOnly),
        }
    }
}

#[derive(Default)]
pub struct HostAuthentication {
    pub mode: PasswordMode,
    pub security: Option<HostPairing>,
}

impl Store {
    pub fn host_authentication(
        &self,
        directory: bool,
        temporary: &HostPairing,
    ) -> Result<HostAuthentication, StoreError> {
        let _lock = self.lock_credentials()?;
        let (mode, slot) = self.authentication_metadata(directory)?;
        let security = read_record(directory, slot.as_deref(), temporary)?;
        // Keep the configured policy when an OS entry was removed. The
        // receiver rejects that credential and the operator can enroll it again.
        Ok(HostAuthentication { mode, security })
    }

    /// Commit metadata only after the corresponding OS credential is available.
    pub fn save_host_authentication(
        &self,
        directory: bool,
        temporary: &HostPairing,
        mode: PasswordMode,
        password: Option<&ConnectionSecret>,
    ) -> Result<HostAuthentication, StoreError> {
        let _lock = self.lock_credentials()?;
        let (_, previous) = self.authentication_metadata(directory)?;
        let (security, staged) = if let Some(password) = password {
            let security = temporary.enroll_security(password)?;
            let encoded = security.export_security()?;
            let slot: String =
                self.db
                    .query_row("SELECT lower(hex(randomblob(16)))", [], |row| row.get(0))?;
            entry(&account(directory, &slot))?.set_secret(&encoded)?;
            (Some(security), Some(slot))
        } else {
            (
                read_record(directory, previous.as_deref(), temporary)?,
                None,
            )
        };
        if mode.allows(CredentialKind::Security) && security.is_none() {
            return Err(StoreError::Invalid);
        }
        let slot = staged.as_ref().or(previous.as_ref());
        let saved = self.db.execute(
            "INSERT INTO host_authentication (directory, mode, slot) VALUES (?1, ?2, ?3)
             ON CONFLICT(directory) DO UPDATE SET mode=excluded.mode, slot=excluded.slot",
            params![directory, mode.name(), slot],
        );
        if saved.is_err() {
            if let Some(staged) = staged {
                let _ = delete_secret(&account(directory, &staged));
            }
        } else if let (Some(_), Some(previous)) = (staged, previous) {
            let _ = delete_secret(&account(directory, &previous));
        }
        saved?;
        Ok(HostAuthentication { mode, security })
    }

    fn authentication_metadata(
        &self,
        directory: bool,
    ) -> Result<(PasswordMode, Option<String>), StoreError> {
        let row: Option<(String, Option<String>)> = self
            .db
            .query_row(
                "SELECT mode, slot FROM host_authentication WHERE directory=?1",
                [directory],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()?;
        let Some((mode, slot)) = row else {
            return Ok((PasswordMode::TempOnly, None));
        };
        if slot.as_ref().is_some_and(|value| {
            value.len() != 32 || !value.bytes().all(|byte| byte.is_ascii_hexdigit())
        }) {
            return Err(StoreError::Invalid);
        }
        Ok((PasswordMode::parse(&mode)?, slot))
    }
}

fn read_record(
    directory: bool,
    slot: Option<&str>,
    temporary: &HostPairing,
) -> Result<Option<HostPairing>, StoreError> {
    let Some(slot) = slot else { return Ok(None) };
    read_secret(&account(directory, slot))?
        .map(|secret| {
            temporary
                .restore_security(&secret)
                .map_err(StoreError::from)
        })
        .transpose()
}

fn account(directory: bool, slot: &str) -> String {
    let scope = if directory { "id" } else { "lan" };
    format!("host-security:{scope}:{slot}")
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use nexdesk_session::pairing::AccessCode;

    use super::*;

    #[test]
    fn password_modes_match_the_negotiated_credential() {
        for (mode, temporary, security) in [
            (PasswordMode::TempOnly, true, false),
            (PasswordMode::SecurityOnly, false, true),
            (PasswordMode::TempAndSecurity, true, true),
        ] {
            assert_eq!(mode.allows(CredentialKind::Temporary), temporary);
            assert_eq!(mode.allows(CredentialKind::Security), security);
        }
    }

    #[test]
    fn a_missing_security_record_fails_closed_for_its_own_scope() -> Result<(), StoreError> {
        let store = Store::open_at(Path::new(":memory:"))?;
        let temporary = HostPairing::enroll(&AccessCode::parse(b"Z5Ta9p")?)?;
        store.db.execute(
            "INSERT INTO host_authentication VALUES (1, 'security_only', NULL)",
            [],
        )?;
        let id_policy = store.host_authentication(true, &temporary)?;
        assert!(!id_policy.mode.allows(CredentialKind::Temporary));
        assert!(id_policy.security.is_none());
        assert_eq!(
            store.host_authentication(false, &temporary)?.mode,
            PasswordMode::TempOnly
        );
        assert!(matches!(
            store.save_host_authentication(false, &temporary, PasswordMode::TempAndSecurity, None),
            Err(StoreError::Invalid)
        ));
        Ok(())
    }
}
