use nexdesk_core::CursorKind;
use nexdesk_platform::SystemCursor;
use std::{
    sync::{Arc, Weak},
    time::Duration,
};
use tokio::sync::{oneshot, watch};

// All authenticated, opted-in sessions observe the same system cursor. The
// registry owns no receiver, so the OS sampler exits after the last lease drops.
type SharedCursor = watch::Receiver<CursorKind>;
static SAMPLER: tokio::sync::Mutex<Weak<SharedCursor>> = tokio::sync::Mutex::const_new(Weak::new());

fn publish_sample(updates: &watch::Sender<CursorKind>, sample: Option<CursorKind>) {
    if let Some(kind) = sample {
        updates.send_if_modified(|previous| {
            if *previous == kind {
                return false;
            }
            *previous = kind;
            true
        });
    }
}

pub(super) async fn watch() -> Option<Arc<SharedCursor>> {
    let mut shared = SAMPLER.lock().await;
    if let Some(active) = shared.upgrade() {
        return Some(active);
    }
    let (ready, opened) = oneshot::channel();
    let (updates, cursor) = watch::channel(CursorKind::Arrow);
    std::thread::Builder::new()
        .name("nexdesk-system-cursor".into())
        .spawn(move || {
            let Some(mut system) = SystemCursor::open() else {
                return;
            };
            publish_sample(&updates, system.sample());
            if ready.send(()).is_err() {
                return;
            }
            loop {
                std::thread::sleep(Duration::from_millis(32));
                if updates.is_closed() {
                    break;
                }
                publish_sample(&updates, system.sample());
            }
        })
        .ok()?;
    tokio::time::timeout(Duration::from_millis(750), opened)
        .await
        .ok()?
        .ok()?;
    let cursor = Arc::new(cursor);
    *shared = Arc::downgrade(&cursor);
    Some(cursor)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn missing_samples_preserve_the_last_shape_without_sending_an_update() {
        let (updates, mut cursor) = watch::channel(CursorKind::Arrow);
        for (sample, expected, changed) in [
            (None, CursorKind::Arrow, false),
            (Some(CursorKind::Hand), CursorKind::Hand, true),
            (None, CursorKind::Hand, false),
            (Some(CursorKind::Hand), CursorKind::Hand, false),
            (Some(CursorKind::Hidden), CursorKind::Hidden, true),
            (None, CursorKind::Hidden, false),
            (Some(CursorKind::Arrow), CursorKind::Arrow, true),
        ] {
            publish_sample(&updates, sample);
            assert_eq!(cursor.has_changed().unwrap(), changed);
            assert_eq!(*cursor.borrow_and_update(), expected);
        }
    }
}
