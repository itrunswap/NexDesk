#include "capture_surface.h"
#include "mf_decode.h"
#include "mf_h264.h"
#include "video_test_chart.h"
#include "../../apps/desktop/windows/runner/gpu_preview.h"

#include <algorithm>
#include <chrono>
#include <cmath>
#include <cstdio>
#include <filesystem>
#include <fstream>
#include <iterator>
#include <optional>
#include <thread>
#include <vector>

namespace {
using Microsoft::WRL::ComPtr;
using nexdesk::GpuPreview;
using nexdesk::PreviewDevice;
using Clock = std::chrono::steady_clock;
constexpr UINT kWidth = 1920, kHeight = 1080, kFps = 60;
constexpr unsigned kWarmup = 16, kSamples = 120;
constexpr size_t kLumaSize = size_t(kWidth) * kHeight;
constexpr size_t kNv12Size = kLumaSize * 3 / 2;
constexpr UINT kMeanBps = 12'000'000;
constexpr unsigned kStillFrames = 60, kScrollFrames = 30, kScrollPixels = 48;

struct AccessUnit {
  std::vector<uint8_t> bytes;
  int64_t pts;
  uint32_t key, encode_us;
};

struct EncodedFixture {
  std::vector<AccessUnit> frames;
  uint32_t profile = 0;
  VideoColorSpace color_space = VideoColorSpace::Bt601Studio;
  bool peak_vbr = false;
  std::optional<unsigned> cbr_at;
};

struct Result {
  uint32_t decode_us, cpu_copy_us, render_us, receive_to_surface_us;
  bool gpu_copy;
};

uint32_t Elapsed(Clock::time_point start) {
  return uint32_t(std::chrono::duration_cast<std::chrono::microseconds>(Clock::now() - start).count());
}

template <typename Paint>
bool Generate(IDXGIAdapter* adapter, unsigned samples, VideoColorSpace preferred, bool peak_vbr,
              const Paint& paint, EncodedFixture& fixture, unsigned fps = kFps, bool paced = false) {
  ComPtr<ID3D11Device> device;
  ComPtr<ID3D11DeviceContext> context;
  if (!CreateCaptureDevice(adapter, true, &device, &context)) return false;
  D3D11_TEXTURE2D_DESC desc{};
  desc.Width = kWidth;
  desc.Height = kHeight;
  desc.ArraySize = desc.MipLevels = desc.SampleDesc.Count = 1;
  desc.Format = DXGI_FORMAT_B8G8R8A8_UNORM;
  ComPtr<ID3D11Texture2D> source;
  if (FAILED(device->CreateTexture2D(&desc, nullptr, &source))) return false;
  CaptureSurface capture;
  std::unique_ptr<void, decltype(&nexdesk_mf_h264_close)> encoder(nullptr, nexdesk_mf_h264_close);
  auto open = [&](bool peak) {
    const NexDeskMfEncoderConfig config{device.Get(), kWidth, kHeight, fps, kMeanBps,
        1, 100, 0, uint32_t(fixture.color_space), uint32_t(peak), peak ? 28u : 0u};
    encoder.reset(nexdesk_mf_encoder_open_config(&config));
    return bool(encoder);
  };
  auto begin = Clock::now();
  std::vector<uint32_t> pixels(kLumaSize);
  // The 20 ms MFT wait can consume an input before its output is ready.
  // Feed a bounded tail to collect delayed pictures, and verify every PTS.
  const unsigned input_limit = samples + 4;
  std::vector<Clock::time_point> input_at(input_limit);
  unsigned index = 0;
  while (index < input_limit && fixture.frames.size() < samples) {
    const int64_t pts = int64_t(index) * 1'000'000 / fps;
    if (paced) std::this_thread::sleep_until(begin + std::chrono::microseconds(pts));
    const auto* picture = paint(std::min(index, samples - 1), pixels);
    context->UpdateSubresource(source.Get(), 0, nullptr, picture, kWidth * 4, 0);
    if (!capture.Retain(source.Get(), {nullptr, kWidth, kHeight, 0, 0, 0})) return false;
    NexDeskGpuFrame surface;
    if (capture.Convert(kWidth, kHeight, kWidth, kHeight, surface, preferred) != 1) return false;
    if (!encoder) {
      fixture.color_space = surface->color_space;
      if (!open(peak_vbr)) return false;
      fixture.profile = nexdesk_mf_h264_profile(encoder.get());
      fixture.peak_vbr = nexdesk_mf_encoder_peak_vbr(encoder.get()) != 0;
      begin = Clock::now();
    }
    input_at[index] = Clock::now();
    bool advance = false;
    for (unsigned attempt = 0; attempt < 3; ++attempt) {
      NexDeskEncodedFrame encoded{};
      const bool key = index == 0 || fixture.cbr_at == index;
      const auto status = nexdesk_mf_h264_encode_dxgi(encoder.get(), &surface, pts, key, &encoded);
      const auto next = static_cast<unsigned>(fixture.frames.size());
      if (status == NEXDESK_ENCODE_PEAK_EXCEEDED && !fixture.cbr_at) {
        // A queued VBR frame may have violated the peak. Restart at its PTS
        // so the test still verifies a continuous stream after CBR fallback.
        index = next;
        fixture.cbr_at = index;
        encoder.reset();
        if (!open(false)) return false;
        advance = true;
        break;
      }
      if (status < 0 || status > 2 || (status == 1 && !encoded.size)) return false;
      if (encoded.size) {
        const int64_t expected = int64_t(next) * 1'000'000 / fps;
        if (next > index || encoded.timestamp_us != expected ||
            ((next == 0 || fixture.cbr_at == next) && !encoded.key_frame)) return false;
        fixture.frames.push_back({{encoded.bytes, encoded.bytes + encoded.size}, expected,
                                  encoded.key_frame, Elapsed(input_at[next])});
        if (fixture.frames.size() == samples) return true;
      }
      if (status != 2) {
        ++index;
        advance = true;
        break;
      }
    }
    if (!advance) return false;
  }
  return fixture.frames.size() == samples;
}

const uint32_t* PaintBars(unsigned index, std::vector<uint32_t>& pixels) {
  for (unsigned y = 0; y < kHeight; ++y) {
    for (unsigned x = 0; x < kWidth; ++x) {
      const bool detail = x > 400 && x < 1520 && ((x + index * 11) / 5 + y / 3) % 23 < 2;
      pixels[size_t(y) * kWidth + x] = detail ? 0xffd8d8d8
          : x < kWidth / 2 ? 0xffb23224 : 0xff2942be;
    }
  }
  return pixels.data();
}

const uint32_t* PaintChart(unsigned, std::vector<uint32_t>& pixels) {
  const UINT width = kWidth / UINT(kColorChips.size());
  for (unsigned x = 0; x < kWidth; ++x) {
    const auto& rgb = kColorChips[x / width].rgb;
    pixels[x] = 0xff000000 | (uint32_t(rgb[0]) << 16) | (uint32_t(rgb[1]) << 8) | rgb[2];
  }
  for (unsigned y = 1; y < kHeight; ++y)
    std::copy_n(pixels.begin(), kWidth, pixels.begin() + size_t(y) * kWidth);
  return pixels.data();
}

bool ImportedColors(IDXGIAdapter* adapter, const FlutterDesktopGpuSurfaceDescriptor& texture,
                    int* chart_error) {
  ComPtr<ID3D11Device> device;
  ComPtr<ID3D11DeviceContext> context;
  ComPtr<ID3D11Texture2D> shared, staging;
  if (!CreateCaptureDevice(adapter, false, &device, &context) ||
      FAILED(device->OpenSharedResource(texture.handle, IID_PPV_ARGS(&shared)))) return false;
  D3D11_TEXTURE2D_DESC desc{};
  shared->GetDesc(&desc);
  if (desc.Format != DXGI_FORMAT_B8G8R8A8_UNORM ||
      desc.Width != kWidth || desc.Height != kHeight) return false;
  desc.BindFlags = desc.MiscFlags = 0;
  desc.Usage = D3D11_USAGE_STAGING;
  desc.CPUAccessFlags = D3D11_CPU_ACCESS_READ;
  if (FAILED(device->CreateTexture2D(&desc, nullptr, &staging))) return false;
  context->CopyResource(staging.Get(), shared.Get());
  D3D11_MAPPED_SUBRESOURCE map{};
  if (FAILED(context->Map(staging.Get(), 0, D3D11_MAP_READ, 0, &map))) return false;
  const auto* row = static_cast<const uint8_t*>(map.pData) + map.RowPitch * (kHeight / 2);
  const auto* right = row + (kWidth - 1) * 4;
  bool ok = row[2] > row[0] + 80 && right[0] > right[2] + 80 && row[3] == 255;
  if (chart_error) {
    for (size_t i = 0; i < kColorChips.size(); ++i) {
      const auto x = (2 * i + 1) * kWidth / (2 * kColorChips.size());
      *chart_error = std::max(*chart_error, ChipError(row + x * 4, kColorChips[i]));
    }
    ok = true;
  }
  context->Unmap(staging.Get(), 0);
  return ok;
}

bool Run(IDXGIAdapter* adapter, const std::shared_ptr<PreviewDevice>& preview,
         ID3D11Device* decoder_device, bool hardware, bool expect_texture,
         const std::vector<AccessUnit>& frames, std::vector<Result>& results,
         VideoColorSpace color_space = VideoColorSpace::Bt601Studio, int* chart_error = nullptr) {
  const std::unique_ptr<void, decltype(&nexdesk_mf_decode_close)> decoder(
      nexdesk_mf_decode_open_with_color(NEXDESK_DECODE_H264, kWidth, kHeight, kFps, decoder_device,
                                      hardware, uint32_t(color_space)),
      nexdesk_mf_decode_close);
  const std::unique_ptr<void, decltype(&CloseHandle)> ready(
      CreateEventW(nullptr, FALSE, FALSE, nullptr), CloseHandle);
  auto gpu = GpuPreview::Create(preview, [](void* event, bool complete) {
    if (complete) SetEvent(event);
  }, ready.get());
  if (!decoder || !ready || !gpu) return false;
  std::vector<uint8_t> nv12(kNv12Size);
  for (const auto& input : frames) {
    NexDeskDecodedNv12 decoded{};
    const auto started = Clock::now();
    const int result = nexdesk_mf_decode_push(decoder.get(), input.bytes.data(), input.bytes.size(),
                                            input.pts, input.key, &decoded);
    const std::shared_ptr<void> lease(decoded.lease, nexdesk_mf_decoded_release);
    if (result != NEXDESK_DECODE_FRAME || !decoded.lease || decoded.timestamp_us != input.pts ||
        decoded.width != kWidth || decoded.height != kHeight ||
        bool(decoded.texture) != expect_texture) {
      std::printf("unexpected decode result=%d dxgi=%d size=%ux%u pts=%lld expected=%lld\n",
                  result, decoded.texture != nullptr, decoded.width, decoded.height,
                  decoded.timestamp_us, input.pts);
      return false;
    }
    uint32_t copy_us = 0;
    if (decoded.texture) {
      const NexDeskD3D11RenderFrame frame{decoded.texture, decoded.subresource, decoded.x,
          decoded.y, decoded.width, decoded.height, 100, 0};
      if (!gpu->submit(frame, kWidth, kHeight, lease, uint32_t(color_space))) return false;
    } else {
      const auto before_copy = Clock::now();
      if (!nexdesk_mf_decoded_copy_nv12(lease.get(), nv12.data(), nv12.size())) return false;
      copy_us = Elapsed(before_copy);
      const NexDeskRenderFrame frame{{nv12.data(), nv12.data() + size_t(kWidth) * kHeight, nullptr},
          {kWidth, kWidth, 0}, kWidth, kHeight, 1, 100, 0};
      if (!gpu->submit(frame, kWidth, kHeight, uint32_t(color_space))) return false;
    }
    uint32_t render_us = 0;
    if (WaitForSingleObject(ready.get(), 1000) != WAIT_OBJECT_0 ||
        !gpu->collect(render_us) || !gpu->texture()) return false;
    results.push_back({decoded.decode_us, copy_us, render_us, Elapsed(started), gpu->used_gpu_copy()});
  }
  // Validate shared handle import and color on a separate D3D11 consumer.
  // This test-only readback is outside every timed interval.
  return gpu->texture() && ImportedColors(adapter, *gpu->texture(), chart_error);
}

bool FallbackFixture(const char* path) {
  std::ifstream fixture(path, std::ios::binary);
  const std::vector<uint8_t> bytes((std::istreambuf_iterator<char>(fixture)), {});
  if (bytes.empty() || nexdesk_mf_decode_open(0, kWidth, kHeight, kFps, nullptr, 0) ||
      nexdesk_mf_decode_open(NEXDESK_DECODE_H264, kWidth, kHeight + 1, kFps, nullptr, 0)) return false;
  const std::unique_ptr<void, decltype(&nexdesk_mf_decode_close)> cpu(
      nexdesk_mf_decode_open(NEXDESK_DECODE_H264, kWidth, kHeight, kFps, nullptr, 0),
      nexdesk_mf_decode_close);
  if (!cpu) {
    std::puts("Software fixture skipped: Windows Media Foundation H.264 decoder unavailable.");
    return true;
  }
  NexDeskDecodedNv12 decoded{};
  if (nexdesk_mf_decode_push(cpu.get(), bytes.data(), bytes.size(), 123, 0, &decoded) !=
      NEXDESK_DECODE_NEEDS_KEY_FRAME || decoded.lease) return false;
  const auto status = nexdesk_mf_decode_push(cpu.get(), bytes.data(), bytes.size(), 123, 1, &decoded);
  const std::unique_ptr<void, decltype(&nexdesk_mf_decoded_release)> lease(
      decoded.lease, nexdesk_mf_decoded_release);
  std::vector<uint8_t> nv12(kNv12Size);
  return status == NEXDESK_DECODE_FRAME && decoded.timestamp_us == 123 && !decoded.texture &&
      decoded.width == kWidth && decoded.height == kHeight &&
      !nexdesk_mf_decoded_copy_nv12(lease.get(), nv12.data(), nv12.size() - 1) &&
      nexdesk_mf_decoded_copy_nv12(lease.get(), nv12.data(), nv12.size());
}

bool ColorChart(IDXGIAdapter* adapter, const std::shared_ptr<PreviewDevice>& preview) {
  for (const auto requested : {VideoColorSpace::Bt601Studio, VideoColorSpace::Bt709Full}) {
    EncodedFixture chart;
    if (!Generate(adapter, 4, requested, false, PaintChart, chart)) {
      std::puts("Color chart hardware encode failed.");
      return false;
    }
    std::vector<Result> gpu, cpu;
    int gpu_error = 0, cpu_error = 0;
    if (!Run(adapter, preview, preview->video_device(), true, true, chart.frames, gpu,
             chart.color_space, &gpu_error) ||
        !Run(adapter, preview, nullptr, false, false, chart.frames, cpu,
             chart.color_space, &cpu_error)) return false;
    const bool full_range = chart.color_space == VideoColorSpace::Bt709Full;
    std::printf("Color chart requested=%s actual=%s max_rgb_error GPU=%d CPU-upload=%d\n",
        requested == VideoColorSpace::Bt709Full ? "BT.709 full" : "BT.601 studio",
        full_range ? "BT.709 full" : "BT.601 studio", gpu_error, cpu_error);
    if (full_range && (gpu_error > 2 || cpu_error > 2)) return false;
  }
  return true;
}

std::vector<uint32_t> ScrollPage(bool dense) {
  // Small bitmap digits at native resolution. Every row has different words
  // and gaps, so a 48 px move never reproduces the same input image.
  constexpr uint8_t digits[][7]{
      {14, 17, 19, 21, 25, 17, 14}, {4, 12, 4, 4, 4, 4, 14},
      {14, 17, 1, 2, 4, 8, 31}, {30, 1, 1, 14, 1, 1, 30},
      {2, 6, 10, 18, 31, 2, 2}, {31, 16, 16, 30, 1, 1, 30},
      {14, 16, 16, 30, 17, 17, 14}, {31, 1, 2, 4, 8, 8, 8},
      {14, 17, 17, 14, 17, 17, 14}, {14, 17, 17, 15, 1, 1, 14},
  };
  constexpr unsigned height = kHeight + kScrollPixels * kScrollFrames;
  std::vector<uint32_t> page(size_t(kWidth) * height, 0xfff8f8f8);
  uint32_t seed = 1;
  for (unsigned y = 8; y + 7 < height; y += dense ? 11 : 16) {
    for (unsigned x = 20; x + 16 < kWidth; x += 6) {
      seed ^= seed << 13;
      seed ^= seed >> 17;
      seed ^= seed << 5;
      if (seed % 7 == 0) continue;
      // Normal editor-sized text blocks, with columns and blank lines
      // between paragraphs. The dense variant exercises the VBV fallback.
      if (!dense && ((x % 480) > 365 || (y / 16) % 9 == 8 ||
                     ((y / 16) % 9 == 7 && x % 480 > 175))) continue;
      const auto& digit = digits[(seed >> 8) % std::size(digits)];
      for (unsigned row = 0; row < std::size(digit); ++row)
        for (unsigned col = 0; col < 5; ++col)
          if (digit[row] & (16 >> col)) page[size_t(y + row) * kWidth + x + col] = 0xff181818;
    }
  }
  return page;
}

unsigned ScrollOffset(unsigned frame) {
  return frame < kStillFrames ? 0 : (frame - kStillFrames + 1) * kScrollPixels;
}

struct Clarity {
  double psnr, edge_error;
};

Clarity MeasureClarity(const uint32_t* reference, const uint8_t* decoded) {
  const auto luma = [](uint32_t gray) { return 16 + (int(gray & 255) * 219 + 127) / 255; };
  uint64_t squared = 0, edge_error = 0;
  size_t edges = 0;
  for (size_t i = 0; i < kLumaSize; ++i) {
    const int expected = luma(reference[i]);
    const int error = int(decoded[i]) - expected;
    squared += uint64_t(error * error);
    const auto measure_edge = [&](size_t neighbor) {
      const int gradient = expected - luma(reference[neighbor]);
      if (std::abs(gradient) < 32) return;
      edge_error += uint64_t(std::abs(int(decoded[i]) - int(decoded[neighbor]) - gradient));
      ++edges;
    };
    if (i % kWidth) measure_edge(i - 1);
    if (i >= kWidth) measure_edge(i - kWidth);
  }
  return {10 * std::log10(219.0 * 219 * kLumaSize / double(std::max(uint64_t{1}, squared))),
          double(edge_error) / double(edges)};
}

template <typename T>
T Percentile(std::vector<T>& values, size_t percent) {
  std::sort(values.begin(), values.end());
  return values[(values.size() * percent + 99) / 100 - 1];
}

bool ScrollBenchmark(IDXGIAdapter* adapter, ID3D11Device* decoder_device, std::ostream& csv,
                     unsigned fps, bool dense) {
  const auto page = ScrollPage(dense);
  const char* scenario = dense ? "dense" : "editor";
  for (const bool prefer_vbr : {false, true}) {
    EncodedFixture fixture;
    const auto paint = [&](unsigned frame, std::vector<uint32_t>&) {
      return page.data() + size_t(ScrollOffset(frame)) * kWidth;
    };
    if (!Generate(adapter, kStillFrames + kScrollFrames, VideoColorSpace::Bt601Studio,
                  prefer_vbr, paint, fixture, fps, true)) return false;
    const std::unique_ptr<void, decltype(&nexdesk_mf_decode_close)> decoder(
        nexdesk_mf_decode_open(NEXDESK_DECODE_H264, kWidth, kHeight, fps, decoder_device, true),
        nexdesk_mf_decode_close);
    if (!decoder) return false;
    const char* requested = prefer_vbr ? "peak_vbr" : "cbr";
    std::vector<uint8_t> nv12(kNv12Size);
    std::vector<double> psnr, edges;
    std::vector<uint32_t> timings;
    size_t total_bytes = 0;
    for (unsigned i = 0; i < fixture.frames.size(); ++i) {
      const auto& frame = fixture.frames[i];
      NexDeskDecodedNv12 decoded{};
      const int result = nexdesk_mf_decode_push(decoder.get(), frame.bytes.data(), frame.bytes.size(),
                                              frame.pts, frame.key, &decoded);
      const std::unique_ptr<void, decltype(&nexdesk_mf_decoded_release)> lease(
          decoded.lease, nexdesk_mf_decoded_release);
      if (result != NEXDESK_DECODE_FRAME || decoded.timestamp_us != frame.pts || !decoded.texture ||
          !nexdesk_mf_decoded_copy_nv12(lease.get(), nv12.data(), nv12.size())) return false;
      const unsigned offset = ScrollOffset(i);
      const auto score = MeasureClarity(page.data() + size_t(offset) * kWidth, nv12.data());
      const bool vbr = fixture.peak_vbr && i < fixture.cbr_at.value_or(UINT_MAX);
      csv << scenario << ',' << fps << ',' << requested << ',' << (vbr ? "peak_vbr" : "cbr")
          << ',' << i << ',' << offset << ',' << frame.bytes.size() << ',' << frame.encode_us
          << ',' << decoded.decode_us << ',' << score.psnr << ',' << score.edge_error << '\n';
      if (i >= kStillFrames) {
        psnr.push_back(score.psnr);
        edges.push_back(score.edge_error);
        timings.push_back(frame.encode_us);
        total_bytes += frame.bytes.size();
      }
    }
    std::printf("Scroll %s at %u FPS, requested %s, actual %s (%zu frames): luma PSNR P5/P50=%.2f/%.2f dB, "
        "edge error P50/P95=%.2f/%.2f, encode P50/P95=%u/%u us, %.2f Mbps.\n",
        scenario, fps, requested, fixture.cbr_at ? "peak_vbr->cbr" : fixture.peak_vbr ? "peak_vbr" : "cbr",
        timings.size(), Percentile(psnr, 5), Percentile(psnr, 50),
        Percentile(edges, 50), Percentile(edges, 95), Percentile(timings, 50), Percentile(timings, 95),
        double(total_bytes) * 8 * fps / kScrollFrames / 1'000'000);
    if (fixture.cbr_at) std::printf("VBV fallback restarted CBR with IDR at frame %u.\n", *fixture.cbr_at);
  }
  return bool(csv);
}

void Metrics(std::ostream& csv, const char* mode, const std::vector<AccessUnit>& frames,
             const std::vector<Result>& results) {
  std::array<std::vector<uint32_t>, 4> samples;
  unsigned copies = 0;
  for (size_t i = kWarmup; i < results.size(); ++i) {
    const auto& sample = results[i];
    const auto encode = frames[i].encode_us;
    copies += sample.gpu_copy;
    csv << mode << ',' << (i - kWarmup) << ',' << encode << ',' << sample.decode_us << ','
        << sample.cpu_copy_us << ',' << sample.render_us << ',' << sample.receive_to_surface_us
        << ',' << encode + sample.receive_to_surface_us << ',' << sample.gpu_copy << '\n';
    samples[0].push_back(sample.decode_us);
    samples[1].push_back(sample.render_us);
    samples[2].push_back(sample.receive_to_surface_us);
    samples[3].push_back(encode + sample.receive_to_surface_us);
  }
  std::printf("%s %zu frames, GPU copies=%u", mode, samples[0].size(), copies);
  const char* labels[] = {"decode_us", "shader_gpu_us", "receive_to_surface_us",
                          "encode_plus_receive_us"};
  for (size_t i = 0; i < samples.size(); ++i) {
    auto& values = samples[i];
    std::sort(values.begin(), values.end());
    const auto p = [&](size_t percent) { return values[(values.size() * percent + 99) / 100 - 1]; };
    std::printf(" %s=%u/%u", labels[i], p(50), p(95));
  }
  std::printf(" first_access_unit_to_surface_us=%u\n", results[0].receive_to_surface_us);
}
}  // namespace

int main(int argc, char** argv) {
  if (argc < 3 || !FallbackFixture(argv[1])) {
    std::puts("H.264 input validation or software fallback failed.");
    return 1;
  }
  ComPtr<IDXGIFactory1> dxgi;
  if (FAILED(CreateDXGIFactory1(IID_PPV_ARGS(&dxgi)))) return 1;
  for (UINT i = 0;; ++i) {
    ComPtr<IDXGIAdapter1> adapter;
    if (FAILED(dxgi->EnumAdapters1(i, &adapter))) break;
    const auto preview = PreviewDevice::Create(adapter.Get());
    if (!preview) continue;
    EncodedFixture bars;
    if (!Generate(adapter.Get(), kWarmup + kSamples, VideoColorSpace::Bt601Studio,
                  false, PaintBars, bars)) continue;
    const auto& frames = bars.frames;
    DXGI_ADAPTER_DESC1 info{};
    if (FAILED(adapter->GetDesc1(&info))) return 1;
    std::printf("adapter=%ls H.264 profile=%u %ux%u %u fps\n",
                info.Description, bars.profile, kWidth, kHeight, kFps);
    std::vector<Result> cpu, gpu, cross, fallback;
    if (!Run(adapter.Get(), preview, nullptr, false, false, frames, cpu) ||
        !Run(adapter.Get(), preview, preview->video_device(), true, true, frames, gpu)) {
      std::puts("1080p decode-to-render validation failed.");
      return 1;
    }
    // Same LUID but a different D3D device. Only the BGRA surface is shared.
    ComPtr<ID3D11Device> other, no_video;
    ComPtr<ID3D11DeviceContext> immediate;
    const std::vector<AccessUnit> short_run(frames.begin(), frames.begin() + 4);
    if (!CreateCaptureDevice(adapter.Get(), true, &other, &immediate) ||
        !Run(adapter.Get(), preview, other.Get(), true, true, short_run, cross) ||
        !CreateCaptureDevice(adapter.Get(), false, &no_video, &immediate) ||
        !Run(adapter.Get(), preview, no_video.Get(), true, false, short_run, fallback)) {
      std::puts("Cross-device or automatic software fallback failed.");
      return 1;
    }
    std::ofstream csv(argv[2]);
    csv << "mode,frame,encode_us,decode_us,cpu_copy_us,shader_gpu_us,receive_to_surface_us,"
           "encode_plus_receive_us,gpu_copy\n";
    Metrics(csv, "software_upload", frames, cpu);
    Metrics(csv, "d3d11_nv12", frames, gpu);
    std::puts("Same-device, same-adapter cross-device, and automatic software fallback passed.");
    auto scroll = std::filesystem::path(argv[2]);
    scroll.replace_filename("mf-scroll-1080p.csv");
    std::ofstream scroll_csv(scroll);
    scroll_csv << "scenario,fps,requested_rate_control,actual_rate_control,frame,offset_px,bytes,"
                  "encode_us,decode_us,luma_psnr_db,edge_error\n";
    return csv && ColorChart(adapter.Get(), preview) &&
        ScrollBenchmark(adapter.Get(), preview->video_device(), scroll_csv, 60, false) &&
        ScrollBenchmark(adapter.Get(), preview->video_device(), scroll_csv, 100, false) &&
        ScrollBenchmark(adapter.Get(), preview->video_device(), scroll_csv, 60, true) ? 0 : 1;
  }
  std::puts("GPU decode benchmark skipped: no compatible 1080p hardware encoder/device.");
  return argc > 3 ? 1 : 0;
}
