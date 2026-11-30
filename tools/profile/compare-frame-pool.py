from pathlib import Path
path=Path("crates/nexdesk-media/src/mac_pixels.rs")
src=path.read_text()
anchor="        let image = frame\n"
assert src.count(anchor)==1
src=src.replace(anchor,"""        // This experiment scopes Objective-C autoreleases synchronously on the decoding worker.
        let _scope = QaFramePool::new();
"""+anchor)
src+="""
#[link(name="objc")]
unsafe extern "C" {
    fn objc_autoreleasePoolPush() -> *mut c_void;
    fn objc_autoreleasePoolPop(token: *mut c_void);
}
struct QaFramePool(Option<*mut c_void>);
impl QaFramePool {
    fn new() -> Self {
        static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
        let enabled=*ON.get_or_init(|| std::env::var_os("NEXDESK_QA_FRAME_POOL").is_some());
        Self(enabled.then(|| unsafe {objc_autoreleasePoolPush()}))
    }
}
impl Drop for QaFramePool {
    fn drop(&mut self) {
        if let Some(token)=self.0 { unsafe{objc_autoreleasePoolPop(token)} }
    }
}
"""
path.write_text(src)
