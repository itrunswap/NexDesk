#ifndef NEXDESK_MF_DECODE_H_
#define NEXDESK_MF_DECODE_H_

#include <stddef.h>
#include <stdint.h>

#ifdef __cplusplus
extern "C" {
#endif

enum NexDeskDecodeCodec {
  NEXDESK_DECODE_H264 = 1,
  NEXDESK_DECODE_HEVC = 2,
  NEXDESK_DECODE_AV1 = 3,
};

enum NexDeskDecodeStatus {
  NEXDESK_DECODE_FAILED = -1,
  NEXDESK_DECODE_NEEDS_KEY_FRAME = -2,
  NEXDESK_DECODE_MORE_INPUT = 0,
  NEXDESK_DECODE_FRAME = 1,
  NEXDESK_DECODE_RETRY_INPUT = 2,
  NEXDESK_DECODE_SURFACE_BUSY = 3,
};

struct NexDeskDecodedNv12 {
  void* lease;
  // Borrowed, read-only ID3D11Texture2D. Null for software frames.
  void* texture;
  uint32_t subresource, x, y, width, height;
  uint32_t decode_us;
  int64_t timestamp_us;
};

// Open/push/close all run on the same MTA thread. A supplied video-capable
// ID3D11Device is retained. With no device, hardware mode tries the default
// adapter. Disabling hardware or failing hardware setup selects MF software.
void* nexdesk_mf_decode_open(uint32_t codec, uint32_t width, uint32_t height, uint32_t fps,
                           void* device, uint32_t prefer_hardware);
void* nexdesk_mf_decode_open_with_color(uint32_t codec, uint32_t width, uint32_t height,
    uint32_t fps, void* device, uint32_t prefer_hardware, uint32_t color_space);
// Submit one complete access unit (Annex B H.264/HEVC or AV1 low-overhead OBU).
// RETRY_INPUT returns a frame and leaves the access unit unconsumed.
// NEEDS_KEY_FRAME means the caller should request/resume at a random access unit.
int32_t nexdesk_mf_decode_push(void* decoder, const uint8_t* bytes, size_t length,
                            int64_t timestamp_us, uint32_t key_frame,
                            struct NexDeskDecodedNv12* output);
void nexdesk_mf_decode_close(void* decoder);
// Query on the decoder's owning thread, including after runtime fallback.
uint32_t nexdesk_mf_decode_hardware(const void* decoder);

// The lease pins the MF sample and its array slice across threads and decoder
// shutdown. The last consumer must release it only after its GPU fence.
void nexdesk_mf_decoded_release(void* lease);
// Explicit fallback/snapshot path. Writes tightly packed visible NV12.
// Success is 1. Hardware frames use staging only when this function is called.
int32_t nexdesk_mf_decoded_copy_nv12(const void* lease, uint8_t* destination, size_t length);

#ifdef __cplusplus
}
#endif
#endif
