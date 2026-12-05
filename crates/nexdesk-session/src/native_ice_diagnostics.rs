use std::{
    io,
    sync::{Arc, Mutex, Once},
};

use nexdesk_transport::NativeDiagnostics;
use webrtc_ice::url::{SchemeType, Url};

static GATHERS: Mutex<Vec<Arc<GatherWarnings>>> = Mutex::new(Vec::new());

struct GatherWarnings {
    servers: Vec<String>,
    last: Mutex<Option<String>>,
    diagnostics: NativeDiagnostics,
}

/// ICE reports an unsuccessful TURN Allocate via `log` and returns zero
/// relay candidates. Correlate by server only when exactly one gather can own
/// the warning. Parallel attempts to the same relay remain process-level.
pub(super) struct GatherMonitor(Arc<GatherWarnings>);

impl GatherMonitor {
    pub(super) fn start(urls: &[Url], diagnostics: &NativeDiagnostics) -> Self {
        let warnings = Arc::new(GatherWarnings {
            servers: urls
                .iter()
                .filter(|url| url.scheme == SchemeType::Turn)
                .map(|url| format!("{}:{}", url.host, url.port))
                .collect(),
            last: Mutex::new(None),
            diagnostics: diagnostics.clone(),
        });
        if let Ok(mut gathers) = GATHERS.lock() {
            gathers.push(warnings.clone());
        }
        Self(warnings)
    }

    pub(super) fn latest(&self) -> Option<String> {
        self.0.last.lock().ok()?.clone()
    }
}

impl Drop for GatherMonitor {
    fn drop(&mut self) {
        if let Ok(mut gathers) = GATHERS.lock() {
            gathers.retain(|attempt| !Arc::ptr_eq(attempt, &self.0));
        }
    }
}

/// Forward ICE and TURN records to NexDesk diagnostics. Applications can
/// install this logger explicitly or forward records from their own logger.
pub struct NativeIceLog;

impl NativeIceLog {
    /// Install only if the process has no logger. Leave an existing logger
    /// and its level filter untouched.
    ///
    /// ```
    /// use nexdesk_session::NativeIceLog;
    ///
    /// static APP_LOG: NativeIceLog = NativeIceLog;
    /// log::set_logger(&APP_LOG).unwrap();
    /// log::set_max_level(log::LevelFilter::Info);
    /// NativeIceLog::install_if_unset();
    /// assert_eq!(log::max_level(), log::LevelFilter::Info);
    /// ```
    pub fn install_if_unset() {
        static INIT: Once = Once::new();
        static LOGGER: NativeIceLog = NativeIceLog;
        INIT.call_once(|| {
            if log::set_logger(&LOGGER).is_ok() {
                log::set_max_level(log::LevelFilter::Warn);
            }
        });
    }
}

impl log::Log for NativeIceLog {
    fn enabled(&self, metadata: &log::Metadata<'_>) -> bool {
        metadata.level() <= log::Level::Warn
            && matches!(
                metadata.target(),
                "webrtc_ice::agent::agent_gather" | "turn::client::relay_conn"
            )
    }

    fn log(&self, record: &log::Record<'_>) {
        if !self.enabled(record.metadata()) {
            return;
        }
        let message = record.args().to_string();
        let Some((code, result)) = gather_warning(&message) else {
            if let Some(error) = message
                .strip_prefix("bind() failed: ")
                .or_else(|| message.strip_prefix("bind() for refresh failed: "))
            {
                NativeDiagnostics::unscoped("turn_channel_bind", safe_display(error));
            } else if let Some((stage, error)) = message.split_once(": ")
                && matches!(
                    stage,
                    "refresh allocation failed" | "refresh permissions failed"
                )
            {
                NativeDiagnostics::unscoped(
                    "turn_refresh",
                    format!("{stage}: {}", safe_display(error)),
                );
            } else if matches!(
                message.as_str(),
                "refresh allocation failed" | "refresh permissions failed"
            ) {
                NativeDiagnostics::unscoped("turn_refresh", message);
            }
            return;
        };
        let Some((server, error)) = result.split_once(' ') else {
            return;
        };
        let detail = safe_display(error.trim());
        let owner = GATHERS.lock().ok().and_then(|gathers| {
            let mut owners = gathers
                .iter()
                .filter(|gather| gather.servers.iter().any(|address| address == server));
            let only = owners.next()?;
            owners.next().is_none().then(|| only.clone())
        });
        if let Some(owner) = owner {
            if let Ok(mut last) = owner.last.lock() {
                *last = Some(detail.clone());
            }
            owner.diagnostics.note(code, detail);
        } else {
            NativeDiagnostics::unscoped(code, detail);
        }
    }

    fn flush(&self) {}
}

fn gather_warning(message: &str) -> Option<(&'static str, &str)> {
    let (_, text) = message.split_once("]: ")?;
    [
        ("turn_allocate", "Failed to allocate on turn.Client "),
        ("turn_client_init", "Failed to build new turn.Client "),
        ("turn_listen", "Failed to listen on turn.Client "),
    ]
    .into_iter()
    .find_map(|(code, prefix)| text.strip_prefix(prefix).map(|error| (code, error)))
}

pub(super) fn agent_error(error: &webrtc_ice::Error) -> String {
    use webrtc_ice::Error;
    match error {
        Error::Io(cause) => io_error(&cause.0),
        Error::Util(cause) => conn_error(cause),
        Error::Other(_) | Error::Turn(_) | Error::Stun(_) | Error::Mdns(_) => {
            safe_display(&error.to_string())
        }
        // The remaining variants use fixed messages or standard parse errors.
        _ => error.to_string(),
    }
}

pub(super) fn conn_error(error: &webrtc_util::Error) -> String {
    match error {
        webrtc_util::Error::Io(cause) => io_error(&cause.0),
        _ => safe_display(&error.to_string()),
    }
}

fn io_error(error: &io::Error) -> String {
    if let Some(code) = error.raw_os_error() {
        return io::Error::from_raw_os_error(code).to_string();
    }
    let display = safe_display(&error.to_string());
    if display == REDACTED {
        return format!("{:?} ({REDACTED})", error.kind());
    }
    display
}

const REDACTED: &str = "unclassified ICE/TURN error; detail redacted";

fn safe_display(error: &str) -> String {
    let error = error.trim_start_matches("io error: ");
    if let Some((_, raw)) = error.rsplit_once(" (os error ")
        && let Some(number) = raw.strip_suffix(')').and_then(|number| number.parse().ok())
    {
        return io::Error::from_raw_os_error(number).to_string();
    }
    if let Some((message, suffix)) = error.split_once(" (error ")
        && matches!(
            message,
            "Allocate error response"
                | "Refresh error response"
                | "CreatePermission error response"
                | "ChannelBind error response"
        )
        && let Some((code, _)) = suffix.split_once(':')
        && let Ok(code @ 300..=699) = code.parse::<u16>()
    {
        let reason = match code {
            401 => "Unauthorized",
            403 => "Forbidden",
            437 => "Allocation Mismatch",
            438 => "Stale Nonce",
            441 => "Wrong Credentials",
            443 => "Peer Address Family Mismatch",
            486 => "Allocation Quota Reached",
            508 => "Insufficient Capacity",
            _ => "server rejected request",
        };
        // The reason phrase after the code is server-controlled.
        return format!("{message} ({code} {reason})");
    }
    if matches!(
        error,
        "Conn is closed"
            | "buffer: closed"
            | "buffer: short"
            | "buffer: timeout"
            | "use of closed network connection"
            | "already closed"
            | "unexpected EOF"
            | "transaction closed"
            | "all retransmissions failed"
            | "unexpected response type"
            | "turn: max retries exceeded"
            | "turn: failed to retransmit transaction"
            | "turn: already listening"
            | "CreatePermission exhausted stale nonce retries"
            | "ChannelBind exhausted stale nonce retries"
            | "no candidate pairs available"
            | "the agent is closed"
            | "network is unreachable"
            | "permission denied"
            | "ErrIceWriteStunMessage"
            | "Attribute not found"
            | "attribute not found"
            | "failed to parse address"
            | "Allocate error response"
    ) {
        return error.to_owned();
    }
    REDACTED.into()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn retains_turn_codes_without_the_servers_text_or_addresses() {
        let (_, warning) = gather_warning(
            "[controlled]: Failed to allocate on turn.Client 192.0.2.50:3478 Allocate error response (error 486: password=relay-secret)",
        ).unwrap();
        let (_, error) = warning.split_once(' ').unwrap();
        assert_eq!(
            safe_display(error),
            "Allocate error response (486 Allocation Quota Reached)"
        );
        assert_eq!(
            safe_display("Allocate error response (error 437: Allocation Quota Reached)"),
            "Allocate error response (437 Allocation Mismatch)"
        );
        assert_eq!(safe_display("io error: buffer: closed"), "buffer: closed");
        assert_eq!(
            safe_display("bad credentials from turn://a:secret@host"),
            REDACTED
        );
    }
}
