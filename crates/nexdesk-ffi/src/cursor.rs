//! Dart native ports accept messages from any thread and safely reject closed ports.
use nexdesk_core::CursorKind;
use std::ffi::c_void;

pub(crate) type Post = extern "C" fn(i64, *mut c_void) -> bool;

// Dart Native API v2 Dart_CObject_kInt32. The union has pointer/64-bit
// alignment; reserve its entire storage (including external-typed-data fields).
#[repr(C)]
union DartValue {
    integer: i32,
    storage: [u64; 5],
}
#[repr(C)]
struct DartInteger {
    tag: i32,
    value: DartValue,
}

pub(crate) fn post_integer(port: i64, send: Post, value: i32) -> bool {
    let mut object = DartInteger {
        tag: 2,
        value: DartValue { storage: [0; 5] },
    };
    object.value.integer = value;
    send(port, (&raw mut object).cast())
}

#[derive(Default)]
pub(crate) struct CursorPorts {
    kind: CursorKind,
    ports: Vec<(i64, Post)>,
}

impl CursorPorts {
    pub(crate) fn update(&mut self, wire: Option<u32>) {
        let kind = CursorKind::from_wire(wire.unwrap_or_default());
        if kind != self.kind {
            self.kind = kind;
            self.ports
                .retain(|&(port, send)| post_integer(port, send, kind as i32));
        }
    }
    fn subscribe(&mut self, port: i64, send: Option<Post>) -> bool {
        self.ports.retain(|&(p, _)| p != port);
        if let Some(send) = send {
            if self.ports.len() >= 8 || !post_integer(port, send, self.kind as i32) {
                return false;
            }
            self.ports.push((port, send));
        }
        true
    }
}

/// # Safety
/// A non-null callback must be the process-lifetime Dart_PostCObject VM entry.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nexdesk_m2_cursor_port(
    viewer: u64,
    port: i64,
    send: Option<Post>,
) -> bool {
    crate::ffi_guard(false, || {
        let Some(viewer) = crate::preview::lookup(viewer) else {
            return false;
        };
        let Some(context) = &viewer.desktop else {
            return false;
        };
        port > 0
            && context
                .cursor
                .lock()
                .is_ok_and(|mut cursor| cursor.subscribe(port, send))
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;

    thread_local! {
        static EVENTS: RefCell<Vec<(i64, i32)>> = const { RefCell::new(Vec::new()) };
    }

    extern "C" fn record(port: i64, raw: *mut c_void) -> bool {
        // SAFETY: the test invokes this callback only from CursorPorts::post.
        let item = unsafe { &*raw.cast::<DartInteger>() };
        if item.tag != 2 {
            return false;
        }
        // SAFETY: tag 2 selects the initialized int32 member of Dart_CObject.
        let value = unsafe { item.value.integer };
        EVENTS.with_borrow_mut(|events| events.push((port, value)));
        true
    }

    #[test]
    fn new_listeners_get_latest_shape_and_cancel_stops_notifications() {
        let mut cursor = CursorPorts::default();
        EVENTS.with_borrow_mut(Vec::clear);
        assert!(cursor.subscribe(3, Some(record)));
        cursor.update(Some(2));
        cursor.update(Some(2));
        assert!(cursor.subscribe(4, Some(record)));
        assert!(cursor.subscribe(3, None));
        cursor.update(Some(11));
        cursor.update(None);
        cursor.update(Some(u32::MAX));
        EVENTS.with_borrow(|events| assert_eq!(events, &[(3, 0), (3, 2), (4, 2), (4, 11), (4, 0)]));
    }
}
