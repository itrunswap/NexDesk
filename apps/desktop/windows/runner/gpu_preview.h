#ifndef RUNNER_GPU_PREVIEW_H_
#define RUNNER_GPU_PREVIEW_H_

#include <d3d11_4.h>
#include <flutter_texture_registrar.h>
#include <wrl/client.h>

#include <array>
#include <atomic>
#include <memory>
#include <mutex>

#include "nexdesk_ffi.h"

namespace nexdesk {

class PreviewDevice {
 public:
  static std::shared_ptr<PreviewDevice> Create(IDXGIAdapter* adapter);
  ID3D11Device* video_device() const { return device_.Get(); }
  bool failed() const { return FAILED(device_->GetDeviceRemovedReason()); }

 private:
  friend class GpuPreview;
  static std::shared_ptr<PreviewDevice> FromDevice(ID3D11Device* device);
  Microsoft::WRL::ComPtr<ID3D11Device5> device_;
  Microsoft::WRL::ComPtr<ID3D11DeviceContext4> context_;
  Microsoft::WRL::ComPtr<ID3D11Multithread> threading_;
  Microsoft::WRL::ComPtr<ID3D11VertexShader> vertex_;
  Microsoft::WRL::ComPtr<ID3D11PixelShader> pixel_;
  Microsoft::WRL::ComPtr<ID3D11SamplerState> sampler_;
  Microsoft::WRL::ComPtr<ID3D11Buffer> constants_;
  LUID adapter_{};
};

class PreviewSurface {
 public:
  // Flutter acknowledges opening a handle before its draw. Once exported,
  // keep the allocation immutable for any pending reads on the ANGLE device.
  const FlutterDesktopGpuSurfaceDescriptor* export_descriptor() const {
    const std::scoped_lock lock(export_lock_);
    exported_ = true;
    return &descriptor_;
  }

 private:
  friend class GpuPreview;
  bool was_exported() const {
    const std::scoped_lock lock(export_lock_);
    return exported_;
  }
  Microsoft::WRL::ComPtr<ID3D11Texture2D> texture_;
  Microsoft::WRL::ComPtr<ID3D11RenderTargetView> target_;
  FlutterDesktopGpuSurfaceDescriptor descriptor_{};
  mutable std::mutex export_lock_;
  mutable bool exported_ = false;
};

// Permit a ready surface and two replacements before Flutter must consume it.
// Publication and consumption are serialized by the caller's display lock.
class PreviewFrameBudget {
 public:
  bool can_submit() const { return undrawn_.load() < 3; }
  void published() { undrawn_.fetch_add(1); }
  void consumed() { undrawn_.store(0); }

 private:
  std::atomic<unsigned> undrawn_{0};
};

// The presentation worker owns GPU state. The fence waiter merely notifies
// its owner that it can collect the finished surface (or fall back).
class GpuPreview {
 public:
  using Completion = void (*)(void* context, bool completed);

  static std::unique_ptr<GpuPreview> Create(std::shared_ptr<PreviewDevice> device,
                                           Completion completion, void* context);
  ~GpuPreview();

  bool submit(const NexDeskRenderFrame& frame, UINT width, UINT height,
              uint32_t color_space = NEXDESK_VIDEO_BT601_STUDIO);
  bool submit(const NexDeskD3D11RenderFrame& frame, UINT width, UINT height,
              std::shared_ptr<const void> source_lease,
              uint32_t color_space = NEXDESK_VIDEO_BT601_STUDIO);
  bool submit(const NexDeskD3D11PlanarFrame& frame, UINT width, UINT height,
              std::shared_ptr<const void> source_lease);
  bool collect(uint32_t& render_us);
  bool pending() const { return pending_ != nullptr; }
  bool failed() const;
  const FlutterDesktopGpuSurfaceDescriptor* texture() const {
    return front_ ? front_->export_descriptor() : nullptr;
  }
  ID3D11Texture2D* surface() const { return front_ ? front_->texture_.Get() : nullptr; }
  std::shared_ptr<const PreviewSurface> ready_surface() const { return front_; }
  bool used_gpu_copy() const { return copied_; }

 private:
  struct NativeInput;
  struct OutputSlot {
    std::shared_ptr<PreviewDevice> device;
    std::shared_ptr<PreviewSurface> surface;
    Microsoft::WRL::ComPtr<ID3D11Query> written;
    bool submitted = false;
  };
  GpuPreview(std::shared_ptr<PreviewDevice> device, Completion completion, void* context);
  static void CALLBACK Ready(PTP_CALLBACK_INSTANCE, void* context, PTP_WAIT, TP_WAIT_RESULT);
  bool use_device(const std::shared_ptr<PreviewDevice>& device);
  bool use_source(ID3D11Device* owner);
  bool native_input(const NexDeskD3D11RenderFrame& frame, NativeInput& input);
  OutputSlot* output_surface(UINT width, UINT height);
  bool draw(UINT source_width, UINT source_height, UINT layout, UINT sharpness, uint32_t color_space,
            UINT width, UINT height, const NexDeskRenderFrame* cpu, const NativeInput* native,
            std::shared_ptr<const void> lease);
  void drain_source();
  bool planes(const NexDeskRenderFrame& frame);

  const std::shared_ptr<PreviewDevice> presenter_;
  std::shared_ptr<PreviewDevice> device_, decoder_device_;
  const Completion completion_;
  void* const completion_context_;
  std::atomic<bool> ready_{false};
  HANDLE event_ = nullptr;
  PTP_WAIT wait_ = nullptr;
  UINT64 submitted_ = 0;
  Microsoft::WRL::ComPtr<ID3D11Fence> fence_;
  Microsoft::WRL::ComPtr<ID3D11Query> timing_, start_, end_, source_done_;
  std::shared_ptr<const void> source_lease_;
  std::array<OutputSlot, 4> outputs_;
  size_t next_output_ = 0;
  std::shared_ptr<PreviewSurface> pending_, front_;
  std::array<Microsoft::WRL::ComPtr<ID3D11Texture2D>, 3> planes_;
  std::array<Microsoft::WRL::ComPtr<ID3D11ShaderResourceView>, 3> views_;
  Microsoft::WRL::ComPtr<ID3D11Texture2D> nv12_copy_;
  bool failed_ = false, copied_ = false;
  UINT width_ = 0, height_ = 0, layout_ = 0;
};

}  // namespace nexdesk
#endif  // RUNNER_GPU_PREVIEW_H_
