# libwebrtc 0.4.2

Source from the published LiveKit libwebrtc 0.4.2 crate, licensed under Apache 2.0.
NexDesk exposes the existing webrtc-sys video track content hint and receiver
jitter-buffer setter through the Rust wrappers. The native WebRTC binaries and
wire formats are shared with the upstream package. Recheck these accessors when
updating the SDK and remove this copy when upstream exposes them.
