#include "gpu_preview.h"

#include <d3dcompiler.h>

#include <algorithm>
#include <utility>

#include "video_shader.h"

namespace nexdesk {
namespace {
using Microsoft::WRL::ComPtr;

struct Constants {
  float width, height, sharpness;
  uint32_t layout;
  uint32_t scale, padding[3];
};

D3D11_TEXTURE2D_DESC Texture(UINT width, UINT height, DXGI_FORMAT format, UINT flags) {
  D3D11_TEXTURE2D_DESC desc{};
  desc.Width = width;
  desc.Height = height;
  desc.Format = format;
  desc.BindFlags = flags;
  desc.MipLevels = desc.ArraySize = desc.SampleDesc.Count = 1;
  return desc;
}

bool valid(UINT width, UINT height) {
  return width && height && width <= 4096 && height <= 4096 && width * height <= 4096 * 2304;
}
}  // namespace

std::shared_ptr<PreviewDevice> PreviewDevice::Create(IDXGIAdapter* adapter) {
  DXGI_ADAPTER_DESC desc{};
  if (!adapter || FAILED(adapter->GetDesc(&desc)) || desc.VendorId == 0x1414) return nullptr;
  auto preview = std::make_shared<PreviewDevice>();
  ComPtr<ID3D11Device> device;
  ComPtr<ID3D11DeviceContext> context;
  const D3D_FEATURE_LEVEL levels[] = {D3D_FEATURE_LEVEL_11_1, D3D_FEATURE_LEVEL_11_0};
  if (FAILED(D3D11CreateDevice(adapter, D3D_DRIVER_TYPE_UNKNOWN, nullptr,
      D3D11_CREATE_DEVICE_BGRA_SUPPORT, levels, ARRAYSIZE(levels), D3D11_SDK_VERSION,
      &device, nullptr, &context)) || FAILED(device.As(&preview->device_)) ||
      FAILED(context.As(&preview->context_))) return nullptr;
  ComPtr<ID3DBlob> vertex, pixel;
  if (FAILED(D3DCompile(kVideoShader, sizeof(kVideoShader) - 1, nullptr, nullptr, nullptr,
      "VS", "vs_5_0", 0, 0, &vertex, nullptr)) ||
      FAILED(D3DCompile(kVideoShader, sizeof(kVideoShader) - 1, nullptr, nullptr, nullptr,
      "PS", "ps_5_0", 0, 0, &pixel, nullptr)) ||
      FAILED(device->CreateVertexShader(vertex->GetBufferPointer(), vertex->GetBufferSize(),
                                       nullptr, &preview->vertex_)) ||
      FAILED(device->CreatePixelShader(pixel->GetBufferPointer(), pixel->GetBufferSize(),
                                      nullptr, &preview->pixel_))) return nullptr;
  D3D11_SAMPLER_DESC sampler{};
  sampler.Filter = D3D11_FILTER_MIN_MAG_LINEAR_MIP_POINT;
  sampler.AddressU = sampler.AddressV = sampler.AddressW = D3D11_TEXTURE_ADDRESS_CLAMP;
  sampler.MaxAnisotropy = 1;
  sampler.ComparisonFunc = D3D11_COMPARISON_NEVER;
  sampler.MaxLOD = D3D11_FLOAT32_MAX;
  D3D11_BUFFER_DESC constants{};
  constants.ByteWidth = sizeof(Constants);
  constants.BindFlags = D3D11_BIND_CONSTANT_BUFFER;
  if (FAILED(device->CreateSamplerState(&sampler, &preview->sampler_)) ||
      FAILED(device->CreateBuffer(&constants, nullptr, &preview->constants_))) return nullptr;
  return preview;
}

GpuPreview::GpuPreview(std::shared_ptr<PreviewDevice> device, HWND window, UINT ready,
                       uint64_t viewer, uint32_t generation)
    : device_(std::move(device)), window_(window), ready_(ready), viewer_(viewer),
      generation_(generation) {}

std::unique_ptr<GpuPreview> GpuPreview::Create(std::shared_ptr<PreviewDevice> device,
                                              HWND window, UINT ready, uint64_t viewer, uint32_t generation) {
  if (!device) return nullptr;
  auto preview = std::unique_ptr<GpuPreview>(new GpuPreview(std::move(device), window, ready, viewer, generation));
  if (FAILED(preview->device_->device_->CreateFence(
      0, D3D11_FENCE_FLAG_NONE, IID_PPV_ARGS(&preview->fence_)))) return nullptr;
  preview->event_ = CreateEventW(nullptr, FALSE, FALSE, nullptr);
  preview->wait_ = CreateThreadpoolWait(Ready, preview.get(), nullptr);
  if (!preview->event_ || !preview->wait_) return nullptr;
  const D3D11_QUERY_DESC disjoint{D3D11_QUERY_TIMESTAMP_DISJOINT, 0};
  const D3D11_QUERY_DESC tick{D3D11_QUERY_TIMESTAMP, 0};
  if (FAILED(preview->device_->device_->CreateQuery(&disjoint, &preview->timing_)) ||
      FAILED(preview->device_->device_->CreateQuery(&tick, &preview->start_)) ||
      FAILED(preview->device_->device_->CreateQuery(&tick, &preview->end_))) {
    preview->timing_.Reset();
  }
  return preview;
}

GpuPreview::~GpuPreview() {
  if (wait_) {
    SetThreadpoolWait(wait_, nullptr, nullptr);
    WaitForThreadpoolWaitCallbacks(wait_, TRUE);
    CloseThreadpoolWait(wait_);
  }
  // The kernel keeps a reference to this event after SetEventOnCompletion.
  if (event_) CloseHandle(event_);
}

void CALLBACK GpuPreview::Ready(PTP_CALLBACK_INSTANCE, void* context, PTP_WAIT, TP_WAIT_RESULT result) {
  const auto* preview = static_cast<GpuPreview*>(context);
  PostMessageW(preview->window_, preview->ready_, static_cast<WPARAM>(preview->viewer_),
               (static_cast<LPARAM>(preview->generation_) << 2) | (result == WAIT_TIMEOUT ? 2 : 1));
}

bool GpuPreview::planes(const NexDeskRenderFrame& frame) {
  const UINT cw = frame.layout == 3 ? frame.width : (frame.width + 1) / 2;
  const UINT ch = frame.layout == 3 || frame.layout == 4 ? frame.height : (frame.height + 1) / 2;
  const DXGI_FORMAT primary = frame.layout == 0 ? DXGI_FORMAT_R8G8B8A8_UNORM : DXGI_FORMAT_R8_UNORM;
  const DXGI_FORMAT secondary = frame.layout == 1 ? DXGI_FORMAT_R8G8_UNORM : DXGI_FORMAT_R8_UNORM;
  const UINT count = frame.layout == 0 ? 1 : frame.layout == 1 ? 2 : 3;
  if (frame.width != width_ || frame.height != height_ || frame.layout != layout_) {
    width_ = frame.width;
    height_ = frame.height;
    layout_ = frame.layout;
    planes_ = {};
    views_ = {};
  }
  for (UINT i = 0; i < count; ++i) {
    const UINT width = i == 0 ? width_ : cw;
    const UINT height = i == 0 ? height_ : ch;
    const UINT row = width * (layout_ == 0 ? 4 : layout_ == 1 && i == 1 ? 2 : 1);
    if (!frame.planes[i] || frame.strides[i] < row || frame.strides[i] > 65536) return false;
    if (!planes_[i]) {
      const auto desc = Texture(width, height, i == 0 ? primary : secondary, D3D11_BIND_SHADER_RESOURCE);
      if (FAILED(device_->device_->CreateTexture2D(&desc, nullptr, &planes_[i])) ||
          FAILED(device_->device_->CreateShaderResourceView(planes_[i].Get(), nullptr, &views_[i]))) {
        return false;
      }
    }
    device_->context_->UpdateSubresource(planes_[i].Get(), 0, nullptr, frame.planes[i],
                                         frame.strides[i], 0);
  }
  return true;
}

bool GpuPreview::submit(const NexDeskRenderFrame& frame, UINT width, UINT height) {
  if (!valid(frame.width, frame.height) || frame.layout > 4 || pending() || failed()) return false;
  if (!valid(width, height)) {
    width = frame.width;
    height = frame.height;
  }
  auto desc = Texture(width, height, DXGI_FORMAT_B8G8R8A8_UNORM,
                      D3D11_BIND_RENDER_TARGET | D3D11_BIND_SHADER_RESOURCE);
  // Each exported surface is immutable after its fence. Flutter's descriptor
  // release callback is an import acknowledgement, not a GPU consumption fence.
  desc.MiscFlags = D3D11_RESOURCE_MISC_SHARED;
  ComPtr<ID3D11Texture2D> output;
  ComPtr<ID3D11RenderTargetView> target;
  ComPtr<IDXGIResource> resource;
  HANDLE handle = nullptr;
  if (FAILED(device_->device_->CreateTexture2D(&desc, nullptr, &output)) ||
      FAILED(device_->device_->CreateRenderTargetView(output.Get(), nullptr, &target)) ||
      FAILED(output.As(&resource)) || FAILED(resource->GetSharedHandle(&handle)) || !handle) return false;

  // Creating resources only needs the thread-safe device. Serialize the
  // immediate-context commands so other previews need not wait for allocation.
  const std::scoped_lock lock(device_->commands_);
  auto* context = device_->context_.Get();
  if (!planes(frame)) return false;
  if (timing_) {
    context->Begin(timing_.Get());
    context->End(start_.Get());
  }
  const Constants constants{float(frame.width), float(frame.height),
      (float(std::min(frame.sharpness, 300u)) - 100.f) / 200.f, frame.layout,
      (frame.width != width || frame.height != height) ? 1u : 0u, {}};
  context->UpdateSubresource(device_->constants_.Get(), 0, nullptr, &constants, 0, 0);
  ID3D11ShaderResourceView* views[] = {views_[0].Get(), views_[1].Get(), views_[2].Get()};
  context->PSSetShaderResources(0, ARRAYSIZE(views), views);
  context->PSSetSamplers(0, 1, device_->sampler_.GetAddressOf());
  context->PSSetConstantBuffers(0, 1, device_->constants_.GetAddressOf());
  context->IASetPrimitiveTopology(D3D11_PRIMITIVE_TOPOLOGY_TRIANGLELIST);
  context->VSSetShader(device_->vertex_.Get(), nullptr, 0);
  context->PSSetShader(device_->pixel_.Get(), nullptr, 0);
  const D3D11_VIEWPORT pixels{0, 0, float(width), float(height), 0, 1};
  context->RSSetViewports(1, &pixels);
  context->OMSetRenderTargets(1, target.GetAddressOf(), nullptr);
  context->Draw(3, 0);
  context->OMSetRenderTargets(0, nullptr, nullptr);
  ID3D11ShaderResourceView* unbind[3]{};
  context->PSSetShaderResources(0, ARRAYSIZE(unbind), unbind);
  if (timing_) {
    context->End(end_.Get());
    context->End(timing_.Get());
  }
  ++submitted_;
  if (FAILED(context->Signal(fence_.Get(), submitted_)) ||
      FAILED(fence_->SetEventOnCompletion(submitted_, event_))) return false;
  pending_ = std::move(output);
  pending_size_ = {LONG(width), LONG(height)};
  pending_handle_ = handle;
  LARGE_INTEGER relative{};
  relative.QuadPart = -5'000'000;  // Fall back if the render fence does not signal within 500 ms.
  FILETIME timeout{relative.LowPart, static_cast<DWORD>(relative.HighPart)};
  SetThreadpoolWait(wait_, event_, &timeout);
  context->Flush();
  return true;
}

bool GpuPreview::collect(uint32_t& render_us) {
  if (!pending() || failed() || fence_->GetCompletedValue() < submitted_) return false;
  front_ = std::move(pending_);
  descriptor_.struct_size = sizeof(descriptor_);
  descriptor_.handle = pending_handle_;
  descriptor_.width = descriptor_.visible_width = pending_size_.cx;
  descriptor_.height = descriptor_.visible_height = pending_size_.cy;
  descriptor_.format = kFlutterDesktopPixelFormatBGRA8888;
  render_us = 0;
  if (timing_) {
    const std::scoped_lock lock(device_->commands_);
    D3D11_QUERY_DATA_TIMESTAMP_DISJOINT timing{};
    UINT64 start = 0, end = 0;
    auto* context = device_->context_.Get();
    if (context->GetData(timing_.Get(), &timing, sizeof(timing), D3D11_ASYNC_GETDATA_DONOTFLUSH) == S_OK &&
        !timing.Disjoint && timing.Frequency &&
        context->GetData(start_.Get(), &start, sizeof(start), D3D11_ASYNC_GETDATA_DONOTFLUSH) == S_OK &&
        context->GetData(end_.Get(), &end, sizeof(end), D3D11_ASYNC_GETDATA_DONOTFLUSH) == S_OK &&
        end > start) {
      const double elapsed = double(end - start) * 1e6 / double(timing.Frequency);
      if (elapsed < 1e6) render_us = std::max(1u, uint32_t(elapsed));
    }
  }
  return true;
}

bool GpuPreview::failed() const {
  return FAILED(device_->device_->GetDeviceRemovedReason());
}
}  // namespace nexdesk
