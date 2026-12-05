use std::{
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

use nexdesk_platform::{DisplayMode, Monitor};
use nexdesk_session::collaboration::{Problem, Reply};

const CONFIRM: Duration = Duration::from_secs(15);

struct Change {
    display: Monitor,
    initial: DisplayMode,
    applied: DisplayMode,
    preview: Option<Preview>,
}

struct Preview {
    token: u64,
    deadline: Instant,
    previous: DisplayMode,
}

#[derive(Default)]
pub(crate) struct Resolution {
    change: Option<Change>,
    next: u64,
}

impl Resolution {
    pub fn modes(display: Monitor) -> Result<Reply, Problem> {
        let current = display.current().map_err(|_| Problem::Unavailable)?;
        let mut choices = display.modes().map_err(|_| Problem::Unavailable)?;
        choices.truncate(128);
        Ok(Reply::Modes {
            display: display.key().to_owned(),
            current,
            choices,
        })
    }

    pub fn apply(&mut self, display: Monitor, mode: DisplayMode) -> Result<Reply, Problem> {
        if !mode.valid() {
            return Err(Problem::Invalid);
        }
        self.tick();
        if self
            .change
            .as_ref()
            .is_some_and(|change| change.display.key() != display.key())
        {
            self.restore();
        }
        if self
            .change
            .as_ref()
            .is_some_and(|change| change.preview.is_some())
        {
            return Err(Problem::Busy);
        }
        let before = display.current().map_err(|_| Problem::Unavailable)?;
        if self
            .change
            .as_ref()
            .is_some_and(|change| change.applied != before)
        {
            self.change = None;
        }
        let initial = self.change.as_ref().map_or(before, |change| change.initial);
        let actual = match display.apply(mode) {
            Ok(readback) => readback,
            Err(_) => {
                if before != mode && display.current().ok() == Some(mode) {
                    let _ = display.apply(before);
                }
                return Err(Problem::Unavailable);
            }
        };
        if actual != mode {
            let _ = display.apply(before);
            return Err(Problem::Changed);
        }
        self.next = self.next.wrapping_add(1).max(1);
        let reply = Reply::Preview {
            token: self.next,
            display: display.key().to_owned(),
            mode: actual,
            expires_ms: CONFIRM.as_millis() as u32,
        };
        self.change = Some(Change {
            display,
            initial,
            applied: actual,
            preview: Some(Preview {
                token: self.next,
                deadline: Instant::now() + CONFIRM,
                previous: before,
            }),
        });
        Ok(reply)
    }

    pub fn confirm(&mut self, token: u64) -> Result<Reply, Problem> {
        self.tick();
        let active = self
            .change
            .as_mut()
            .filter(|change| {
                change
                    .preview
                    .as_ref()
                    .is_some_and(|preview| preview.token == token)
            })
            .ok_or(Problem::Expired)?;
        if active.display.current().ok() != Some(active.applied) {
            return Err(Problem::Changed);
        }
        active.preview = None;
        Ok(Reply::Confirmed {
            display: active.display.key().to_owned(),
            mode: active.applied,
        })
    }

    pub fn pending(&self, token: u64) -> Option<DisplayMode> {
        let active = self.change.as_ref()?;
        let preview = active.preview.as_ref()?;
        (preview.token == token && Instant::now() < preview.deadline).then_some(active.applied)
    }

    pub fn rollback(&mut self, token: u64) -> Result<Reply, Problem> {
        let active = self.change.as_mut().ok_or(Problem::Expired)?;
        let preview = active
            .preview
            .as_ref()
            .filter(|preview| preview.token == token)
            .ok_or(Problem::Expired)?;
        if active.display.current().ok() != Some(active.applied) {
            self.change = None;
            return Err(Problem::Changed);
        }
        let current = active
            .display
            .apply(preview.previous)
            .map_err(|_| Problem::Unavailable)?;
        active.applied = current;
        active.preview = None;
        Ok(Reply::Restored { current })
    }

    pub fn tick(&mut self) -> bool {
        if let Some(token) = self
            .change
            .as_ref()
            .and_then(|change| change.preview.as_ref())
            .filter(|pending| pending.deadline <= Instant::now())
            .map(|pending| pending.token)
        {
            if self.rollback(token).is_ok() {
                return true;
            }
            self.restore();
            return true;
        }
        false
    }

    pub fn restore(&mut self) {
        if let Some(active) = self.change.take()
            && active.applied != active.initial
            && active.display.current().ok() == Some(active.applied)
        {
            let _ = active.display.apply(active.initial);
        }
    }
}

impl Drop for Resolution {
    fn drop(&mut self) {
        self.restore();
    }
}

/// Access display drivers on the blocking pool and serialize mode changes.
#[derive(Default)]
pub(crate) struct ResolutionWorker(Arc<Mutex<Resolution>>);

impl ResolutionWorker {
    pub async fn run<T: Send + 'static>(
        &self,
        call: impl FnOnce(&mut Resolution) -> T + Send + 'static,
    ) -> Result<T, Problem> {
        let state = self.0.clone();
        tokio::task::spawn_blocking(move || {
            let mut resolution = state.lock().map_err(|_| Problem::Unavailable)?;
            Ok(call(&mut resolution))
        })
        .await
        .map_err(|_| Problem::Unavailable)?
    }

    pub fn expired(&self) -> bool {
        self.0.try_lock().is_ok_and(|state| {
            state
                .change
                .as_ref()
                .and_then(|change| change.preview.as_ref())
                .is_some_and(|preview| preview.deadline <= Instant::now())
        })
    }

    pub async fn restore(&self) {
        let _ = self.run(Resolution::restore).await;
    }
}

impl Drop for ResolutionWorker {
    fn drop(&mut self) {
        if self.0.try_lock().is_ok_and(|state| state.change.is_none()) {
            return;
        }
        let state = self.0.clone();
        let restore = move || {
            if let Ok(mut resolution) = state.lock() {
                resolution.restore();
            }
        };
        if let Ok(runtime) = tokio::runtime::Handle::try_current() {
            runtime.spawn_blocking(restore);
        } else {
            restore();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn drops_outside_the_runtime_when_the_state_lock_is_poisoned() {
        let worker = ResolutionWorker::default();
        let state = worker.0.clone();
        assert!(
            std::thread::spawn(move || {
                let _guard = state.lock().unwrap();
                panic!("simulate a failed mode change");
            })
            .join()
            .is_err()
        );
        drop(worker);
    }
}
