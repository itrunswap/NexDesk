#include "capture_surface.h"
#include <d3dcompiler.h>

namespace {
using Microsoft::WRL::ComPtr;
constexpr auto kRgb = DXGI_COLOR_SPACE_RGB_FULL_G22_NONE_P709;
constexpr auto kYuv601Studio = DXGI_COLOR_SPACE_YCBCR_STUDIO_G22_LEFT_P601;
constexpr auto kYuv709Full = DXGI_COLOR_SPACE_YCBCR_FULL_G22_LEFT_P709;
constexpr char kAyuvShader[] = R"(
Texture2D<float4> desktop : register(t0);
SamplerState linearClamp : register(s0);
struct Vertex { float4 position : SV_Position; float2 uv : TEXCOORD; };
Vertex VS(uint id : SV_VertexID) {
  Vertex v;
  v.uv = float2((id << 1) & 2, id & 2);
  v.position = float4(v.uv * float2(2, -2) + float2(-1, 1), 0, 1);
  return v;
}
float4 PS(Vertex v) : SV_Target {
  float3 rgb = desktop.SampleLevel(linearClamp, v.uv, 0).rgb;
  float y = dot(rgb, float3(0.2126, 0.7152, 0.0722));
  float u = (rgb.b - y) / 1.8556 + 128.0 / 255.0;
  float red = (rgb.r - y) / 1.5748 + 128.0 / 255.0;
  return float4(red, u, y, 1);
})";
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
    // Video-processor input on some drivers requires a render-target binding
    // when the retained BGRA surface also exposes a shader view.
    desc.BindFlags = D3D11_BIND_SHADER_RESOURCE | D3D11_BIND_RENDER_TARGET;
    if (FAILED(device_->CreateTexture2D(&desc, nullptr, &texture_))) {
      desc.BindFlags = 0;
      if (FAILED(device_->CreateTexture2D(&desc, nullptr, &texture_))) return false;
    }
  }
  if (layout_.width && (layout_.width != layout.width || layout_.height != layout.height))
    return false;
  const D3D11_BOX visible{0, 0, 0, layout.width, layout.height, 1};
  context_->CopySubresourceRegion(texture_.Get(), 0, 0, 0, 0, texture, 0, &visible);
  layout_ = layout;
  return true;
}

bool CaptureSurface::Processor(UINT width, UINT height, UINT coded_width, UINT coded_height,
                               VideoColorSpace preferred) {
  if (!texture_ || width < 2 || height < 2 || width > coded_width || height > coded_height ||
      coded_width > 4096 || coded_height > 4096 || coded_width * coded_height > 4096 * 2304 ||
      ((width | height | coded_width | coded_height) & 1)) return false;
  if (processor_ && width_ == width && height_ == height &&
      coded_width_ == coded_width && coded_height_ == coded_height && requested_ == preferred)
    return true;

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
  if (FAILED(formats_.As(&conversion))) return false;
  const auto supports = [&](DXGI_COLOR_SPACE_TYPE color) {
    BOOL supported = FALSE;
    return SUCCEEDED(conversion->CheckVideoProcessorFormatConversion(
        DXGI_FORMAT_B8G8R8A8_UNORM, kRgb, DXGI_FORMAT_NV12, color, &supported)) && supported;
  };
  const bool full_range = preferred == VideoColorSpace::Bt709Full && supports(kYuv709Full);
  if (!full_range && !supports(kYuv601Studio)) return false;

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
  context->VideoProcessorSetOutputColorSpace1(processor_.Get(), full_range ? kYuv709Full : kYuv601Studio);
  const D3D11_VIDEO_COLOR black{{full_range ? 0.f : 16.f / 255, 128.f / 255, 128.f / 255, 1.f}};
  context->VideoProcessorSetOutputBackgroundColor(processor_.Get(), TRUE, &black);
  width_ = width;
  height_ = height;
  coded_width_ = coded_width;
  coded_height_ = coded_height;
  requested_ = preferred;
  color_space_ = full_range ? VideoColorSpace::Bt709Full : VideoColorSpace::Bt601Studio;
  return true;
}

int CaptureSurface::Convert(UINT width, UINT height, UINT coded_width, UINT coded_height,
                            NexDeskGpuFrame& frame, VideoColorSpace preferred) {
  if (Processor(width, height, coded_width, coded_height, preferred)) {
    const int result = Blit(frame);
    if (result >= 0 || color_space_ == VideoColorSpace::Bt601Studio) return result;
  }
  // A driver may advertise a conversion and then refuse the NV12 output view
  // or the blit. Retry the legacy GPU conversion before disabling GPU capture.
  if (preferred != VideoColorSpace::Bt709Full ||
      !Processor(width, height, coded_width, coded_height, VideoColorSpace::Bt601Studio)) return -1;
  requested_ = preferred;
  return Blit(frame);
}

int CaptureSurface::Blit(NexDeskGpuFrame& frame) {
  for (auto& slot : slots_) {
    if (slot && slot.use_count() != 1) continue;
    if (!slot) {
      auto fresh = std::make_shared<NexDeskGpuSurface>();
      D3D11_TEXTURE2D_DESC desc{};
      desc.Width = coded_width_;
      desc.Height = coded_height_;
      desc.MipLevels = desc.ArraySize = desc.SampleDesc.Count = 1;
      desc.Format = DXGI_FORMAT_NV12;
      desc.BindFlags = D3D11_BIND_RENDER_TARGET;
      if (FAILED(device_->CreateTexture2D(&desc, nullptr, &fresh->texture))) return -1;
      D3D11_VIDEO_PROCESSOR_OUTPUT_VIEW_DESC output{};
      output.ViewDimension = D3D11_VPOV_DIMENSION_TEXTURE2D;
      if (FAILED(video_->CreateVideoProcessorOutputView(fresh->texture.Get(), formats_.Get(),
                                                       &output, &fresh->output))) return -1;
      fresh->color_space = color_space_;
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

int CaptureSurface::Convert444(UINT width, UINT height, UINT coded_width, UINT coded_height,
                               NexDeskGpuFrame& frame) {
  if (!texture_ || width < 2 || height < 2 || width > coded_width || height > coded_height ||
      coded_width > 4096 || coded_height > 4096 || coded_width * coded_height > 4096 * 2304 ||
      ((coded_width | coded_height) & 1)) return -1;
  if (!ayuv_input_) {
    ComPtr<ID3DBlob> vs, ps;
    D3D11_SAMPLER_DESC sampling{};
    sampling.Filter = D3D11_FILTER_MIN_MAG_LINEAR_MIP_POINT;
    sampling.AddressU = sampling.AddressV = sampling.AddressW = D3D11_TEXTURE_ADDRESS_CLAMP;
    if (FAILED(D3DCompile(kAyuvShader, sizeof(kAyuvShader) - 1, nullptr, nullptr, nullptr,
                          "VS", "vs_5_0", D3DCOMPILE_OPTIMIZATION_LEVEL3, 0, &vs, nullptr)) ||
        FAILED(D3DCompile(kAyuvShader, sizeof(kAyuvShader) - 1, nullptr, nullptr, nullptr,
                          "PS", "ps_5_0", D3DCOMPILE_OPTIMIZATION_LEVEL3, 0, &ps, nullptr)) ||
        FAILED(device_->CreateVertexShader(vs->GetBufferPointer(), vs->GetBufferSize(), nullptr, &ayuv_vertex_)) ||
        FAILED(device_->CreatePixelShader(ps->GetBufferPointer(), ps->GetBufferSize(), nullptr, &ayuv_pixel_)) ||
        FAILED(device_->CreateSamplerState(&sampling, &ayuv_sampler_)) ||
        FAILED(device_->CreateShaderResourceView(texture_.Get(), nullptr, &ayuv_input_))) return -1;
  }
  for (auto& slot : ayuv_slots_) {
    if (slot && slot.use_count() != 1) continue;
    if (slot) {
      D3D11_TEXTURE2D_DESC desc{};
      slot->texture->GetDesc(&desc);
      if (desc.Width != coded_width || desc.Height != coded_height) slot.reset();
    }
    if (!slot) {
      auto fresh = std::make_shared<NexDeskGpuSurface>();
      D3D11_TEXTURE2D_DESC desc{};
      desc.Width = coded_width;
      desc.Height = coded_height;
      desc.MipLevels = desc.ArraySize = desc.SampleDesc.Count = 1;
      desc.Format = DXGI_FORMAT_AYUV;
      desc.BindFlags = D3D11_BIND_RENDER_TARGET;
      D3D11_RENDER_TARGET_VIEW_DESC view{};
      view.Format = DXGI_FORMAT_R8G8B8A8_UNORM; // V, U, Y, A byte order
      view.ViewDimension = D3D11_RTV_DIMENSION_TEXTURE2D;
      if (FAILED(device_->CreateTexture2D(&desc, nullptr, &fresh->texture)) ||
          FAILED(device_->CreateRenderTargetView(fresh->texture.Get(), &view, &fresh->ayuv))) return -1;
      fresh->color_space = VideoColorSpace::Bt709Full;
      slot = std::move(fresh);
    }
    const D3D11_VIEWPORT area{0, 0, float(width), float(height), 0, 1};
    const float black[]{128.0f / 255, 128.0f / 255, 0, 1};
    ID3D11RenderTargetView* target = slot->ayuv.Get();
    ID3D11ShaderResourceView* source = ayuv_input_.Get();
    ID3D11SamplerState* sampler = ayuv_sampler_.Get();
    ComPtr<ID3D11Multithread> threading;
    if (FAILED(context_.As(&threading))) return -1;
    threading->Enter();
    if (width != coded_width || height != coded_height) context_->ClearRenderTargetView(target, black);
    context_->OMSetRenderTargets(1, &target, nullptr);
    context_->RSSetViewports(1, &area);
    context_->IASetInputLayout(nullptr);
    context_->IASetPrimitiveTopology(D3D11_PRIMITIVE_TOPOLOGY_TRIANGLELIST);
    context_->VSSetShader(ayuv_vertex_.Get(), nullptr, 0);
    context_->PSSetShader(ayuv_pixel_.Get(), nullptr, 0);
    context_->PSSetSamplers(0, 1, &sampler);
    context_->PSSetShaderResources(0, 1, &source);
    context_->Draw(3, 0);
    source = nullptr;
    context_->PSSetShaderResources(0, 1, &source);
    context_->OMSetRenderTargets(0, nullptr, nullptr);
    threading->Leave();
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
  ayuv_slots_ = {};
  ayuv_input_.Reset();
  ayuv_sampler_.Reset();
  ayuv_vertex_.Reset();
  ayuv_pixel_.Reset();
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
