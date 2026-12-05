#pragma once

#include "mf_h264.h"
#include "mf_decode.h"

#ifdef __cplusplus
extern "C" {
#endif

// Windows driver capability probes. An absent or incompatible driver returns 0.
int32_t nexdesk_nvenc_444_probe(void);
int32_t nexdesk_nvdec_444_probe(void);

// The encoder and decoder handles stay on their respective opening threads.
// The compressed frame uses the same lifetime as the MF encoder output.
void* nexdesk_nvenc_444_open(uint32_t width, uint32_t height, uint32_t fps,
                            uint32_t bitrate, void* device);
void* nexdesk_nvenc_444_open_for_path(uint32_t width, uint32_t height, uint32_t fps,
                                     uint32_t bitrate, void* device, uint32_t relayed);
int32_t nexdesk_nvenc_444_bitrate(void* handle, uint32_t bitrate);
int32_t nexdesk_nvenc_444_encode(void* handle, const void* frame, int64_t timestamp_us,
                               uint32_t key_frame, struct NexDeskEncodedFrame* output);
void nexdesk_nvenc_444_close(void* handle);

struct NexDeskDecoded444 {
  void* lease;
  void* planes[3]; // Read-only ID3D11Texture2D planes in Y, U, V order.
  uint32_t width, height, decode_us;
  int64_t timestamp_us;
};

void* nexdesk_nvdec_444_open(uint32_t width, uint32_t height, void* device);
// SURFACE_BUSY consumed the input and decoded the picture, but every output
// surface is leased. output.timestamp_us identifies the retired picture.
int32_t nexdesk_nvdec_444_push(void* handle, const uint8_t* bytes, size_t length,
    int64_t timestamp_us, uint32_t key_frame, struct NexDeskDecoded444* output);
void nexdesk_nvdec_444_close(void* handle);
void nexdesk_nvdec_444_release(void* lease);
// Explicit CPU presentation fallback. Writes three tightly packed planes.
int32_t nexdesk_nvdec_444_copy(const void* lease, uint8_t* output, size_t length);

#ifdef __cplusplus
}
#endif
