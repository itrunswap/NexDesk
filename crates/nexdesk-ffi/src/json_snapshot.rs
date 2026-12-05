//! An owned JSON result. Size probes and copies read the same snapshot.
use std::ptr;

use serde::Serialize;
use zeroize::Zeroizing;

const MAX_SNAPSHOT: usize = 1024 * 1024;

pub struct JsonSnapshot(Zeroizing<Vec<u8>>);

impl JsonSnapshot {
    pub(crate) fn new(value: &impl Serialize) -> *mut Self {
        let Ok(bytes) = serde_json::to_vec(value) else {
            return ptr::null_mut();
        };
        let bytes = Zeroizing::new(bytes);
        let bytes = if bytes.len() > MAX_SNAPSHOT {
            Zeroizing::new(br#"{"error":"limit"}"#.to_vec())
        } else {
            bytes
        };
        Box::into_raw(Box::new(Self(bytes)))
    }
}

/// Returns the byte count for a valid snapshot. Copies only if capacity suffices.
///
/// # Safety
/// The snapshot must be live for the call. A non-null output must be disjoint
/// from the snapshot and writable for at least the provided capacity.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nexdesk_json_read(
    snapshot: *const JsonSnapshot,
    output: *mut u8,
    capacity: usize,
) -> usize {
    crate::ffi_guard(0, || {
        // SAFETY: The caller owns a valid snapshot until after this call.
        let Some(snapshot) = (unsafe { snapshot.as_ref() }) else {
            return 0;
        };
        let size = snapshot.0.len();
        if !output.is_null() && capacity >= size {
            // SAFETY: The caller supplies a disjoint buffer of sufficient size.
            unsafe { ptr::copy_nonoverlapping(snapshot.0.as_ptr(), output, size) };
        }
        size
    })
}

/// # Safety
/// Pass null or uniquely release a live snapshot returned by this ABI.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nexdesk_json_release(snapshot: *mut JsonSnapshot) {
    crate::ffi_guard((), || {
        if !snapshot.is_null() {
            // SAFETY: The allocation was created by JsonSnapshot::new and is uniquely owned.
            drop(unsafe { Box::from_raw(snapshot) });
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn all_reads_copy_the_same_snapshot_even_after_a_short_probe() {
        let snapshot = JsonSnapshot::new(&"x".repeat(80 * 1024));
        let mut small = [17; 8];
        // SAFETY: Both buffers are writable and snapshot is released once below.
        unsafe {
            let count = nexdesk_json_read(snapshot, ptr::null_mut(), 0);
            assert_eq!(count, 80 * 1024 + 2);
            assert_eq!(
                nexdesk_json_read(snapshot, small.as_mut_ptr(), small.len()),
                count
            );
            assert_eq!(small, [17; 8]);
            let mut output = vec![0; count];
            assert_eq!(
                nexdesk_json_read(snapshot, output.as_mut_ptr(), output.len()),
                count
            );
            assert_eq!(output.first(), Some(&b'"'));
            assert_eq!(output.last(), Some(&b'"'));
            nexdesk_json_release(snapshot);
        }
    }
}
