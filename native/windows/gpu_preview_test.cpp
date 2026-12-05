#include "../../apps/desktop/windows/runner/gpu_preview.h"
#include "../../apps/desktop/windows/runner/video_shader.h"
#include "video_test_chart.h"
#include <d3dcompiler.h>
#include <dxgi1_2.h>
#include <cstdio>

using Microsoft::WRL::ComPtr;
using nexdesk::GpuPreview;
using nexdesk::PreviewDevice;

bool ShadersCompile() {
  for (const auto* entry : {"VS", "PS"}) {
    ComPtr<ID3DBlob> code, error;
    if (FAILED(D3DCompile(nexdesk::kVideoShader, sizeof(nexdesk::kVideoShader) - 1,
        "video_shader", nullptr, nullptr, entry, entry[0] == 'V' ? "vs_5_0" : "ps_5_0",
        0, 0, &code, &error))) {
      if (error) std::puts(static_cast<const char*>(error->GetBufferPointer()));
      return false;
    }
  }
  return true;
}

bool ImportedPixels(IDXGIAdapter* adapter, const FlutterDesktopGpuSurfaceDescriptor& texture,
                    bool color_stripes, int* chart_error = nullptr) {
  ComPtr<ID3D11Device> reader;
  ComPtr<ID3D11DeviceContext> context;
  ComPtr<ID3D11Texture2D> imported, staging;
  if (FAILED(D3D11CreateDevice(adapter, D3D_DRIVER_TYPE_UNKNOWN, nullptr,
      D3D11_CREATE_DEVICE_BGRA_SUPPORT, nullptr, 0, D3D11_SDK_VERSION, &reader, nullptr, &context)) ||
      FAILED(reader->OpenSharedResource(texture.handle, IID_PPV_ARGS(&imported)))) return false;
  D3D11_TEXTURE2D_DESC desc{};
  imported->GetDesc(&desc);
  if (desc.Width != texture.width || desc.Height != texture.height ||
      desc.Format != DXGI_FORMAT_B8G8R8A8_UNORM) return false;
  desc.BindFlags = desc.MiscFlags = 0;
  desc.Usage = D3D11_USAGE_STAGING;
  desc.CPUAccessFlags = D3D11_CPU_ACCESS_READ;
  if (FAILED(reader->CreateTexture2D(&desc, nullptr, &staging))) return false;
  context->CopyResource(staging.Get(), imported.Get());
  D3D11_MAPPED_SUBRESOURCE mapped{};
  if (FAILED(context->Map(staging.Get(), 0, D3D11_MAP_READ, 0, &mapped))) return false;
  const auto* row = static_cast<const uint8_t*>(mapped.pData);
  const auto edges_match = [&](const uint8_t* left) {
    const auto* right = left + (texture.width - 1) * 4;
    return color_stripes
        ? left[2] > left[0] + 75 && right[0] > right[2] + 75
        : left[0] < 4 && left[1] < 4 && left[2] < 4 &&
            right[0] > 251 && right[1] > 251 && right[2] > 251;
  };
  bool passed = edges_match(row) && edges_match(row + mapped.RowPitch * (texture.height - 1));
  if (chart_error) {
    const auto* center = row + mapped.RowPitch * (texture.height / 2);
    for (size_t i = 0; i < kColorChips.size(); ++i) {
      const auto x = (2 * i + 1) * texture.width / (2 * kColorChips.size());
      *chart_error = std::max(*chart_error, ChipError(center + x * 4, kColorChips[i]));
    }
    passed = *chart_error <= 2;
  }
  context->Unmap(staging.Get(), 0);
  return passed;
}

bool FullRange(IDXGIAdapter* adapter, const std::shared_ptr<PreviewDevice>& device) {
  constexpr UINT kChipWidth = 16, kHeight = 16, kWidth = kChipWidth * UINT(kColorChips.size());
  std::array<uint8_t, kWidth * kHeight> luma{};
  std::array<uint8_t, kWidth * kHeight / 2> chroma{};
  for (UINT y = 0; y < kHeight; ++y) {
    for (UINT x = 0; x < kWidth; x += 2) {
      const auto& chip = kColorChips[x / kChipWidth].yuv709;
      luma[y * kWidth + x] = luma[y * kWidth + x + 1] = chip[0];
      if (y < kHeight / 2) {
        chroma[y * kWidth + x] = chip[1];
        chroma[y * kWidth + x + 1] = chip[2];
      }
    }
  }
  const std::unique_ptr<void, decltype(&CloseHandle)> ready(
      CreateEventW(nullptr, FALSE, FALSE, nullptr), CloseHandle);
  auto renderer = GpuPreview::Create(device, [](void* event, bool completed) {
    if (completed) SetEvent(event);
  }, ready.get());
  const NexDeskRenderFrame frame{{luma.data(), chroma.data(), nullptr}, {kWidth, kWidth, 0},
                                 kWidth, kHeight, 1, 100, 1};
  uint32_t elapsed = 0;
  if (!ready || !renderer || !renderer->submit(frame, kWidth, kHeight, NEXDESK_VIDEO_BT709_FULL) ||
      WaitForSingleObject(ready.get(), 1000) != WAIT_OBJECT_0 || !renderer->collect(elapsed) ||
      !renderer->texture()) return false;
  int error = 0;
  const bool passed = ImportedPixels(adapter, *renderer->texture(), false, &error);
  std::printf("Full-range BT.709 shader color chart: maximum BGRA channel error=%d.\n", error);
  return passed;
}

bool Preview(IDXGIAdapter* adapter, const std::shared_ptr<PreviewDevice>& device) {
  const std::unique_ptr<void, decltype(&CloseHandle)> ready(
      CreateEventW(nullptr, FALSE, FALSE, nullptr), CloseHandle);
  auto renderer = GpuPreview::Create(device, [](void* event, bool completed) {
    if (completed) SetEvent(event);
  }, ready.get());
  if (!ready || !renderer) return false;
  uint8_t luma[8] = {16, 16, 235, 235, 16, 16, 235, 235};
  const uint8_t neutral[4] = {128, 128, 128, 128};
  const uint8_t blue[8] = {96, 96, 160, 160, 96, 96, 160, 160};
  const uint8_t red[8] = {160, 160, 96, 96, 160, 160, 96, 96};
  NexDeskRenderFrame frame{{luma, neutral, nullptr}, {4, 4, 0}, 4, 2, 1, 100, 1};
  ComPtr<ID3D11Texture2D> first_surface;
  FlutterDesktopGpuSurfaceDescriptor first_descriptor{};
  for (bool stripes : {false, true}) {
    if (stripes) {
      for (auto& y : luma) y = 128;
      frame = {{luma, blue, red}, {4, 4, 4}, 4, 2, 3, 200, 2};
    }
    const UINT width = stripes ? 12 : 8;
    const UINT height = stripes ? 6 : 4;
    if (!renderer->submit(frame, width, height)) return false;
    uint32_t elapsed = 0;
    if (WaitForSingleObject(ready.get(), 1000) != WAIT_OBJECT_0 ||
        !renderer->collect(elapsed) || renderer->collect(elapsed)) return false;
    const auto* texture = renderer->texture();
    if (renderer->pending() || !texture || texture->width != width || texture->height != height ||
        texture->handle == first_descriptor.handle || !ImportedPixels(adapter, *texture, stripes)) return false;
    if (!first_surface) {
      first_surface = renderer->surface();
      first_descriptor = *texture;
    }
    std::printf("Shared %s -> BGRA texture import passed (%u GPU us).\n", stripes ? "I444" : "NV12", elapsed);
  }
  // Flutter can still sample the first immutable surface after a later resize.
  return ImportedPixels(adapter, first_descriptor, false);
}

bool DecoderArray(IDXGIAdapter* adapter, const std::shared_ptr<PreviewDevice>& device) {
  const std::unique_ptr<void, decltype(&CloseHandle)> ready(
      CreateEventW(nullptr, FALSE, FALSE, nullptr), CloseHandle);
  auto renderer = GpuPreview::Create(device, [](void* event, bool completed) {
    if (completed) SetEvent(event);
  }, ready.get());
  if (!ready || !renderer) return false;
  auto* d3d = device->video_device();
  D3D11_TEXTURE2D_DESC desc{};
  desc.Width = 8;
  desc.Height = 6;
  desc.MipLevels = desc.SampleDesc.Count = 1;
  desc.ArraySize = 2;
  desc.Format = DXGI_FORMAT_NV12;
  std::array<uint8_t, 72> first{}, second{};
  first.fill(128);
  second.fill(128);
  for (size_t row : {2, 3}) {
    second[row * 8 + 2] = second[row * 8 + 3] = 16;
    second[row * 8 + 4] = second[row * 8 + 5] = 235;
  }
  const D3D11_SUBRESOURCE_DATA slices[] = {{first.data(), 8, 0}, {second.data(), 8, 0}};
  for (const UINT bind : {UINT(D3D11_BIND_SHADER_RESOURCE), 0u}) {
    desc.BindFlags = bind;
    ComPtr<ID3D11Texture2D> array;
    if (FAILED(d3d->CreateTexture2D(&desc, slices, &array))) {
      if (bind == 0) {
        std::puts("Native NV12 array test skipped: driver cannot create the fixture.");
        return true;
      }
      continue;
    }
    unsigned releases = 0;
    std::shared_ptr<void> lease(array.Get(), [&releases, retained = array](void*) { ++releases; });
    const NexDeskD3D11RenderFrame invalid{array.Get(), 2, 2, 2, 4, 2, 100, 1};
    const NexDeskD3D11RenderFrame frame{array.Get(), 1, 2, 2, 4, 2, 100, 1};
    if (renderer->submit(invalid, 8, 4, lease) || !renderer->submit(frame, 8, 4, lease)) {
      renderer.reset();
      return false;
    }
    lease.reset();
    uint32_t elapsed = 0;
    if (releases || WaitForSingleObject(ready.get(), 1000) != WAIT_OBJECT_0 ||
        !renderer->collect(elapsed) || releases != 1 || !renderer->texture() ||
        !ImportedPixels(adapter, *renderer->texture(), false) ||
        (bind == 0 && !renderer->used_gpu_copy())) {
      renderer.reset();
      return false;
    }
    std::printf("NV12 array slice and visible crop passed (%s).\n",
                renderer->used_gpu_copy() ? "GPU-only copy" : "direct shader view");
  }
  return true;
}

bool PlanarCrop(IDXGIAdapter* adapter, const std::shared_ptr<PreviewDevice>& device) {
  const std::unique_ptr<void, decltype(&CloseHandle)> ready(
      CreateEventW(nullptr, FALSE, FALSE, nullptr), CloseHandle);
  auto renderer = GpuPreview::Create(device, [](void* event, bool completed) {
    if (completed) SetEvent(event);
  }, ready.get());
  if (!ready || !renderer) return false;

  constexpr UINT coded_width = 8, coded_height = 6, visible_width = 5, visible_height = 3;
  auto planes = std::make_shared<std::array<ComPtr<ID3D11Texture2D>, 3>>();
  D3D11_TEXTURE2D_DESC desc{};
  desc.Width = coded_width;
  desc.Height = coded_height;
  desc.ArraySize = desc.MipLevels = desc.SampleDesc.Count = 1;
  desc.Format = DXGI_FORMAT_R8_UNORM;
  desc.BindFlags = D3D11_BIND_SHADER_RESOURCE;
  for (size_t i = 0; i < planes->size(); ++i) {
    std::array<uint8_t, coded_width * coded_height> pixels;
    pixels.fill(kColorChips[3].yuv709[i]);  // Green padding outside the visible picture.
    for (UINT y = 0; y < visible_height; ++y) {
      for (UINT x = 0; x < visible_width; ++x) {
        pixels[y * coded_width + x] = kColorChips[x < visible_width / 2 ? 0 : 1].yuv709[i];
      }
    }
    const D3D11_SUBRESOURCE_DATA data{pixels.data(), coded_width, 0};
    if (FAILED(device->video_device()->CreateTexture2D(&desc, &data, &(*planes)[i]))) return false;
  }
  const NexDeskD3D11PlanarFrame frame{{(*planes)[0].Get(), (*planes)[1].Get(), (*planes)[2].Get()},
                                     visible_width, visible_height, 100, 1};
  for (const UINT scale : {1u, 2u}) {
    uint32_t elapsed = 0;
    if (!renderer->submit(frame, scale * visible_width, scale * visible_height, planes) ||
        WaitForSingleObject(ready.get(), 1000) != WAIT_OBJECT_0 || !renderer->collect(elapsed) ||
        !renderer->texture() || renderer->used_gpu_copy() ||
        !ImportedPixels(adapter, *renderer->texture(), false)) {
      std::printf("I444 odd visible crop failed at %ux.\n", scale);
      return false;
    }
  }
  std::puts("I444 odd visible crop passed at 1x and 2x (direct shader view).");
  return true;
}

bool UndrawnFrames() {
  nexdesk::PreviewFrameBudget budget;
  for (int frame = 0; frame < 3; ++frame) {
    if (!budget.can_submit()) return false;
    budget.published();
  }
  if (budget.can_submit()) return false;
  budget.consumed();
  return budget.can_submit();
}

bool OutputPool(IDXGIAdapter* adapter, const std::shared_ptr<PreviewDevice>& device) {
  const std::unique_ptr<void, decltype(&CloseHandle)> ready(
      CreateEventW(nullptr, FALSE, FALSE, nullptr), CloseHandle);
  auto renderer = GpuPreview::Create(device, [](void* event, bool completed) {
    if (completed) SetEvent(event);
  }, ready.get());
  if (!ready || !renderer) return false;
  uint8_t luma[8] = {16, 16, 235, 235, 16, 16, 235, 235};
  const uint8_t neutral[4] = {128, 128, 128, 128};
  const NexDeskRenderFrame frame{{luma, neutral, nullptr}, {4, 4, 0}, 4, 2, 1, 100, 1};
  const auto draw = [&] {
    uint32_t elapsed = 0;
    return renderer->submit(frame, 8, 4) && WaitForSingleObject(ready.get(), 1000) == WAIT_OBJECT_0 &&
        renderer->collect(elapsed);
  };
  if (!draw()) return false;
  const auto original = *renderer->texture();
  const ComPtr<ID3D11Texture2D> exported(renderer->surface());
  std::fill(std::begin(luma), std::end(luma), uint8_t{64});
  std::array<ID3D11Texture2D*, 4> prepared{};
  for (unsigned i = 0; i < 16; ++i) {
    if (!draw() || renderer->surface() == exported.Get()) return false;
    if (i < prepared.size()) {
      prepared[i] = renderer->surface();
    } else if (std::find(prepared.begin(), prepared.end(), renderer->surface()) == prepared.end()) {
      return false;
    }
  }
  if (!ImportedPixels(adapter, original, false)) return false;
  std::puts("Unexported GPU surfaces were reused, and the exported surface stayed immutable.");
  return true;
}

int main() {
  if (!UndrawnFrames() || !ShadersCompile() || PreviewDevice::Create(nullptr)) return 1;
  ComPtr<IDXGIFactory1> dxgi;
  if (FAILED(CreateDXGIFactory1(IID_PPV_ARGS(&dxgi)))) return 1;
  for (UINT index = 0;; ++index) {
    ComPtr<IDXGIAdapter1> adapter;
    if (FAILED(dxgi->EnumAdapters1(index, &adapter))) break;
    if (const auto device = PreviewDevice::Create(adapter.Get()))
      return Preview(adapter.Get(), device) && DecoderArray(adapter.Get(), device) &&
          PlanarCrop(adapter.Get(), device) && FullRange(adapter.Get(), device) &&
          OutputPool(adapter.Get(), device) ? 0 : 1;
  }
  std::puts("GPU preview integration skipped: no compatible hardware device.");
  return 0;
}
