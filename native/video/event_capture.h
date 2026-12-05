#ifndef NEXDESK_EVENT_CAPTURE_H_
#define NEXDESK_EVENT_CAPTURE_H_
#include <stdint.h>
#ifdef __cplusplus
extern "C" {
#endif
typedef struct {
  const uint8_t *pixels;
  uint32_t width, height, stride;
  int32_t left, top;
} NexDeskDesktopFrame;
// All calls for a handle occur on its owning capture worker. kind 0 = monitor,
// 1 = window. Only the expressly selected native source may be opened.
void *nexdesk_capture_open(uint32_t kind, uint64_t id, uint32_t cursor);
// 1 = newest frame, 0 = deadline, -1 = use SDK fallback, -2 = source ended.
// 2 invalidates the previous image (geometry changed). A timeout preserves it.
// BGRA is borrowed until the next nonzero result or close on the same worker.
int32_t nexdesk_capture_wait(void *capture, uint32_t timeout_ms, NexDeskDesktopFrame *frame);
void nexdesk_capture_close(void *capture);
#ifdef _WIN32
// GPU wait returns geometry only. Convert leases an NV12 surface, while
// Snapshot borrows BGRA until unmap. Use Capture close for both kinds.
void *nexdesk_gpu_capture_open(uint32_t kind, uint64_t id, uint32_t cursor);
int32_t nexdesk_gpu_capture_convert(void *capture, uint32_t width, uint32_t height,
    uint32_t coded_width, uint32_t coded_height, void **frame);
int32_t nexdesk_gpu_capture_convert_with_color(void *capture, uint32_t width, uint32_t height,
    uint32_t coded_width, uint32_t coded_height, uint32_t preferred_color, void **frame);
int32_t nexdesk_gpu_capture_convert_444(void *capture, uint32_t width, uint32_t height,
    uint32_t coded_width, uint32_t coded_height, void **frame);
int32_t nexdesk_gpu_capture_snapshot(void *capture, NexDeskDesktopFrame *frame);
void nexdesk_gpu_capture_unmap(void *capture);
#endif
#ifdef __cplusplus
}
#endif
#endif
