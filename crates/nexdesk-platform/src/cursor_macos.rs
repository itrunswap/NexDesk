use nexdesk_core::CursorKind;

unsafe extern "C" {
    fn nexdesk_system_cursor() -> i32;
}

unsafe extern "C" {
    fn nexdesk_run_agent_loop();
    fn nexdesk_stop_agent_loop();
}
pub fn run_agent_loop() {
    // SAFETY: Called on the process main thread, once, with no borrowed data.
    unsafe { nexdesk_run_agent_loop() }
}
pub fn stop_agent_loop() {
    // SAFETY: Schedules termination on the main run loop without accessing Rust storage.
    unsafe { nexdesk_stop_agent_loop() }
}
pub struct SystemCursor;
impl SystemCursor {
    pub fn open() -> Option<Self> {
        let mut cursor = Self;
        cursor.sample()?;
        Some(cursor)
    }
    pub fn sample(&mut self) -> Option<CursorKind> {
        // SAFETY: no borrowed pointers cross the bridge; AppKit objects stay on the main queue.
        u32::try_from(unsafe { nexdesk_system_cursor() })
            .ok()
            .map(CursorKind::from_wire)
    }
}
