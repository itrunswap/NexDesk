//! Local diagnostics for an ICE/NMP attempt. Only allowlisted error text and
//! locally generated fields are passed to the sink.

use std::{
    fs::{self, OpenOptions},
    io::{self, Write},
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex, OnceLock,
        atomic::{AtomicU64, Ordering},
        mpsc::{SyncSender, sync_channel},
    },
    thread,
    time::{SystemTime, UNIX_EPOCH},
};

const LOG_LIMIT: u64 = 256 * 1024;
static NEXT_ATTEMPT: AtomicU64 = AtomicU64::new(1);
static LOG: OnceLock<Option<SyncSender<String>>> = OnceLock::new();

#[derive(Clone, Debug, Eq, PartialEq, serde::Serialize)]
pub struct NativeDiagnostic {
    pub code: &'static str,
    pub detail: String,
}

#[derive(Clone)]
pub struct NativeDiagnostics {
    attempt: u64,
    latest: Arc<Mutex<Option<NativeDiagnostic>>>,
}

impl Default for NativeDiagnostics {
    fn default() -> Self {
        Self {
            attempt: NEXT_ATTEMPT.fetch_add(1, Ordering::Relaxed),
            latest: Arc::default(),
        }
    }
}

impl NativeDiagnostics {
    pub fn latest(&self) -> Option<NativeDiagnostic> {
        self.latest.lock().ok()?.clone()
    }

    /// Record a reason for this attempt. The detail must already be redacted.
    pub fn fail(&self, code: &'static str, detail: impl AsRef<str>) {
        self.record(code, detail.as_ref(), true);
    }

    /// Log a secondary cause and surface it only if no more specific cause is known.
    pub fn fail_if_empty(&self, code: &'static str, detail: impl AsRef<str>) {
        self.record(code, detail.as_ref(), false);
    }

    fn record(&self, code: &'static str, detail: &str, replace: bool) {
        if let Ok(mut latest) = self.latest.lock()
            && (replace || latest.is_none())
        {
            *latest = Some(NativeDiagnostic {
                code,
                detail: detail.to_owned(),
            });
        }
        self.note(code, detail);
    }

    /// Log redacted context without overwriting the last failure.
    pub fn note(&self, code: &'static str, detail: impl AsRef<str>) {
        log_event(self.attempt, code, detail.as_ref());
    }

    /// A dependency warning that cannot be attributed to a single attempt.
    pub fn unscoped(code: &'static str, detail: impl AsRef<str>) {
        log_event(0, code, detail.as_ref());
    }
}

fn log_event(attempt: u64, code: &str, detail: &str) {
    let Some(queue) = LOG.get_or_init(|| {
        let directory = log_directory()?;
        let (queue, entries) = sync_channel::<String>(128);
        thread::Builder::new()
            .name("nexdesk-native-log".into())
            .spawn(move || {
                while let Ok(line) = entries.recv() {
                    let _ = write_log(&directory, line.as_bytes(), LOG_LIMIT);
                }
            })
            .ok()?;
        Some(queue)
    }) else {
        return;
    };
    let millis = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis();
    let pid = std::process::id();
    let detail: String = detail
        .chars()
        .filter(|ch| !ch.is_control())
        .take(256)
        .collect();
    let _ = queue.try_send(format!(
        "{millis} pid={pid} attempt={attempt} {code} {detail}\n"
    ));
}

fn log_directory() -> Option<PathBuf> {
    if let Some(dir) = std::env::var_os("NEXDESK_DATA_DIR").map(PathBuf::from) {
        return dir.is_absolute().then_some(dir);
    }
    if cfg!(windows) {
        return Some(PathBuf::from(std::env::var_os("LOCALAPPDATA")?).join("NexDesk"));
    }
    if cfg!(target_os = "macos") {
        return Some(PathBuf::from(std::env::var_os("HOME")?).join("Library/Logs/NexDesk"));
    }
    let state = std::env::var_os("XDG_STATE_HOME")
        .map(PathBuf::from)
        .filter(|dir| dir.is_absolute())
        .or_else(|| Some(PathBuf::from(std::env::var_os("HOME")?).join(".local/state")))?;
    Some(state.join("nexdesk"))
}

fn write_log(directory: &Path, line: &[u8], limit: u64) -> io::Result<()> {
    fs::create_dir_all(directory)?;
    let lock = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(directory.join("native-transport.lock"))?;
    // Agent and desktop Flutter/FFI are separate processes sharing the log.
    lock.lock()?;
    let current = directory.join("native-transport.log");
    let previous = directory.join("native-transport.log.1");
    let length = fs::metadata(&current).map_or(0, |info| info.len());
    if length + line.len() as u64 > limit {
        match fs::remove_file(&previous) {
            Ok(()) => {}
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => return Err(error),
        }
        fs::rename(&current, &previous)?;
    }
    OpenOptions::new()
        .create(true)
        .append(true)
        .open(current)?
        .write_all(line)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rotates_the_log_before_it_exceeds_the_limit() {
        let dir = tempfile::tempdir().unwrap();
        write_log(dir.path(), b"first\n", 12).unwrap();
        write_log(dir.path(), b"second\n", 12).unwrap();
        assert_eq!(
            fs::read(dir.path().join("native-transport.log")).unwrap(),
            b"second\n"
        );
        assert_eq!(
            fs::read(dir.path().join("native-transport.log.1")).unwrap(),
            b"first\n"
        );
        write_log(dir.path(), b"third\n", 12).unwrap();
        assert_eq!(
            fs::read(dir.path().join("native-transport.log.1")).unwrap(),
            b"second\n"
        );
    }

    #[test]
    fn a_generic_close_does_not_replace_a_specific_failure() {
        let diagnostics = NativeDiagnostics::default();
        diagnostics.fail("ice_receive", "buffer: closed");
        diagnostics
            .clone()
            .fail_if_empty("actor_closed", "datagram path closed");
        assert_eq!(diagnostics.latest().unwrap().code, "ice_receive");
    }
}
