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
  uint32_t scale, color_space, padding[2];
  float x, y, extent_x, extent_y;
};
static_assert(sizeof(Constants) == 48);

class ContextLock {
 public:
  explicit ContextLock(ID3D11Multithread* threading) : threading_(threading) {
    threading_->Enter();
  }
  ~ContextLock() { threading_->Leave(); }

 private:
  ID3D11Multithread* threading_;
};

bool AdapterId(ID3D11Device* device, LUID& id) {
  ComPtr<IDXGIDevice> dxgi;
  ComPtr<IDXGIAdapter> adapter;
  DXGI_ADAPTER_DESC desc{};
  if (FAILED(device->QueryInterface(IID_PPV_ARGS(&dxgi))) ||
      FAILED(dxgi->GetAdapter(&adapter)) || FAILED(adapter->GetDesc(&desc)) ||
      desc.VendorId == 0x1414) return false;
  id = desc.AdapterLuid;
  return true;
}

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

struct GpuPreview::NativeInput {
  std::array<ComPtr<ID3D11ShaderResourceView>, 3> planes;
  ID3D11Texture2D* texture = nullptr;
  UINT subresource = 0;
  D3D11_BOX crop{};
  float x = 0, y = 0, extent_x = 1, extent_y = 1;
  bool copy = false;
};

std::shared_ptr<PreviewDevice> PreviewDevice::Create(IDXGIAdapter* adapter) {
  if (!adapter) return nullptr;
  ComPtr<ID3D11Device> device;
  const D3D_FEATURE_LEVEL levels[] = {D3D_FEATURE_LEVEL_11_1, D3D_FEATURE_LEVEL_11_0};
  for (UINT flags : {UINT(D3D11_CREATE_DEVICE_BGRA_SUPPORT | D3D11_CREATE_DEVICE_VIDEO_SUPPORT),
                     UINT(D3D11_CREATE_DEVICE_BGRA_SUPPORT)}) {
    if (SUCCEEDED(D3D11CreateDevice(adapter, D3D_DRIVER_TYPE_UNKNOWN, nullptr, flags,
        levels, ARRAYSIZE(levels), D3D11_SDK_VERSION, &device, nullptr, nullptr))) {
      return FromDevice(device.Get());
    }
  }
  return nullptr;
}

std::shared_ptr<PreviewDevice> PreviewDevice::FromDevice(ID3D11Device* device) {
  auto preview = std::make_shared<PreviewDevice>();
  ComPtr<ID3D11DeviceContext> context;
  device->GetImmediateContext(&context);
  if (!AdapterId(device, preview->adapter_) ||
      FAILED(device->QueryInterface(IID_PPV_ARGS(&preview->device_))) ||
      FAILED(context.As(&preview->context_)) ||
      FAILED(context.As(&preview->threading_))) return nullptr;
  preview->threading_->SetMultithreadProtected(TRUE);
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

GpuPreview::GpuPreview(std::shared_ptr<PreviewDevice> device, Completion completion, void* context)
    : presenter_(std::move(device)), completion_(completion), completion_context_(context) {}

std::unique_ptr<GpuPreview> GpuPreview::Create(std::shared_ptr<PreviewDevice> device,
                                               Completion completion, void* context) {
  if (!device || !completion) return nullptr;
  auto preview = std::unique_ptr<GpuPreview>(new GpuPreview(std::move(device), completion, context));
  preview->event_ = CreateEventW(nullptr, FALSE, FALSE, nullptr);
  preview->wait_ = CreateThreadpoolWait(Ready, preview.get(), nullptr);
  if (!preview->event_ || !preview->wait_ || !preview->use_device(preview->presenter_)) return nullptr;
  return preview;
}

bool GpuPreview::use_device(const std::shared_ptr<PreviewDevice>& device) {
  if (device_ == device) return true;
  ComPtr<ID3D11Fence> fence;
  ComPtr<ID3D11Query> source_done;
  const D3D11_QUERY_DESC retirement{D3D11_QUERY_EVENT, 0};
  if (FAILED(device->device_->CreateFence(0, D3D11_FENCE_FLAG_NONE, IID_PPV_ARGS(&fence))) ||
      FAILED(device->device_->CreateQuery(&retirement, &source_done))) return false;
  device_ = device;
  fence_ = std::move(fence);
  source_done_ = std::move(source_done);
  planes_ = {};
  views_ = {};
  nv12_copy_.Reset();
  timing_.Reset();
  start_.Reset();
  end_.Reset();
  const D3D11_QUERY_DESC disjoint{D3D11_QUERY_TIMESTAMP_DISJOINT, 0};
  const D3D11_QUERY_DESC tick{D3D11_QUERY_TIMESTAMP, 0};
  if (FAILED(device_->device_->CreateQuery(&disjoint, &timing_)) ||
      FAILED(device_->device_->CreateQuery(&tick, &start_)) ||
      FAILED(device_->device_->CreateQuery(&tick, &end_))) {
    timing_.Reset();
  }
  return true;
}

GpuPreview::~GpuPreview() {
  if (wait_) {
    SetThreadpoolWait(wait_, nullptr, nullptr);
    WaitForThreadpoolWaitCallbacks(wait_, TRUE);
    CloseThreadpoolWait(wait_);
  }
  drain_source();
  // The kernel keeps a reference to this event after SetEventOnCompletion.
  if (event_) CloseHandle(event_);
}

void GpuPreview::drain_source() {
  if (!source_lease_) return;
  // If the render wait timed out or registration failed, the MFT must still
  // not recycle the sampled slice. The event query also covers Signal failure.
  // This is teardown only. During normal rendering the completed fence retires
  // the lease in collect().
  while (SUCCEEDED(device_->device_->GetDeviceRemovedReason()) &&
         fence_->GetCompletedValue() < submitted_ &&
         device_->context_->GetData(source_done_.Get(), nullptr, 0,
                                    D3D11_ASYNC_GETDATA_DONOTFLUSH) != S_OK) {
    WaitForSingleObject(event_, 10);
  }
  source_lease_.reset();
}

void CALLBACK GpuPreview::Ready(PTP_CALLBACK_INSTANCE, void* context, PTP_WAIT, TP_WAIT_RESULT result) {
  auto& preview = *static_cast<GpuPreview*>(context);
  const bool completed = result == WAIT_OBJECT_0;
  preview.ready_.store(completed);
  preview.completion_(preview.completion_context_, completed);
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

bool GpuPreview::submit(const NexDeskRenderFrame& frame, UINT width, UINT height, uint32_t color_space) {
  if (!valid(frame.width, frame.height) || frame.layout > 4 || pending() || failed() ||
      !use_device(presenter_)) return false;
  return draw(frame.width, frame.height, frame.layout, frame.sharpness, color_space,
              width, height, &frame, nullptr, {});
}

bool GpuPreview::use_source(ID3D11Device* owner) {
  if (owner == presenter_->video_device()) return use_device(presenter_);
  // Keep the source textures on their device. Only the finished, fenced BGRA
  // texture crosses into Flutter, using its existing adapter.
  if (!decoder_device_ || owner != decoder_device_->video_device()) {
    LUID adapter{};
    const LUID expected = presenter_->adapter_;
    if (!AdapterId(owner, adapter) || adapter.HighPart != expected.HighPart ||
        adapter.LowPart != expected.LowPart) return false;
    decoder_device_ = PreviewDevice::FromDevice(owner);
  }
  return decoder_device_ && use_device(decoder_device_);
}

bool GpuPreview::native_input(const NexDeskD3D11RenderFrame& frame, NativeInput& input) {
  input.texture = static_cast<ID3D11Texture2D*>(frame.texture);
  input.subresource = frame.subresource;
  D3D11_TEXTURE2D_DESC source{};
  input.texture->GetDesc(&source);
  if (source.Format != DXGI_FORMAT_NV12 || source.MipLevels != 1 || source.SampleDesc.Count != 1 ||
      frame.subresource >= source.ArraySize ||
      ((frame.x | frame.y) & 1) != 0 ||
      frame.width > source.Width || frame.height > source.Height ||
      frame.x > source.Width - frame.width || frame.y > source.Height - frame.height) return false;

  ComPtr<ID3D11Device> owner;
  input.texture->GetDevice(&owner);
  if (!use_source(owner.Get())) return false;

  const auto views = [&](ID3D11Texture2D* texture, UINT slice) {
    D3D11_SHADER_RESOURCE_VIEW_DESC view{};
    view.ViewDimension = D3D11_SRV_DIMENSION_TEXTURE2DARRAY;
    view.Texture2DArray.MipLevels = 1;
    view.Texture2DArray.ArraySize = 1;
    view.Texture2DArray.FirstArraySlice = slice;
    view.Format = DXGI_FORMAT_R8_UNORM;
    if (FAILED(device_->device_->CreateShaderResourceView(texture, &view, &input.planes[0])))
      return false;
    view.Format = DXGI_FORMAT_R8G8_UNORM;
    return SUCCEEDED(device_->device_->CreateShaderResourceView(texture, &view, &input.planes[1]));
  };
  if ((source.BindFlags & D3D11_BIND_SHADER_RESOURCE) && views(input.texture, frame.subresource)) {
    input.x = float(frame.x) / float(source.Width);
    input.y = float(frame.y) / float(source.Height);
    input.extent_x = float(frame.width) / float(source.Width);
    input.extent_y = float(frame.height) / float(source.Height);
    return true;
  }

  // Some DXVA drivers expose decoder-only arrays. Crop/copy one NV12 slice
  // inside the GPU to a shader-readable resource. No staging or Map is used.
  D3D11_TEXTURE2D_DESC current{};
  if (nv12_copy_) nv12_copy_->GetDesc(&current);
  const UINT width = (frame.width + 1u) & ~1u, height = (frame.height + 1u) & ~1u;
  if (width > source.Width - frame.x || height > source.Height - frame.y) return false;
  if (current.Width != width || current.Height != height) {
    const auto desc = Texture(width, height, DXGI_FORMAT_NV12, D3D11_BIND_SHADER_RESOURCE);
    if (FAILED(device_->device_->CreateTexture2D(&desc, nullptr, &nv12_copy_))) return false;
  }
  input.crop = {frame.x, frame.y, 0, frame.x + width, frame.y + height, 1};
  input.extent_x = float(frame.width) / float(width);
  input.extent_y = float(frame.height) / float(height);
  input.copy = true;
  return views(nv12_copy_.Get(), 0);
}

bool GpuPreview::submit(const NexDeskD3D11PlanarFrame& frame, UINT width, UINT height,
                        std::shared_ptr<const void> lease) {
  if (!lease || !valid(frame.width, frame.height) || pending() || failed()) return false;
  NativeInput input;
  D3D11_TEXTURE2D_DESC first{};
  for (size_t i = 0; i < input.planes.size(); ++i) {
    auto* texture = static_cast<ID3D11Texture2D*>(frame.planes[i]);
    if (!texture) return false;
    D3D11_TEXTURE2D_DESC desc{};
    texture->GetDesc(&desc);
    if (desc.Format != DXGI_FORMAT_R8_UNORM || desc.ArraySize != 1 || desc.MipLevels != 1 ||
        desc.SampleDesc.Count != 1 || frame.width > desc.Width || frame.height > desc.Height ||
        !(desc.BindFlags & D3D11_BIND_SHADER_RESOURCE)) return false;
    ComPtr<ID3D11Device> owner;
    texture->GetDevice(&owner);
    if (i == 0) {
      if (!use_source(owner.Get())) return false;
      first = desc;
    } else if (owner.Get() != device_->video_device() || desc.Width != first.Width ||
               desc.Height != first.Height) {
      return false;
    }
    if (FAILED(device_->device_->CreateShaderResourceView(texture, nullptr, &input.planes[i]))) return false;
  }
  input.extent_x = float(frame.width) / float(first.Width);
  input.extent_y = float(frame.height) / float(first.Height);
  return draw(frame.width, frame.height, 3, frame.sharpness, NEXDESK_VIDEO_BT709_FULL,
              width, height, nullptr, &input, std::move(lease));
}

bool GpuPreview::submit(const NexDeskD3D11RenderFrame& frame, UINT width, UINT height,
                        std::shared_ptr<const void> lease, uint32_t color_space) {
  if (!lease || !frame.texture || !valid(frame.width, frame.height) || pending() || failed())
    return false;
  NativeInput input;
  if (!native_input(frame, input)) return false;
  return draw(frame.width, frame.height, 5, frame.sharpness, color_space, width, height,
              nullptr, &input, std::move(lease));
}

GpuPreview::OutputSlot* GpuPreview::output_surface(UINT width, UINT height) {
  for (size_t offset = 0; offset < outputs_.size(); ++offset) {
    const auto index = (next_output_ + offset) % outputs_.size();
    auto& slot = outputs_[index];
    auto& surface = slot.surface;
    if (surface && surface.use_count() != 1) continue;
    if (slot.device != device_) {
      const D3D11_QUERY_DESC written{D3D11_QUERY_EVENT, 0};
      ComPtr<ID3D11Query> query;
      if (FAILED(device_->device_->CreateQuery(&written, &query))) return nullptr;
      slot.written = std::move(query);
      slot.device = device_;
      slot.submitted = false;
      surface.reset();
    }
    if (slot.submitted && device_->context_->GetData(slot.written.Get(), nullptr, 0,
        D3D11_ASYNC_GETDATA_DONOTFLUSH) != S_OK) continue;
    if (surface && (surface->descriptor_.width != width ||
                    surface->descriptor_.height != height || surface->was_exported())) {
      surface.reset();
    }
    if (!surface) {
      auto output = std::make_shared<PreviewSurface>();
      auto desc = Texture(width, height, DXGI_FORMAT_B8G8R8A8_UNORM,
                          D3D11_BIND_RENDER_TARGET | D3D11_BIND_SHADER_RESOURCE);
      desc.MiscFlags = D3D11_RESOURCE_MISC_SHARED;
      ComPtr<IDXGIResource> resource;
      HANDLE handle = nullptr;
      if (FAILED(device_->device_->CreateTexture2D(&desc, nullptr, &output->texture_)) ||
          FAILED(device_->device_->CreateRenderTargetView(output->texture_.Get(), nullptr,
                                                         &output->target_)) ||
          FAILED(output->texture_.As(&resource)) || FAILED(resource->GetSharedHandle(&handle)) ||
          !handle) return nullptr;
      output->descriptor_ = {sizeof(output->descriptor_), handle, width, height, width, height,
                            kFlutterDesktopPixelFormatBGRA8888, nullptr, nullptr};
      surface = std::move(output);
    }
    next_output_ = (index + 1) % outputs_.size();
    return &slot;
  }
  return nullptr;
}

bool GpuPreview::draw(UINT source_width, UINT source_height, UINT layout, UINT sharpness,
                      uint32_t color_space,
                      UINT width, UINT height, const NexDeskRenderFrame* cpu,
                      const NativeInput* native, std::shared_ptr<const void> lease) {
  if (!valid(width, height)) {
    width = source_width;
    height = source_height;
  }
  auto* output = output_surface(width, height);
  if (!output) return false;
  // A producer device can be used by both MFT and multiple renderers. Lock
  // the whole draw on the device, including its immediate-context state.
  const ContextLock lock(device_->threading_.Get());
  auto* context = device_->context_.Get();
  if (cpu && !planes(*cpu)) return false;
  if (timing_) {
    context->Begin(timing_.Get());
    context->End(start_.Get());
  }
  if (native && native->copy) {
    context->CopySubresourceRegion(nv12_copy_.Get(), 0, 0, 0, 0, native->texture,
                                   native->subresource, &native->crop);
  }
  copied_ = native && native->copy;
  const Constants constants{float(source_width), float(source_height),
      (float(std::min(sharpness, 300u)) - 100.f) / 200.f, layout,
      (source_width != width || source_height != height) ? 1u : 0u, color_space, {},
      native ? native->x : 0, native ? native->y : 0,
      native ? native->extent_x : 1, native ? native->extent_y : 1};
  context->UpdateSubresource(device_->constants_.Get(), 0, nullptr, &constants, 0, 0);
  ID3D11ShaderResourceView* views[5]{};
  if (native && layout == 5) {
    views[3] = native->planes[0].Get();
    views[4] = native->planes[1].Get();
  } else if (native) {
    for (size_t i = 0; i < native->planes.size(); ++i) views[i] = native->planes[i].Get();
  } else {
    for (size_t i = 0; i < views_.size(); ++i) views[i] = views_[i].Get();
  }
  context->PSSetShaderResources(0, ARRAYSIZE(views), views);
  context->PSSetSamplers(0, 1, device_->sampler_.GetAddressOf());
  context->PSSetConstantBuffers(0, 1, device_->constants_.GetAddressOf());
  context->IASetPrimitiveTopology(D3D11_PRIMITIVE_TOPOLOGY_TRIANGLELIST);
  context->VSSetShader(device_->vertex_.Get(), nullptr, 0);
  context->PSSetShader(device_->pixel_.Get(), nullptr, 0);
  const D3D11_VIEWPORT pixels{0, 0, float(width), float(height), 0, 1};
  context->RSSetViewports(1, &pixels);
  context->OMSetRenderTargets(1, output->surface->target_.GetAddressOf(), nullptr);
  context->Draw(3, 0);
  context->OMSetRenderTargets(0, nullptr, nullptr);
  ID3D11ShaderResourceView* unbind[ARRAYSIZE(views)]{};
  context->PSSetShaderResources(0, ARRAYSIZE(unbind), unbind);
  context->End(output->written.Get());
  output->submitted = true;
  if (timing_) {
    context->End(end_.Get());
    context->End(timing_.Get());
  }
  if (lease) {
    source_lease_ = std::move(lease);
    context->End(source_done_.Get());
  }
  ++submitted_;
  if (FAILED(context->Signal(fence_.Get(), submitted_)) ||
      FAILED(fence_->SetEventOnCompletion(submitted_, event_))) {
    failed_ = true;
    context->Flush();
    return false;
  }
  pending_ = output->surface;
  LARGE_INTEGER relative{};
  relative.QuadPart = -5'000'000;  // Fall back if the render fence does not signal within 500 ms.
  FILETIME timeout{relative.LowPart, static_cast<DWORD>(relative.HighPart)};
  SetThreadpoolWait(wait_, event_, &timeout);
  context->Flush();
  return true;
}

bool GpuPreview::collect(uint32_t& render_us) {
  // The wait must consume the auto-reset event before the next submission
  // reuses it. Observing the fence alone can race the wait callback.
  if (!pending() || !ready_.exchange(false)) return false;
  source_lease_.reset();
  front_ = std::move(pending_);
  render_us = 0;
  if (timing_) {
    const ContextLock lock(device_->threading_.Get());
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
  return failed_ || device_->failed() || presenter_->failed();
}
}  // namespace nexdesk
