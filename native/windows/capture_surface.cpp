#include "capture_surface.h"

namespace {
using Microsoft::WRL::ComPtr;
constexpr auto kRgb = DXGI_COLOR_SPACE_RGB_FULL_G22_NONE_P709;
// Match the studio-range BT.601 matrix declared by the encoder.
constexpr auto kYuv = DXGI_COLOR_SPACE_YCBCR_STUDIO_G22_LEFT_P601;
}

bool CreateCaptureDevice(IDXGIAdapter* adapter, bool video, ID3D11Device** device,
                         ID3D11DeviceContext** context) {
  const auto flags = D3D11_CREATE_DEVICE_BGRA_SUPPORT | (video ? D3D11_CREATE_DEVICE_VIDEO_SUPPORT : 0);
  ComPtr<ID3D11Device> fresh;
  ComPtr<ID3D11DeviceContext> immediate;
  if (FAILED(D3D11CreateDevice(adapter, adapter ? D3D_DRIVER_TYPE_UNKNOWN : D3D_DRIVER_TYPE_HARDWARE,
      nullptr, flags, nullptr, 0, D3D11_SDK_VERSION, &fresh, nullptr, &immediate))) return false;
  if (video) {
    ComPtr<ID3D11Multithread> threading;
    if (FAILED(immediate.As(&threading))) return false;
    threading->SetMultithreadProtected(TRUE);
  }
  *device = fresh.Detach();
  *context = immediate.Detach();
  return true;
}

bool FindCaptureOutput(HMONITOR monitor, IDXGIAdapter1** adapter, IDXGIOutput** output) {
  ComPtr<IDXGIFactory1> factory;
  if (FAILED(CreateDXGIFactory1(IID_PPV_ARGS(&factory)))) return false;
  for (UINT i = 0;; ++i) {
    ComPtr<IDXGIAdapter1> candidate;
    if (FAILED(factory->EnumAdapters1(i, &candidate))) return false;
    for (UINT j = 0;; ++j) {
      ComPtr<IDXGIOutput> display;
      if (FAILED(candidate->EnumOutputs(j, &display))) break;
      DXGI_OUTPUT_DESC desc{};
      if (SUCCEEDED(display->GetDesc(&desc)) && desc.Monitor == monitor) {
        *adapter = candidate.Detach();
        *output = display.Detach();
        return true;
      }
    }
  }
}

bool CaptureSurface::Retain(ID3D11Texture2D* texture, const NexDeskDesktopFrame& layout) {
  Unmap();
  if (!texture_) {
    texture->GetDevice(&device_);
    device_->GetImmediateContext(&context_);
    if (FAILED(device_.As(&video_)) || FAILED(context_.As(&video_context_))) return false;
    D3D11_TEXTURE2D_DESC desc{};
    desc.Width = layout.width;
    desc.Height = layout.height;
    desc.MipLevels = desc.ArraySize = desc.SampleDesc.Count = 1;
    desc.Format = DXGI_FORMAT_B8G8R8A8_UNORM;
    if (FAILED(device_->CreateTexture2D(&desc, nullptr, &texture_))) return false;
  }
  if (layout_.width && (layout_.width != layout.width || layout_.height != layout.height))
    return false;
  const D3D11_BOX visible{0, 0, 0, layout.width, layout.height, 1};
  context_->CopySubresourceRegion(texture_.Get(), 0, 0, 0, 0, texture, 0, &visible);
  layout_ = layout;
  return true;
}

bool CaptureSurface::Processor(UINT width, UINT height, UINT coded_width, UINT coded_height) {
  if (!texture_ || width < 2 || height < 2 || width > coded_width || height > coded_height ||
      coded_width > 4096 || coded_height > 4096 || coded_width * coded_height > 4096 * 2304 ||
      ((width | height | coded_width | coded_height) & 1)) return false;
  if (processor_ && width_ == width && height_ == height &&
      coded_width_ == coded_width && coded_height_ == coded_height) return true;

  slots_ = {};
  processor_.Reset();
  formats_.Reset();
  input_.Reset();
  auto* context = video_context_.Get();
  D3D11_VIDEO_PROCESSOR_CONTENT_DESC content{};
  content.InputWidth = layout_.width;
  content.InputHeight = layout_.height;
  content.OutputWidth = coded_width;
  content.OutputHeight = coded_height;
  content.InputFrameRate = content.OutputFrameRate = {60, 1};
  content.Usage = D3D11_VIDEO_USAGE_OPTIMAL_SPEED;
  if (FAILED(video_->CreateVideoProcessorEnumerator(&content, &formats_))) return false;
  ComPtr<ID3D11VideoProcessorEnumerator1> conversion;
  BOOL supported = FALSE;
  if (FAILED(formats_.As(&conversion)) ||
      FAILED(conversion->CheckVideoProcessorFormatConversion(DXGI_FORMAT_B8G8R8A8_UNORM, kRgb,
                                                             DXGI_FORMAT_NV12, kYuv, &supported)) ||
      !supported) return false;

  // Rate-conversion index 0 supports ordinary progressive frames on the D3D11
  // video processor. Disable driver enhancements to preserve desktop colors.
  D3D11_VIDEO_PROCESSOR_INPUT_VIEW_DESC desc{};
  desc.ViewDimension = D3D11_VPIV_DIMENSION_TEXTURE2D;
  if (FAILED(video_->CreateVideoProcessorInputView(texture_.Get(), formats_.Get(), &desc, &input_)) ||
      FAILED(video_->CreateVideoProcessor(formats_.Get(), 0, &processor_))) return false;
  const RECT src{0, 0, LONG(layout_.width), LONG(layout_.height)};
  const RECT dst{0, 0, LONG(width), LONG(height)};
  const RECT full{0, 0, LONG(coded_width), LONG(coded_height)};
  context->VideoProcessorSetStreamAutoProcessingMode(processor_.Get(), 0, FALSE);
  context->VideoProcessorSetStreamFrameFormat(processor_.Get(), 0, D3D11_VIDEO_FRAME_FORMAT_PROGRESSIVE);
  context->VideoProcessorSetStreamSourceRect(processor_.Get(), 0, TRUE, &src);
  context->VideoProcessorSetStreamDestRect(processor_.Get(), 0, TRUE, &dst);
  context->VideoProcessorSetOutputTargetRect(processor_.Get(), TRUE, &full);
  context->VideoProcessorSetStreamColorSpace1(processor_.Get(), 0, kRgb);
  context->VideoProcessorSetOutputColorSpace1(processor_.Get(), kYuv);
  const D3D11_VIDEO_COLOR black{{16.f / 255, 128.f / 255, 128.f / 255, 1.f}};
  context->VideoProcessorSetOutputBackgroundColor(processor_.Get(), TRUE, &black);
  width_ = width;
  height_ = height;
  coded_width_ = coded_width;
  coded_height_ = coded_height;
  return true;
}

int CaptureSurface::Convert(UINT width, UINT height, UINT coded_width, UINT coded_height,
                            NexDeskGpuFrame& frame) {
  if (!Processor(width, height, coded_width, coded_height)) return -1;
  for (auto& slot : slots_) {
    if (slot && slot.use_count() != 1) continue;
    if (!slot) {
      auto fresh = std::make_shared<NexDeskGpuSurface>();
      D3D11_TEXTURE2D_DESC desc{};
      desc.Width = coded_width;
      desc.Height = coded_height;
      desc.MipLevels = desc.ArraySize = desc.SampleDesc.Count = 1;
      desc.Format = DXGI_FORMAT_NV12;
      desc.BindFlags = D3D11_BIND_RENDER_TARGET;
      if (FAILED(device_->CreateTexture2D(&desc, nullptr, &fresh->texture))) return -1;
      D3D11_VIDEO_PROCESSOR_OUTPUT_VIEW_DESC output{};
      output.ViewDimension = D3D11_VPOV_DIMENSION_TEXTURE2D;
      if (FAILED(video_->CreateVideoProcessorOutputView(fresh->texture.Get(), formats_.Get(),
                                                       &output, &fresh->output))) return -1;
      slot = std::move(fresh);
    }
    D3D11_VIDEO_PROCESSOR_STREAM stream{};
    stream.Enable = TRUE;
    stream.pInputSurface = input_.Get();
    if (FAILED(video_context_->VideoProcessorBlt(processor_.Get(), slot->output.Get(), 0, 1, &stream))) return -1;
    frame = slot;
    return 1;
  }
  return 0;
}

bool CaptureSurface::Snapshot(NexDeskDesktopFrame& frame) {
  if (!texture_) return false;
  Unmap();
  if (!staging_) {
    D3D11_TEXTURE2D_DESC desc{};
    texture_->GetDesc(&desc);
    desc.BindFlags = 0;
    desc.Usage = D3D11_USAGE_STAGING;
    desc.CPUAccessFlags = D3D11_CPU_ACCESS_READ;
    if (FAILED(device_->CreateTexture2D(&desc, nullptr, &staging_))) return false;
  }
  context_->CopyResource(staging_.Get(), texture_.Get());
  D3D11_MAPPED_SUBRESOURCE read{};
  if (FAILED(context_->Map(staging_.Get(), 0, D3D11_MAP_READ, 0, &read))) return false;
  frame = layout_;
  frame.pixels = static_cast<const uint8_t*>(read.pData);
  frame.stride = read.RowPitch;
  mapped_ = true;
  return true;
}

void CaptureSurface::Unmap() {
  if (mapped_) {
    context_->Unmap(staging_.Get(), 0);
    mapped_ = false;
  }
  staging_.Reset();
}

void CaptureSurface::Reset() {
  Unmap();
  slots_ = {};
  input_.Reset();
  processor_.Reset();
  formats_.Reset();
  video_context_.Reset();
  video_.Reset();
  texture_.Reset();
  context_.Reset();
  device_.Reset();
  layout_ = {};
}
