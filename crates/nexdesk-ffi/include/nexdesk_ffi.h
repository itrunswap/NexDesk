#ifndef NEXDESK_FFI_H
#define NEXDESK_FFI_H

#include <stddef.h>
#include <stdbool.h>
#include <stdint.h>
#if defined(__APPLE__)
#include <TargetConditionals.h>
#endif

#ifdef __cplusplus
extern "C" {
#endif

enum NexDeskValidationStatus {
    NEXDESK_VALID = 0,
    NEXDESK_INVALID_DEVICE_ID = 1,
    NEXDESK_INVALID_LAN_ADDRESS = 2,
    NEXDESK_INVALID_LAN_PORT = 3,
    NEXDESK_INVALID_TEXT = 4
};

uint32_t nexdesk_abi_version(void);
uint16_t nexdesk_default_lan_port(void);

/* Text is UTF-8, at most 128 bytes, and need not be NUL-terminated.
 * A null pointer is valid with a zero length. Buffers remain owned by the caller.
 */
int32_t nexdesk_validate_device_id(const uint8_t *id, size_t id_len);
int32_t nexdesk_validate_lan_endpoint(const uint8_t *address,
                                    size_t address_len, const uint8_t *port,
                                    size_t port_len);

enum NexDeskPreviewStatus {
    NEXDESK_PREVIEW_CONNECTING = 1,
    NEXDESK_PREVIEW_STREAMING = 2,
    NEXDESK_PREVIEW_STOPPED = 3,
    NEXDESK_PREVIEW_REJECTED = 4,
    NEXDESK_PREVIEW_HOST_CHANGED = 5,
    NEXDESK_PREVIEW_UNREACHABLE = 6,
    NEXDESK_PREVIEW_MEDIA_FAILED = 7,
    NEXDESK_PREVIEW_BUSY = 8
};

struct NexDeskPreviewFrame {
    const uint8_t *pixels;
    uint32_t width;
    uint32_t height;
};

uint64_t nexdesk_m1_connect(const uint8_t *address, size_t address_len,
                           uint16_t port, const uint8_t *code, size_t code_len,
                           const uint8_t *identity, size_t identity_len);
uint32_t nexdesk_m1_status(uint64_t id);
void nexdesk_m1_disconnect(uint64_t id);
/* Alias of disconnect. Both wait for in-flight frame notifications. */
void nexdesk_m1_stop(uint64_t id);
typedef void (*NexDeskFrameCallback)(uint64_t viewer, void *user_data);
/* Optional since Phase 1. Called on a producer thread, without a frame lock.
 * Post a wakeup; never synchronously unregister, replace or stop this viewer
 * from the callback. NULL unregisters. After replacement, unregister or stop
 * returns, the previous context can be freed. Queued UI work must independently
 * validate its attachment. Check the current sequence once after registration. */
void nexdesk_m1_set_frame_callback(uint64_t viewer, NexDeskFrameCallback callback, void *user_data);
uint64_t nexdesk_m1_frame_sequence(uint64_t id);
bool nexdesk_m1_set_sharpness(uint64_t id, uint16_t percent);
uint64_t nexdesk_m1_frame_size(uint64_t id);
uint64_t nexdesk_m1_presented_frames(uint64_t id);
uint64_t nexdesk_m1_texture_wait_us(uint64_t id);
const void *nexdesk_m1_acquire_frame(uint64_t id,
                                     struct NexDeskPreviewFrame *output);
#ifdef _WIN32
enum NexDeskVideoColorSpace {
  NEXDESK_VIDEO_BT601_STUDIO = 0,
  NEXDESK_VIDEO_BT709_FULL = 1,
};
// Windows raster input. Per-plane pointers are immutable until release_frame.
// Layout: RGBA=0, NV12=1, I420=2, I444=3, I422=4.
struct NexDeskRenderFrame {
  const uint8_t *planes[3];
  uint32_t strides[3], width, height, layout, sharpness;
  uint64_t sequence;
};
const void *nexdesk_m1_acquire_render_frame(uint64_t id, struct NexDeskRenderFrame *output);
// Optional color-aware entry point. On success color_space receives the NV12/planar matrix.
const void *nexdesk_m1_acquire_render_frame_v2(uint64_t id, struct NexDeskRenderFrame *output,
                                              uint32_t *color_space);
// Optional Windows native renderer ABI. The opaque ID3D11Texture2D and its
// NV12 array slice are read-only. Keep the returned lease through GPU completion.
// x, y, width and height describe the visible rectangle in the coded texture.
struct NexDeskD3D11RenderFrame {
  void *texture;
  uint32_t subresource, x, y, width, height, sharpness;
  uint64_t sequence;
};
const void *nexdesk_m1_acquire_d3d11_render_frame(uint64_t id, struct NexDeskD3D11RenderFrame *output);
const void *nexdesk_m1_acquire_d3d11_render_frame_v2(uint64_t id, struct NexDeskD3D11RenderFrame *output,
                                                    uint32_t *color_space);
// Native BT.709 full-range Y, U and V textures. Hold the frame lease through the draw fence.
struct NexDeskD3D11PlanarFrame {
  void *planes[3];
  uint32_t width, height, sharpness;
  uint64_t sequence;
};
const void *nexdesk_m1_acquire_d3d11_planar_frame(uint64_t id, struct NexDeskD3D11PlanarFrame *output);
void nexdesk_m1_report_d3d11_render(uint64_t id, const void *frame, uint64_t sequence, uint32_t render_us);
#endif
#ifdef __APPLE__
// A successful call returns both an Arc lease and one retained CVPixelBuffer.
const void *nexdesk_m1_acquire_cv_render_frame(uint64_t id, const void **image, uint64_t *sequence,
                                             int32_t *color, uint32_t *sharpness);
#endif
#if defined(_WIN32) || defined(__APPLE__)
void nexdesk_m1_report_gpu_render(uint64_t id, const void *frame, uint64_t sequence, uint32_t render_us);
#endif
void nexdesk_m1_release_frame(const void *frame);
#if defined(__APPLE__) && TARGET_OS_OSX
/* Write the newest frame into a caller-locked BGRA texture. No pointer is
 * retained. False means no frame, changed dimensions, or invalid storage. */
bool nexdesk_m1_copy_bgra(uint64_t id, uint32_t width, uint32_t height,
                         uint8_t *destination, uint32_t stride, size_t length);
#endif

/* M2 viewer IDs also use the status, disconnect and texture operations above.
 * Routed connection errors include 17 (device offline), 18 (directory unavailable), and 19 (TURN unavailable).
 * Status 20 means the local device authorization key could not be loaded or created.
 * Status 21 means the OS password store is unavailable. Status 22 requires a protocol upgrade.
 * flags: 1 requests control, 2 remembers the credential, 4 uses a stored credential.
 * 32 selects the security credential when sending a manually entered password.
 * 64 advertises local cursor rendering. Use only if nexdesk_m2_cursor_port is present.
 * 16 accepts a password-authenticated host on first use when identity storage is available.
 * An existing host identity is always verified. Flag 8 uses device authorization with M3/M4.
 * JSON outputs are UTF-8 and not NUL terminated. Zero means no output.
 */
uint64_t nexdesk_m2_connect(const uint8_t *address, size_t address_len,
                            uint16_t port, const uint8_t *code, size_t code_len,
                            uint32_t flags);
bool nexdesk_m2_trust(uint64_t id);
/* Pause/resume video demand for this desktop session without disconnecting. */
bool nexdesk_m2_video_visible(uint64_t id, bool visible);
bool nexdesk_m2_action(uint64_t id, int32_t kind, uint64_t generation,
                       int32_t x, int32_t y, uint32_t code, bool down,
                       const uint8_t *display, size_t length);
/* Dart_PostCObject VM entry, native port scoped to one surface. NULL unsubscribes. */
bool nexdesk_m2_cursor_port(uint64_t viewer, int64_t port, bool (*post)(int64_t, void *));
size_t nexdesk_m2_info(uint64_t id, uint8_t *output, size_t capacity);
size_t nexdesk_m2_local(const uint8_t *request, size_t length,
                        uint8_t *output, size_t capacity);
/* Optional snapshot API. A query executes once and returns an owned result.
 * Null means no snapshot. Read returns the byte count without consuming the
 * result and copies only when the buffer fits. Release each result once. */
typedef struct nexdesk_json_snapshot nexdesk_json_snapshot;
nexdesk_json_snapshot *nexdesk_m2_info_snapshot(uint64_t id);
nexdesk_json_snapshot *nexdesk_m2_local_snapshot(const uint8_t *request, size_t length);
size_t nexdesk_json_read(const nexdesk_json_snapshot *snapshot, uint8_t *output, size_t capacity);
void nexdesk_json_release(nexdesk_json_snapshot *snapshot);

/* M3 uses the M2 control, trust and frame ABI. Request capabilities by bit:
 * 1 system audio, 2 clipboard, 4 file read, 8 file write, 16 display mode,
 * 32 committed text. The host grants a subset after local consent.
 * Requests and replies use bounded UTF-8 JSON. Poll removes a returned reply.
 */
uint64_t nexdesk_m3_connect(const uint8_t *address, size_t address_len,
                            uint16_t port, const uint8_t *code, size_t code_len,
                            uint32_t flags, uint32_t capabilities);
uint64_t nexdesk_m3_request(uint64_t id, const uint8_t *request, size_t length);
/* Posts to a Dart native port after publishing the reply. Closed ports are safe. */
uint64_t nexdesk_m3_request_notify(uint64_t id, const uint8_t *request, size_t length,
                                   int64_t port, bool (*post)(int64_t, void *));
size_t nexdesk_m3_poll(uint64_t id, uint64_t request, uint8_t *output, size_t capacity);
/* A required length greater than capacity leaves the reply pending. A null
 * output queries the length. Zero means the reply is unavailable. */
size_t nexdesk_m3_poll_sized(uint64_t id, uint64_t request, uint8_t *output, size_t capacity);
size_t nexdesk_m3_info(uint64_t id, uint8_t *output, size_t capacity);
nexdesk_json_snapshot *nexdesk_m3_info_snapshot(uint64_t id);
/* Low byte holds the volume. The remaining bits hold capabilities + 1,
 * or zero while capabilities are unavailable. */
uint64_t nexdesk_m3_toolbar_state(uint64_t id);

/* ID connection request JSON contains origin, device, code, flags, capabilities,
 * and an optional force_relay boolean that defaults to false.
 */
uint64_t nexdesk_m4_connect(const uint8_t *request, size_t length);

#ifdef __cplusplus
}
#endif

#endif
