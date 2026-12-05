//! Opt-in Win32 fixture. Its window must own foreground focus before any input is sent.
#![cfg(target_os = "windows")]

use std::{
    ptr::null_mut,
    sync::atomic::{AtomicU32, Ordering::Relaxed},
    thread,
    time::{Duration, Instant},
};

use nexdesk_platform::{Input, InputLease, NativeInput};
use windows_sys::Win32::{
    Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, WPARAM},
    Graphics::Gdi::ClientToScreen,
    System::LibraryLoader::GetModuleHandleW,
    UI::WindowsAndMessaging::{
        CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, GetClientRect,
        GetCursorPos, GetForegroundWindow, IsWindow, MSG, PM_REMOVE, PeekMessageW, RegisterClassW,
        SW_SHOWNORMAL, SetCursorPos, SetForegroundWindow, ShowWindow, TranslateMessage, WM_KEYDOWN,
        WM_KEYUP, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MOUSEWHEEL, WNDCLASSW, WS_EX_TOPMOST,
        WS_OVERLAPPEDWINDOW, WindowFromPoint,
    },
};

static EVENTS: AtomicU32 = AtomicU32::new(0);
const KEY_DOWN: u32 = 1;
const KEY_UP: u32 = 2;
const BUTTON_DOWN: u32 = 4;
const BUTTON_UP: u32 = 8;
const WHEEL: u32 = 16;

unsafe extern "system" fn fixture_window(
    window: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    let bit = match message {
        WM_KEYDOWN if wparam == 0x41 => KEY_DOWN,
        WM_KEYUP if wparam == 0x41 => KEY_UP,
        WM_LBUTTONDOWN => BUTTON_DOWN,
        WM_LBUTTONUP => BUTTON_UP,
        WM_MOUSEWHEEL => WHEEL,
        _ => 0,
    };
    EVENTS.fetch_or(bit, Relaxed);
    // SAFETY: Windows supplies an owned message for the registered window.
    unsafe { DefWindowProcW(window, message, wparam, lparam) }
}

struct Window(HWND);

impl Drop for Window {
    fn drop(&mut self) {
        // SAFETY: The fixture owns this top-level window on the current thread.
        unsafe { DestroyWindow(self.0) };
    }
}

fn poll_messages(until: Instant, predicate: impl Fn() -> bool) -> bool {
    while Instant::now() < until {
        let mut message = MSG::default();
        // SAFETY: Only the current fixture thread's queue is pumped.
        unsafe {
            while PeekMessageW(&mut message, null_mut(), 0, 0, PM_REMOVE) != 0 {
                TranslateMessage(&message);
                DispatchMessageW(&message);
            }
        }
        if predicate() {
            return true;
        }
        thread::sleep(Duration::from_millis(8));
    }
    false
}

#[test]
#[ignore = "requires an interactive Windows desktop for the owned fixture window"]
fn sends_and_releases_input_in_the_owned_fixture() -> Result<(), Box<dyn std::error::Error>> {
    nexdesk_platform::initialize();
    EVENTS.store(0, Relaxed);
    let title: Vec<_> = "NexDesk M2 Input Fixture\0".encode_utf16().collect();
    let previous;
    let original;
    let window;
    // SAFETY: Class strings and callback stay alive until the owned window is destroyed.
    unsafe {
        previous = GetForegroundWindow();
        let mut cursor = POINT::default();
        original = (GetCursorPos(&mut cursor) != 0).then_some(cursor);
        let window_class = WNDCLASSW {
            lpfnWndProc: Some(fixture_window),
            hInstance: GetModuleHandleW(null_mut()),
            lpszClassName: title.as_ptr(),
            ..WNDCLASSW::default()
        };
        assert_ne!(RegisterClassW(&window_class), 0);
        let handle = CreateWindowExW(
            WS_EX_TOPMOST,
            title.as_ptr(),
            title.as_ptr(),
            WS_OVERLAPPEDWINDOW,
            96,
            96,
            520,
            320,
            null_mut(),
            null_mut(),
            window_class.hInstance,
            null_mut(),
        );
        assert!(!handle.is_null());
        window = Window(handle);
        ShowWindow(window.0, SW_SHOWNORMAL);
        SetForegroundWindow(window.0);
    }
    let foreground = || {
        // SAFETY: Read-only window handle; it is compared to our owned fixture.
        unsafe { GetForegroundWindow() == window.0 }
    };
    assert!(
        poll_messages(Instant::now() + Duration::from_secs(2), foreground),
        "fixture did not gain foreground focus"
    );
    let center;
    // SAFETY: All coordinates are calculated for the owned, visible fixture.
    unsafe {
        let mut rectangle = RECT::default();
        assert_ne!(GetClientRect(window.0, &mut rectangle), 0);
        let mut point = POINT {
            x: rectangle.right / 2,
            y: rectangle.bottom / 2,
        };
        assert_ne!(ClientToScreen(window.0, &mut point), 0);
        assert_eq!(WindowFromPoint(point), window.0);
        center = point;
    }
    let mut lease = InputLease::new(NativeInput::open()?);
    for event in [
        Input::Move {
            x: center.x,
            y: center.y,
        },
        Input::Key {
            usage: 0x0007_0004,
            down: true,
        },
        Input::Button {
            button: 1,
            down: true,
        },
        Input::Wheel {
            horizontal: 0,
            vertical: 120,
        },
    ] {
        assert!(foreground(), "fixture lost foreground focus");
        lease.send(event)?;
    }
    lease.release();
    let expected = KEY_DOWN | KEY_UP | BUTTON_DOWN | BUTTON_UP | WHEEL;
    let confirmed = poll_messages(Instant::now() + Duration::from_secs(2), || {
        EVENTS.load(Relaxed) == expected
    });
    // SAFETY: Restore the cursor and previous window only while the fixture owns foreground.
    if foreground() {
        unsafe {
            if let Some(cursor) = original {
                SetCursorPos(cursor.x, cursor.y);
            }
            if !previous.is_null() && IsWindow(previous) != 0 {
                SetForegroundWindow(previous);
            }
        }
    }
    assert!(confirmed, "fixture received {:05b}", EVENTS.load(Relaxed));
    Ok(())
}
