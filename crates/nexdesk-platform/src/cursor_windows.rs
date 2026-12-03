use nexdesk_core::CursorKind;
use windows_sys::Win32::UI::WindowsAndMessaging::*;

pub struct SystemCursor {
    handles: Vec<(usize, CursorKind)>,
}

impl SystemCursor {
    pub fn open() -> Option<Self> {
        use CursorKind::*;
        let shapes = [
            (IDC_ARROW, Arrow),
            (IDC_IBEAM, IBeam),
            (IDC_HAND, Hand),
            (IDC_WAIT, Wait),
            (IDC_APPSTARTING, Wait),
            (IDC_CROSS, Cross),
            (IDC_SIZENS, SizeNS),
            (IDC_SIZEWE, SizeWE),
            (IDC_SIZENWSE, SizeNWSE),
            (IDC_SIZENESW, SizeNESW),
            (IDC_SIZEALL, SizeAll),
            (IDC_NO, No),
        ];
        let handles = shapes
            .into_iter()
            .filter_map(|(resource, kind)| {
                // SAFETY: predefined shared system resources, never freed by the caller.
                let handle = unsafe { LoadCursorW(std::ptr::null_mut(), resource) };
                (!handle.is_null()).then_some((handle as usize, kind))
            })
            .collect();
        let mut cursor = Self { handles };
        cursor.sample()?;
        Some(cursor)
    }

    pub fn sample(&mut self) -> Option<CursorKind> {
        let mut info = CURSORINFO {
            cbSize: size_of::<CURSORINFO>() as u32,
            ..Default::default()
        };
        // SAFETY: the OS writes one correctly sized structure; hCursor is borrowed.
        if unsafe { GetCursorInfo(&mut info) } == 0 {
            return None;
        }
        if info.flags & CURSOR_SHOWING == 0 || info.flags & CURSOR_SUPPRESSED != 0 {
            return Some(CursorKind::Hidden);
        }
        Some(
            self.handles
                .iter()
                .find(|(handle, _)| *handle == info.hCursor as usize)
                .map_or(CursorKind::Arrow, |(_, kind)| *kind),
        )
    }
}
