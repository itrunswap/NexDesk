#ifndef NEXDESK_ENCODER_RATE_H_
#define NEXDESK_ENCODER_RATE_H_

#include <cstdint>

constexpr uint32_t NexDeskPeakBitrate(uint32_t mean, bool relayed) {
  const uint64_t peak = uint64_t{mean} * (relayed ? 135 : 200) / 100;
  return uint32_t(peak < 80'000'000 ? peak : 80'000'000);
}

#endif  // NEXDESK_ENCODER_RATE_H_
