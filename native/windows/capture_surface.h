#pragma once

#include "../video/event_capture.h"
#include "video_color.h"
#include <d3d11_4.h>
#include <dxgi1_2.h>
#include <wrl/client.h>

#include <array>
#include <memory>

// An NV12 slot stays leased until both the submitting worker and the MFT
// (through IMFTrackedSample) give it back. Textures use a multithread-protected
// D3D11 device. Only the capture thread writes the slot.
struct NexDeskGpuSurface {
  Microsoft::WRL::ComPtr<ID3D11Texture2D> texture;
  Microsoft::WRL::ComPtr<ID3D11VideoProcessorOutputView> output;
  Microsoft::WRL::ComPtr<ID3D11RenderTargetView> ayuv;
  VideoColorSpace color_space = VideoColorSpace::Bt601Studio;
};
using NexDeskGpuFrame = std::shared_ptr<NexDeskGpuSurface>;

bool CreateCaptureDevice(IDXGIAdapter* adapter, bool video, ID3D11Device** device,
                         ID3D11DeviceContext** context);
bool FindCaptureOutput(HMONITOR monitor, IDXGIAdapter1** adapter, IDXGIOutput** output);

class CaptureSurface {
 public:
  bool Retain(ID3D11Texture2D* texture, const NexDeskDesktopFrame& layout);
  void Reset();
  // 1 returns an owning lease, 0 means the bounded pool is busy, -1 requests fallback.
  int Convert(UINT width, UINT height, UINT coded_width, UINT coded_height,
              NexDeskGpuFrame& frame, VideoColorSpace preferred = VideoColorSpace::Bt601Studio);
  int Convert444(UINT width, UINT height, UINT coded_width, UINT coded_height,
                 NexDeskGpuFrame& frame);
  // The borrowed CPU view ends at Unmap, Retain, Reset, or destruction.
  bool Snapshot(NexDeskDesktopFrame& frame);
  void Unmap();
  ~CaptureSurface() { Unmap(); }

 private:
  bool Processor(UINT width, UINT height, UINT coded_width, UINT coded_height,
                 VideoColorSpace preferred);
  int Blit(NexDeskGpuFrame& frame);

  Microsoft::WRL::ComPtr<ID3D11Device> device_;
  Microsoft::WRL::ComPtr<ID3D11DeviceContext> context_;
  Microsoft::WRL::ComPtr<ID3D11Texture2D> texture_, staging_;
  Microsoft::WRL::ComPtr<ID3D11VideoProcessorEnumerator> formats_;
  Microsoft::WRL::ComPtr<ID3D11VideoProcessor> processor_;
  Microsoft::WRL::ComPtr<ID3D11VideoProcessorInputView> input_;
  Microsoft::WRL::ComPtr<ID3D11VideoDevice> video_;
  Microsoft::WRL::ComPtr<ID3D11VideoContext1> video_context_;
  std::array<NexDeskGpuFrame, 4> slots_{};
  std::array<NexDeskGpuFrame, 4> ayuv_slots_{};
  Microsoft::WRL::ComPtr<ID3D11VertexShader> ayuv_vertex_;
  Microsoft::WRL::ComPtr<ID3D11PixelShader> ayuv_pixel_;
  Microsoft::WRL::ComPtr<ID3D11ShaderResourceView> ayuv_input_;
  Microsoft::WRL::ComPtr<ID3D11SamplerState> ayuv_sampler_;
  NexDeskDesktopFrame layout_{};
  UINT width_ = 0, height_ = 0, coded_width_ = 0, coded_height_ = 0;
  VideoColorSpace requested_ = VideoColorSpace::Bt601Studio;
  VideoColorSpace color_space_ = VideoColorSpace::Bt601Studio;
  bool mapped_ = false;
};
