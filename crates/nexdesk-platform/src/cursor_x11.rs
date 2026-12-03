use nexdesk_core::CursorKind;
use x11rb::{
    connection::Connection,
    protocol::{
        Event,
        xfixes::{ConnectionExt, CursorNotifyMask},
    },
    rust_connection::RustConnection,
};

pub struct SystemCursor {
    connection: RustConnection,
    kind: CursorKind,
    serial: u32,
}

impl SystemCursor {
    pub fn open() -> Option<Self> {
        if std::env::var_os("WAYLAND_DISPLAY").is_some()
            || std::env::var("XDG_SESSION_TYPE").is_ok_and(|t| t == "wayland")
        {
            return None;
        }
        let (connection, screen) = x11rb::connect(None).ok()?;
        let version = connection.xfixes_query_version(4, 0).ok()?.reply().ok()?;
        if version.major_version < 2 {
            return None;
        }
        let root = connection.setup().roots.get(screen)?.root;
        connection
            .xfixes_select_cursor_input(root, CursorNotifyMask::DISPLAY_CURSOR)
            .ok()?
            .check()
            .ok()?;
        let mut cursor = Self {
            connection,
            kind: CursorKind::Arrow,
            serial: 0,
        };
        cursor.refresh()?;
        Some(cursor)
    }

    fn refresh(&mut self) -> Option<()> {
        let image = self
            .connection
            .xfixes_get_cursor_image_and_name()
            .ok()?
            .reply()
            .ok()?;
        self.serial = image.cursor_serial;
        self.kind = if image.cursor_image.iter().all(|pixel| pixel >> 24 == 0) {
            CursorKind::Hidden
        } else {
            named_cursor(&image.name)
        };
        Some(())
    }

    pub fn sample(&mut self) -> Option<CursorKind> {
        let mut serial = self.serial;
        while let Some(event) = self.connection.poll_for_event().ok()? {
            if let Event::XfixesCursorNotify(event) = event {
                serial = event.cursor_serial;
            }
        }
        if serial != self.serial {
            self.refresh()?;
        }
        Some(self.kind)
    }
}

fn named_cursor(name: &[u8]) -> CursorKind {
    use CursorKind::*;
    match name {
        b"xterm" | b"text" | b"vertical-text" => IBeam,
        b"hand1" | b"hand2" | b"pointer" | b"grab" | b"grabbing" => Hand,
        b"watch" | b"wait" | b"progress" | b"left_ptr_watch" => Wait,
        b"cross" | b"crosshair" | b"tcross" => Cross,
        b"ns-resize" | b"row-resize" | b"n-resize" | b"s-resize" | b"sb_v_double_arrow"
        | b"size_ver" => SizeNS,
        b"ew-resize" | b"col-resize" | b"e-resize" | b"w-resize" | b"sb_h_double_arrow"
        | b"size_hor" => SizeWE,
        b"nwse-resize"
        | b"nw-resize"
        | b"se-resize"
        | b"top_left_corner"
        | b"bottom_right_corner"
        | b"size_fdiag" => SizeNWSE,
        b"nesw-resize"
        | b"ne-resize"
        | b"sw-resize"
        | b"top_right_corner"
        | b"bottom_left_corner"
        | b"size_bdiag" => SizeNESW,
        b"fleur" | b"move" | b"all-scroll" | b"size_all" => SizeAll,
        b"no-drop" | b"not-allowed" | b"forbidden" | b"crossed_circle" => No,
        _ => Arrow,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn maps_toolkit_names_and_defaults_unrecognized_themes_to_arrow() {
        use CursorKind::*;
        for (name, expected) in [
            ("left_ptr", Arrow),
            ("xterm", IBeam),
            ("hand2", Hand),
            ("progress", Wait),
            ("crosshair", Cross),
            ("n-resize", SizeNS),
            ("col-resize", SizeWE),
            ("top_left_corner", SizeNWSE),
            ("ne-resize", SizeNESW),
            ("fleur", SizeAll),
            ("not-allowed", No),
            ("custom-theme-cursor", Arrow),
        ] {
            assert_eq!(named_cursor(name.as_bytes()), expected, "{name}");
        }
    }
    #[test]
    #[ignore = "run under a private Xvfb with NEXDESK_X11_CURSOR_FIXTURE set"]
    fn receives_real_named_cursor_events_on_a_private_x_server() {
        use x11rb::protocol::xproto::{
            ChangeWindowAttributesAux, ConnectionExt as _, CreateGCAux, Rectangle,
        };
        assert_eq!(
            std::env::var("NEXDESK_X11_CURSOR_FIXTURE").as_deref(),
            Ok("1")
        );
        let (client, screen) = x11rb::connect(None).expect("private X11 display");
        client
            .xfixes_query_version(4, 0)
            .unwrap()
            .reply()
            .expect("XFixes support");
        client
            .xfixes_get_cursor_image_and_name()
            .unwrap()
            .reply()
            .expect("initial system cursor");
        let mut watcher = SystemCursor::open().expect("native X11 cursor subscription");
        let root = client.setup().roots[screen].root;
        // Draw our own cursor bitmap so the fixture also works on fontless X servers.
        let bitmap = |foreground| {
            let pixmap = client.generate_id().unwrap();
            let gc = client.generate_id().unwrap();
            client
                .create_pixmap(1, pixmap, root, 4, 4)
                .unwrap()
                .check()
                .unwrap();
            client
                .create_gc(gc, pixmap, &CreateGCAux::new().foreground(foreground))
                .unwrap()
                .check()
                .unwrap();
            client
                .poly_fill_rectangle(
                    pixmap,
                    gc,
                    &[Rectangle {
                        x: 0,
                        y: 0,
                        width: 4,
                        height: 4,
                    }],
                )
                .unwrap()
                .check()
                .unwrap();
            pixmap
        };
        let visible = bitmap(1);
        let empty = bitmap(0);
        for (mask, name, expected) in [
            (visible, "text", CursorKind::IBeam),
            (visible, "pointer", CursorKind::Hand),
            (empty, "transparent", CursorKind::Hidden),
        ] {
            let cursor = client.generate_id().unwrap();
            client
                .create_cursor(cursor, visible, mask, 0, 0, 0, 65535, 65535, 65535, 0, 0)
                .unwrap()
                .check()
                .unwrap();
            client
                .xfixes_set_cursor_name(cursor, name.as_bytes())
                .unwrap()
                .check()
                .unwrap();
            client
                .change_window_attributes(root, &ChangeWindowAttributesAux::new().cursor(cursor))
                .unwrap()
                .check()
                .unwrap();
            assert_eq!(watcher.sample(), Some(expected));
            assert_eq!(watcher.sample(), Some(expected));
        }
    }
}
