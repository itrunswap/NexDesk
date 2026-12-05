#pragma once

#include <cstdint>

// These values also appear in the Rust frame descriptor and Windows renderer ABI.
enum class VideoColorSpace : uint32_t {
  Bt601Studio = 0,
  Bt709Full = 1,
};
