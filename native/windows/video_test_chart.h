#pragma once

#include <algorithm>
#include <array>
#include <cstdint>
#include <cstdlib>

struct ColorChip {
  std::array<uint8_t, 3> rgb;
  std::array<uint8_t, 3> yuv709;
};

constexpr std::array<ColorChip, 5> kColorChips{{
    {{0, 0, 0}, {0, 128, 128}},
    {{255, 255, 255}, {255, 128, 128}},
    {{255, 0, 0}, {54, 99, 255}},
    {{0, 255, 0}, {182, 30, 12}},
    {{0, 0, 255}, {18, 255, 116}},
}};

inline int ChipError(const uint8_t* bgra, const ColorChip& chip) {
  return std::max({std::abs(bgra[2] - chip.rgb[0]), std::abs(bgra[1] - chip.rgb[1]),
                   std::abs(bgra[0] - chip.rgb[2]), std::abs(bgra[3] - 255)});
}
