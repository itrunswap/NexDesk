#ifndef RUNNER_GPU_PREVIEW_H_
#define RUNNER_GPU_PREVIEW_H_

#include <d3d11_4.h>
#include <flutter_texture_registrar.h>
#include <wrl/client.h>

#include <array>
#include <memory>
#include <mutex>

#include "nexdesk_ffi.h"

namespace nexdesk {

class PreviewDevice {
 public:
  static std::shared_ptr<PreviewDevice> Create(IDXGIAdapter* adapter);

 private:
  friend class GpuPreview;
  Microsoft::WRL::ComPtr<ID3D11Device5> device_;
  Microsoft::WRL::ComPtr<ID3D11DeviceContext4> context_;
  Microsoft::WRL::ComPtr<ID3D11VertexShader> vertex_;
  Microsoft::WRL::ComPtr<ID3D11PixelShader> pixel_;
  Microsoft::WRL::ComPtr<ID3D11SamplerState> sampler_;
  Microsoft::WRL::ComPtr<ID3D11Buffer> constants_;
  std::mutex commands_;
};

// The presentation worker owns all GPU state once registered. The fence
// waiter only posts a completion message. Flutter imports the finished surface.
class GpuPreview {
 public:
  static std::unique_ptr<GpuPreview> Create(std::shared_ptr<PreviewDevice> device,
                                          HWND window, UINT ready, uint64_t viewer, uint32_t generation);
  ~GpuPreview();

  bool submit(const NexDeskRenderFrame& frame, UINT width, UINT height);
  bool collect(uint32_t& render_us);
  bool pending() const { return pending_ != nullptr; }
  bool failed() const;
  const FlutterDesktopGpuSurfaceDescriptor* texture() const {
    return front_ ? &descriptor_ : nullptr;
  }
  ID3D11Texture2D* surface() const { return front_.Get(); }

 private:
  GpuPreview(std::shared_ptr<PreviewDevice> device, HWND window, UINT ready,
             uint64_t viewer, uint32_t generation);
  static void CALLBACK Ready(PTP_CALLBACK_INSTANCE, void* context, PTP_WAIT, TP_WAIT_RESULT);
  bool planes(const NexDeskRenderFrame& frame);

  const std::shared_ptr<PreviewDevice> device_;
  const HWND window_;
  const UINT ready_;
  const uint64_t viewer_;
  const uint32_t generation_;
  HANDLE event_ = nullptr;
  PTP_WAIT wait_ = nullptr;
  UINT64 submitted_ = 0;
  Microsoft::WRL::ComPtr<ID3D11Fence> fence_;
  Microsoft::WRL::ComPtr<ID3D11Query> timing_, start_, end_;
  Microsoft::WRL::ComPtr<ID3D11Texture2D> pending_, front_;
  SIZE pending_size_{};
  HANDLE pending_handle_ = nullptr;
  FlutterDesktopGpuSurfaceDescriptor descriptor_{};
  std::array<Microsoft::WRL::ComPtr<ID3D11Texture2D>, 3> planes_;
  std::array<Microsoft::WRL::ComPtr<ID3D11ShaderResourceView>, 3> views_;
  UINT width_ = 0, height_ = 0, layout_ = 0;
};

}  // namespace nexdesk
#endif  // RUNNER_GPU_PREVIEW_H_
