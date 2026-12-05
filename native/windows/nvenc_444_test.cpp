#include "capture_surface.h"
#include "nvidia_444.h"
#include "video_test_chart.h"
#include "../../apps/desktop/windows/runner/gpu_preview.h"

#include <array>
#include <chrono>
#include <cmath>
#include <cstdio>
#include <fstream>
#include <thread>
#include <vector>

namespace {
using Microsoft::WRL::ComPtr;
using Clock = std::chrono::steady_clock;
using nexdesk::GpuPreview;
using nexdesk::PreviewDevice;
constexpr UINT kWidth = 1920, kHeight = 1080;
constexpr unsigned kWarmup = 8, kFrames = 48;
constexpr UINT kBitrate = 20'000'000;
constexpr UINT kLeft = 560, kRight = 1360, kTop = 390, kBottom = 660;

uint32_t Micros(Clock::time_point begin) {
  return uint32_t(std::chrono::duration_cast<std::chrono::microseconds>(Clock::now() - begin).count());
}

void DrawChart(std::vector<uint32_t>& pixels, unsigned frame) {
  std::fill(pixels.begin(), pixels.end(), 0xff191919);
  for (UINT y = 0; y < 160; ++y) {
    for (UINT x = 0; x < kWidth; ++x) {
      const auto rgb = kColorChips[size_t(x) * kColorChips.size() / kWidth].rgb;
      pixels[size_t(y) * kWidth + x] = 0xff000000 | (uint32_t(rgb[0]) << 16) |
          (uint32_t(rgb[1]) << 8) | rgb[2];
    }
  }
  // Several different one-pixel glyph stems, on a dark or saturated red
  // background, and RGB subpixel fringes like those from desktop text.
  for (UINT y = kTop; y < kBottom; ++y) {
    for (UINT x = kLeft; x < kRight; ++x) {
      const UINT cell = x - kLeft + frame, line = y - kTop;
      const bool stem = cell % 11 == 0 || (line % 13 == 2 && cell % 11 < 6);
      uint32_t color = 0xff050505;
      switch (line / 90) {
        case 0: color = stem ? 0xffffffff : 0xffc90000; break;
        case 1: color = stem ? 0xffff0000 : 0xff000000; break;
        default:
          if (stem) color = 0xfff0f0f0;
          else if (cell % 11 == 1) color = 0xff20b8e8;
          else if (cell % 11 == 10) color = 0xffeb7030;
          break;
      }
      pixels[size_t(y) * kWidth + x] = color;
    }
  }
}

std::vector<uint32_t> ScrollPage(unsigned height) {
  constexpr uint8_t digits[][7]{
      {14, 17, 19, 21, 25, 17, 14}, {4, 12, 4, 4, 4, 4, 14},
      {14, 17, 1, 2, 4, 8, 31}, {30, 1, 1, 14, 1, 1, 30},
      {2, 6, 10, 18, 31, 2, 2}, {31, 16, 16, 30, 1, 1, 30},
      {14, 16, 16, 30, 17, 17, 14}, {31, 1, 2, 4, 8, 8, 8},
      {14, 17, 17, 14, 17, 17, 14}, {14, 17, 17, 15, 1, 1, 14},
  };
  constexpr uint32_t colors[]{0xff181818, 0xff7a2148, 0xff204da0, 0xff13663a};
  std::vector<uint32_t> page(size_t(kWidth) * height, 0xfff8f8f8);
  uint32_t seed = 1;
  // Two editor columns with line spacing, indents and syntax-colored text.
  for (unsigned y = 8; y + 7 < height; y += 18) {
    const unsigned line = y / 18;
    if (line % 7 == 6) continue;
    for (unsigned x = 20; x + 16 < kWidth; x += 8) {
      if (x % 960 > 720 - (line % 5) * 80) continue;
      seed ^= seed << 13;
      seed ^= seed >> 17;
      seed ^= seed << 5;
      if (seed % 7 == 0) continue;
      const auto& digit = digits[(seed >> 8) % std::size(digits)];
      const auto color = colors[seed % 3 == 0 ? (seed >> 16) % std::size(colors) : 0];
      for (unsigned row = 0; row < std::size(digit); ++row)
        for (unsigned col = 0; col < 5; ++col)
          if (digit[row] & (16 >> col)) page[size_t(y + row) * kWidth + x + col] = color;
    }
  }
  return page;
}

bool RunRelayRate(IDXGIAdapter* adapter) {
  constexpr UINT fps = 60, scroll_step = 48;
  constexpr UINT initial_rate = 5'000'000, updated_rate = 4'000'000;
  ComPtr<ID3D11Device> device;
  ComPtr<ID3D11DeviceContext> immediate;
  if (!CreateCaptureDevice(adapter, true, &device, &immediate)) return false;
  const std::unique_ptr<void, decltype(&nexdesk_nvenc_444_close)> encoder(
      nexdesk_nvenc_444_open_for_path(kWidth, kHeight, fps, initial_rate, device.Get(), 1),
      nexdesk_nvenc_444_close);
  if (!encoder) return false;
  D3D11_TEXTURE2D_DESC desc{};
  desc.Width = kWidth;
  desc.Height = kHeight;
  desc.ArraySize = desc.MipLevels = desc.SampleDesc.Count = 1;
  desc.Format = DXGI_FORMAT_B8G8R8A8_UNORM;
  ComPtr<ID3D11Texture2D> source;
  if (FAILED(device->CreateTexture2D(&desc, nullptr, &source))) return false;
  CaptureSurface capture;
  const auto page = ScrollPage(kHeight + fps * scroll_step);
  unsigned frame_index = 0;
  bool in_budget = true;
  for (const UINT rate : {initial_rate, updated_rate}) {
    if (rate == updated_rate && !nexdesk_nvenc_444_bitrate(encoder.get(), rate)) {
      std::puts("NVENC relay dynamic rate update failed.");
      return false;
    }
    size_t total = 0, largest_key = 0, largest_delta = 0;
    for (unsigned index = 0; index < fps; ++index, ++frame_index) {
      const auto* pixels = page.data() + size_t(index * scroll_step) * kWidth;
      immediate->UpdateSubresource(source.Get(), 0, nullptr, pixels, kWidth * 4, 0);
      if (!capture.Retain(source.Get(), {nullptr, kWidth, kHeight, 0, 0, 0})) return false;
      NexDeskGpuFrame surface;
      if (capture.Convert444(kWidth, kHeight, kWidth, kHeight, surface) != 1) return false;
      const int64_t ts = int64_t(frame_index) * 1'000'000 / fps;
      NexDeskEncodedFrame encoded{};
      if (nexdesk_nvenc_444_encode(encoder.get(), &surface, ts, index == 0, &encoded) != 1 ||
          encoded.timestamp_us != ts || !encoded.size || (index == 0 && !encoded.key_frame))
        return false;
      auto& largest = encoded.key_frame ? largest_key : largest_delta;
      largest = (std::max)(largest, encoded.size);
      total += encoded.size;
    }
    std::printf("HEVC 4:4:4 relay %.1f Mbps, %u scrolling frames: %.2f Mbps, "
        "largest IDR=%zu bytes, largest P=%zu bytes\n", rate / 1e6,
        fps, total * 8 / 1e6, largest_key, largest_delta);
    // Allow the configured 1.35x peak plus a quarter-second VBV over the
    // one-second fixture, and bound individual bursts as well.
    in_budget = in_budget && total * 8 <= uint64_t(rate) * 16 / 10 &&
        largest_key < 200'000 && largest_delta < 75'000;
  }
  return in_budget;
}

struct Fidelity {
  double chroma_error = 0;
  int rgb_error = 0;
};

// Only the test reads the rendered texture, after stopping the timed interval.
bool Compare(ID3D11Device* reader, const FlutterDesktopGpuSurfaceDescriptor& frame,
             const std::vector<uint32_t>& source, Fidelity& result) {
  ComPtr<ID3D11Texture2D> view, staging;
  ComPtr<ID3D11DeviceContext> context;
  if (FAILED(reader->OpenSharedResource(frame.handle, IID_PPV_ARGS(&view)))) return false;
  reader->GetImmediateContext(&context);
  D3D11_TEXTURE2D_DESC desc{};
  view->GetDesc(&desc);
  if (desc.Width != kWidth || desc.Height != kHeight || desc.Format != DXGI_FORMAT_B8G8R8A8_UNORM)
    return false;
  desc.BindFlags = desc.MiscFlags = 0;
  desc.Usage = D3D11_USAGE_STAGING;
  desc.CPUAccessFlags = D3D11_CPU_ACCESS_READ;
  if (FAILED(reader->CreateTexture2D(&desc, nullptr, &staging))) return false;
  context->CopyResource(staging.Get(), view.Get());
  D3D11_MAPPED_SUBRESOURCE mapped{};
  if (FAILED(context->Map(staging.Get(), 0, D3D11_MAP_READ, 0, &mapped))) return false;
  const auto row = [&](UINT y) { return static_cast<const uint8_t*>(mapped.pData) + mapped.RowPitch * y; };
  for (size_t i = 0; i < kColorChips.size(); ++i) {
    const auto x = (2 * i + 1) * kWidth / (2 * kColorChips.size());
    result.rgb_error = (std::max)(result.rgb_error, ChipError(row(80) + x * 4, kColorChips[i]));
  }
  for (UINT y = kTop + 2; y < kBottom - 2; ++y) {
    const auto* actual = row(y);
    for (UINT x = kLeft + 2; x < kRight - 2; ++x) {
      const auto rgb = source[size_t(y) * kWidth + x];
      const int b = actual[4 * x] - int(rgb & 255);
      const int g = actual[4 * x + 1] - int((rgb >> 8) & 255);
      const int r = actual[4 * x + 2] - int((rgb >> 16) & 255);
      const double luma = 0.2126 * r + 0.7152 * g + 0.0722 * b;
      result.chroma_error += (std::abs(b - luma) / 1.8556 + std::abs(r - luma) / 1.5748) / 2;
    }
  }
  result.chroma_error /= (kBottom - kTop - 4) * (kRight - kLeft - 4);
  context->Unmap(staging.Get(), 0);
  return true;
}

struct Result {
  double chroma_error = 0;
  unsigned count = 0;
  int rgb_error = 0;
  std::vector<uint32_t> latency;

  uint32_t percentile(size_t percent) {
    std::sort(latency.begin(), latency.end());
    return latency[(latency.size() * percent + 99) / 100 - 1];
  }
};

bool Run(IDXGIAdapter* adapter, const std::shared_ptr<PreviewDevice>& preview,
         bool full, UINT fps, std::ostream& csv, Result& result) {
  ComPtr<ID3D11Device> device;
  ComPtr<ID3D11DeviceContext> immediate;
  if (!CreateCaptureDevice(adapter, true, &device, &immediate)) return false;
  const NexDeskMfEncoderConfig config{device.Get(), kWidth, kHeight, fps, kBitrate, 1,
      100, 0, uint32_t(VideoColorSpace::Bt709Full), 1, 28};
  const auto close_encoder = full ? nexdesk_nvenc_444_close : nexdesk_mf_h264_close;
  const auto close_decoder = full ? nexdesk_nvdec_444_close : nexdesk_mf_decode_close;
  std::unique_ptr<void, decltype(close_encoder)> encoder(full
      ? nexdesk_nvenc_444_open(kWidth, kHeight, fps, kBitrate, device.Get())
      : nexdesk_mf_encoder_open_config(&config), close_encoder);
  // The decode and Flutter devices are separate and on the same adapter.
  std::unique_ptr<void, decltype(close_decoder)> decoder(full
      ? nexdesk_nvdec_444_open(kWidth, kHeight, device.Get())
      : nexdesk_mf_decode_open_with_color(NEXDESK_DECODE_H264, kWidth, kHeight, fps, device.Get(), 1,
                                        uint32_t(VideoColorSpace::Bt709Full)), close_decoder);
  const std::unique_ptr<void, decltype(&CloseHandle)> ready(
      CreateEventW(nullptr, FALSE, FALSE, nullptr), CloseHandle);
  auto gpu = GpuPreview::Create(preview, [](void* event, bool ok) {
    if (ok) SetEvent(event);
  }, ready.get());
  if (!encoder || !decoder || !ready || !gpu) {
    std::printf("Could not open %s encode=%d decode=%d render=%d\n",
                full ? "4:4:4" : "4:2:0", !!encoder, !!decoder, !!gpu);
    return false;
  }
  D3D11_TEXTURE2D_DESC desc{};
  desc.Width = kWidth;
  desc.Height = kHeight;
  desc.ArraySize = desc.MipLevels = desc.SampleDesc.Count = 1;
  desc.Format = DXGI_FORMAT_B8G8R8A8_UNORM;
  ComPtr<ID3D11Texture2D> source;
  if (FAILED(device->CreateTexture2D(&desc, nullptr, &source))) return false;
  CaptureSurface capture;
  std::vector<uint32_t> pixels(size_t(kWidth) * kHeight);
  std::array<std::shared_ptr<void>, 6> retained;
  const auto begin = Clock::now();
  for (unsigned index = 0; index < kFrames; ++index) {
    const int64_t ts = int64_t(index) * 1'000'000 / fps;
    DrawChart(pixels, index);
    immediate->UpdateSubresource(source.Get(), 0, nullptr, pixels.data(), kWidth * 4, 0);
    const auto started = Clock::now();
    if (!capture.Retain(source.Get(), {nullptr, kWidth, kHeight, 0, 0, 0})) return false;
    NexDeskGpuFrame surface;
    const auto converted = full ? capture.Convert444(kWidth, kHeight, kWidth, kHeight, surface)
        : capture.Convert(kWidth, kHeight, kWidth, kHeight, surface, VideoColorSpace::Bt709Full);
    if (converted != 1 || surface->color_space != VideoColorSpace::Bt709Full) return false;
    NexDeskEncodedFrame encoded{};
    const auto encode = full ? nexdesk_nvenc_444_encode : nexdesk_mf_h264_encode_dxgi;
    const auto encoded_status = encode(encoder.get(), &surface, ts, index == 0, &encoded);
    const uint32_t encode_us = Micros(started);
    if (encoded_status != 1 || encoded.timestamp_us != ts || !encoded.size ||
        (index == 0 && !encoded.key_frame)) {
      std::printf("encode failed at frame %u, status %d\n", index, encoded_status);
      return false;
    }
    uint32_t decode_us = 0;
    const auto decoding = Clock::now();
    if (full) {
      NexDeskDecoded444 data{};
      const auto status = nexdesk_nvdec_444_push(decoder.get(), encoded.bytes, encoded.size,
                                                ts, encoded.key_frame, &data);
      const std::shared_ptr<void> lease(data.lease, nexdesk_nvdec_444_release);
      decode_us = Micros(decoding);
      if (index == retained.size()) {
        if (status != NEXDESK_DECODE_SURFACE_BUSY || data.lease || data.timestamp_us != ts)
          return false;
        retained.front().reset();
        std::this_thread::sleep_until(begin + std::chrono::microseconds(ts + 1'000'000 / fps));
        continue;
      }
      if (status != NEXDESK_DECODE_FRAME || !data.lease || data.timestamp_us != ts) {
        std::printf("NVDEC failed at frame %u, status %d\n", index, status);
        return false;
      }
      // During warmup, fill the pool and verify ordinary inter frames resume
      // after one lease is released without requesting a fresh IDR.
      if (index < retained.size()) {
        retained[index] = lease;
      } else if (index == retained.size() + 1) {
        retained = {};
      }
      const NexDeskD3D11PlanarFrame frame{{data.planes[0], data.planes[1], data.planes[2]},
                                          data.width, data.height, 100, index};
      if (!gpu->submit(frame, kWidth, kHeight, lease) || gpu->used_gpu_copy()) return false;
    } else {
      NexDeskDecodedNv12 data{};
      const auto status = nexdesk_mf_decode_push(decoder.get(), encoded.bytes, encoded.size,
                                                ts, encoded.key_frame, &data);
      const std::shared_ptr<void> lease(data.lease, nexdesk_mf_decoded_release);
      decode_us = Micros(decoding);
      if (status != NEXDESK_DECODE_FRAME || !data.texture || data.timestamp_us != ts) return false;
      const NexDeskD3D11RenderFrame frame{data.texture, data.subresource, data.x, data.y,
                                         data.width, data.height, 100, index};
      if (!gpu->submit(frame, kWidth, kHeight, lease, NEXDESK_VIDEO_BT709_FULL)) return false;
    }
    uint32_t shader_us = 0;
    if (WaitForSingleObject(ready.get(), 1000) != WAIT_OBJECT_0 || !gpu->collect(shader_us) ||
        !gpu->texture()) return false;
    const uint32_t total_us = Micros(started);
    if (index >= kWarmup) {
      Fidelity fidelity;
      if (!Compare(preview->video_device(), *gpu->texture(), pixels, fidelity)) return false;
      result.rgb_error = (std::max)(result.rgb_error, fidelity.rgb_error);
      result.chroma_error += fidelity.chroma_error;
      ++result.count;
      result.latency.push_back(total_us);
      csv << (full ? "hevc_444" : "h264_420") << ',' << fps << ',' << index << ','
          << encoded.size << ',' << encode_us << ',' << decode_us << ',' << shader_us << ','
          << total_us << ',' << fidelity.rgb_error << ',' << fidelity.chroma_error << '\n';
    }
    std::this_thread::sleep_until(begin + std::chrono::microseconds(ts + 1'000'000 / fps));
  }
  result.chroma_error /= result.count;
  std::printf("%s %u FPS (%u frames): patch RGB max=%d, edge chroma MAE=%.3f, "
      "capture-to-render P50/P95=%u/%u us\n", full ? "HEVC 4:4:4" : "H.264 4:2:0",
      fps, result.count, result.rgb_error, result.chroma_error,
      result.percentile(50), result.percentile(95));
  return true;
}
}  // namespace

int main(int argc, char** argv) {
  if (argc < 2) return 1;
  ComPtr<ID3D11Device> warp;
  if (SUCCEEDED(D3D11CreateDevice(nullptr, D3D_DRIVER_TYPE_WARP, nullptr,
                                  D3D11_CREATE_DEVICE_BGRA_SUPPORT, nullptr, 0,
                                  D3D11_SDK_VERSION, &warp, nullptr, nullptr))) {
    const std::unique_ptr<void, decltype(&nexdesk_nvenc_444_close)> encoder(
        nexdesk_nvenc_444_open(kWidth, kHeight, 60, 20'000'000, warp.Get()),
        nexdesk_nvenc_444_close);
    const std::unique_ptr<void, decltype(&nexdesk_nvdec_444_close)> decoder(
        nexdesk_nvdec_444_open(kWidth, kHeight, warp.Get()), nexdesk_nvdec_444_close);
    if (encoder || decoder) return 1;
    std::puts("A D3D11 adapter without NVIDIA hardware cleanly declines 4:4:4.");
  }
  if (!nexdesk_nvenc_444_probe() || !nexdesk_nvdec_444_probe()) {
    std::puts("4:4:4 benchmark skipped: compatible NVIDIA driver and device required.");
    return argc > 2 ? 1 : 0;
  }
  ComPtr<IDXGIFactory1> dxgi;
  if (FAILED(CreateDXGIFactory1(IID_PPV_ARGS(&dxgi)))) return 1;
  for (UINT i = 0;; ++i) {
    ComPtr<IDXGIAdapter1> adapter;
    if (FAILED(dxgi->EnumAdapters1(i, &adapter))) return 1;
    DXGI_ADAPTER_DESC1 description{};
    if (FAILED(adapter->GetDesc1(&description)) || description.VendorId != 0x10de) continue;
    auto preview = PreviewDevice::Create(adapter.Get());
    if (!preview) continue;
    std::printf("Adapter=%ls, 1920x1080, BT.709 full\n", description.Description);
    if (!RunRelayRate(adapter.Get())) return 1;
    std::ofstream csv(argv[1]);
    csv << "codec,fps,frame,bytes,capture_encode_us,decode_us,shader_gpu_us,total_us,rgb_max,chroma_mae\n";
    for (const UINT fps : {60u, 100u}) {
      Result baseline, full;
      if (!Run(adapter.Get(), preview, false, fps, csv, baseline) ||
          !Run(adapter.Get(), preview, true, fps, csv, full) ||
          full.rgb_error > 2 || full.chroma_error >= baseline.chroma_error * 0.6) return 1;
    }
    return csv ? 0 : 1;
  }
}
