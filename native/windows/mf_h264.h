#ifndef NEXDESK_MF_H264_H_
#define NEXDESK_MF_H264_H_

#include <stddef.h>
#include <stdint.h>

#ifdef __cplusplus
extern "C" {
#endif

struct NexDeskEncodedFrame {
  const uint8_t* bytes;
  size_t size;
  uint32_t key_frame;
  int64_t timestamp_us;
};

// Thread-affine encoder. The returned buffer is valid until the next call or close.
void* nexdesk_mf_h264_open(uint32_t width, uint32_t height, uint32_t fps, uint32_t bitrate);
// Limit the hardware bitstream to the receiver's negotiated H.264 profile_idc.
void* nexdesk_mf_h264_open_with_profile(uint32_t width, uint32_t height, uint32_t fps,
                                       uint32_t bitrate, uint32_t max_profile);
uint32_t nexdesk_mf_h264_profile(void* handle);
// A GPU frame holds one read-only lease from the capture pool. The device
// pointer is borrowed from that frame and the encoder retains its own ref.
void* nexdesk_gpu_frame_device(const void* frame);
void nexdesk_gpu_frame_release(void* frame);
void* nexdesk_mf_h264_open_dxgi(uint32_t width, uint32_t height, uint32_t fps,
                               uint32_t bitrate, uint32_t max_profile, void* device);
// AV1 Main 4:2:0 uses the same worker, with an optional D3D11 device.
void* nexdesk_mf_av1_open(uint32_t width, uint32_t height, uint32_t fps,
                          uint32_t bitrate, void* device);
int32_t nexdesk_mf_h264_encode_dxgi(void* handle, const void* frame, int64_t timestamp_us,
                                   uint32_t request_key_frame, struct NexDeskEncodedFrame* output);
int32_t nexdesk_mf_h264_set_bitrate(void* handle, uint32_t bitrate);
// Returns -1 on failure, 0 after consuming input without output, or 1 after
// consuming input and producing output. On 2, forward any nonempty output and
// retry the same input before submitting a new frame.
int32_t nexdesk_mf_h264_encode(void* handle, const uint8_t* nv12, size_t size,
                             int64_t timestamp_us, uint32_t request_key_frame,
                             struct NexDeskEncodedFrame* output);
void nexdesk_mf_h264_close(void* handle);

#ifdef __cplusplus
}
#endif

#endif  // NEXDESK_MF_H264_H_
