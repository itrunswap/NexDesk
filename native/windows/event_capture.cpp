#include "../video/event_capture.h"
#include "desktop_duplication.h"
#include <windows.h>
#include <d3d11.h>
#include <dwmapi.h>
#include <dxgi.h>
#include <timeapi.h>
#include <windows.graphics.capture.interop.h>
#include <windows.graphics.directx.direct3d11.interop.h>
#include <winrt/Windows.Foundation.Collections.h>
#include <winrt/Windows.Graphics.Capture.h>
#include <winrt/Windows.Graphics.DirectX.Direct3D11.h>
#include <atomic>
#include <cstring>
#include <vector>
#include <memory>

namespace {
using namespace winrt;
using namespace winrt::Windows::Graphics::Capture;
using namespace winrt::Windows::Graphics::DirectX;
using namespace winrt::Windows::Graphics::DirectX::Direct3D11;
using winrt::Windows::Graphics::SizeInt32;
constexpr auto kFormat = DirectXPixelFormat::B8G8R8A8UIntNormalized;
bool valid(SizeInt32 s) {
  return s.Width > 1 && s.Height > 1 && s.Width <= 8192 && s.Height <= 8192 &&
         int64_t(s.Width) * s.Height <= 8192LL * 4320;
}

struct Signal {
  handle wake{CreateEventW(nullptr, FALSE, FALSE, nullptr)};
  std::atomic<bool> closed{false};
};

struct CaptureApartment {
  CaptureApartment() { init_apartment(apartment_type::multi_threaded); }
  ~CaptureApartment() { uninit_apartment(); }
  CaptureApartment(const CaptureApartment&) = delete;
  CaptureApartment& operator=(const CaptureApartment&) = delete;
};

struct CaptureTimer {
  CaptureTimer() : active_(timeBeginPeriod(1) == TIMERR_NOERROR) {}
  ~CaptureTimer() { if (active_) timeEndPeriod(1); }
  CaptureTimer(const CaptureTimer&) = delete;
  CaptureTimer& operator=(const CaptureTimer&) = delete;

 private:
  bool active_;
};

class Capture {
 public:
  ~Capture() {
    try {
      if (pool_ && arrived_.value) pool_.FrameArrived(arrived_);
      if (item_ && closed_.value) item_.Closed(closed_);
      if (session_) session_.Close();
      if (pool_) pool_.Close();
    } catch (...) {}
    if (mapped_) context_->Unmap(staging_.get(), 0);
  }

  bool start(uint32_t kind, uint64_t id, bool cursor, bool gpu = false) {
    include_cursor_ = cursor;
    gpu_ = gpu;
    if (!signal_->wake) return false;
    if (kind == 0) {
      if (id > UINT32_MAX) return false;
      DISPLAY_DEVICEW adapter{}; adapter.cb = sizeof(adapter);
      DEVMODEW mode{}; mode.dmSize = sizeof(mode);
      if (!EnumDisplayDevicesW(nullptr, static_cast<DWORD>(id), &adapter, 0) ||
          !EnumDisplaySettingsW(adapter.DeviceName, ENUM_CURRENT_SETTINGS, &mode)) return false;
      POINT center{mode.dmPosition.x + LONG(mode.dmPelsWidth / 2), mode.dmPosition.y + LONG(mode.dmPelsHeight / 2)};
      monitor_ = MonitorFromPoint(center, MONITOR_DEFAULTTONULL);
      MONITORINFOEXW info{}; info.cbSize = sizeof(info);
      if (!monitor_ || !GetMonitorInfoW(monitor_, &info) || _wcsicmp(info.szDevice, adapter.DeviceName)) return false;
      if (!cursor) {
        auto duplication = std::make_unique<DesktopDuplication>();
        if (duplication->open(monitor_, gpu_)) { duplication_ = std::move(duplication); return true; }
      }
    } else if (kind == 1) {
      window_ = reinterpret_cast<HWND>(static_cast<uintptr_t>(id));
      if (!IsWindow(window_)) return false;
    } else return false;
    return start_wgc();
  }

  bool start_wgc() {
    // The capture worker can reopen WGC after its last apartment was torn
    // down. Use the named overload to keep factories local to this apartment.
    const auto support = get_activation_factory<IGraphicsCaptureSessionStatics>(
        name_of<GraphicsCaptureSession>());
    if (!support.IsSupported()) return false;
    auto interop = get_activation_factory<IGraphicsCaptureItemInterop>(name_of<GraphicsCaptureItem>());
    if (monitor_) {
      check_hresult(interop->CreateForMonitor(monitor_, guid_of<GraphicsCaptureItem>(), put_abi(item_)));
    } else {
      check_hresult(interop->CreateForWindow(window_, guid_of<GraphicsCaptureItem>(), put_abi(item_)));
    }
    com_ptr<IDXGIAdapter1> adapter;
    if (gpu_) {
      com_ptr<IDXGIOutput> output;
      const auto screen = monitor_ ? monitor_ : MonitorFromWindow(window_, MONITOR_DEFAULTTONEAREST);
      // WGC also works with the system-selected adapter when a virtual or
      // remoted monitor has no corresponding DXGI output.
      if (screen) FindCaptureOutput(screen, adapter.put(), output.put());
    }
    if (!CreateCaptureDevice(adapter.get(), gpu_, device_.put(), context_.put())) return false;
    auto dxgi = device_.as<IDXGIDevice>();
    com_ptr<::IInspectable> inspectable;
    check_hresult(CreateDirect3D11DeviceFromDXGIDevice(dxgi.get(), inspectable.put()));
    direct_ = inspectable.as<IDirect3DDevice>();
    extent_ = item_.Size();
    if (!valid(extent_)) return false;
    const auto factory = get_activation_factory<IDirect3D11CaptureFramePoolStatics2>(
        name_of<Direct3D11CaptureFramePool>());
    pool_ = factory.CreateFreeThreaded(direct_, kFormat, 2, extent_);
    session_ = pool_.CreateCaptureSession(item_);
    if (auto v2 = session_.try_as<IGraphicsCaptureSession2>()) v2.IsCursorCaptureEnabled(include_cursor_);
    else if (!include_cursor_) return false;
#if defined(NTDDI_WIN11_GE)
    if (auto dirty = session_.try_as<IGraphicsCaptureSession4>()) {
      try {
        dirty.DirtyRegionMode(GraphicsCaptureDirtyRegionMode::ReportOnly);
        reports_dirty_ = true;
      } catch (const hresult_error&) {
        // Some capture sources do not support dirty region reporting.
      }
    }
#endif
    // The notification thread holds only this ref-counted signal, never the
    // capture object, D3D context, or mapped surface.
    auto signal = signal_;
    arrived_ = pool_.FrameArrived([signal](auto&&, auto&&) { SetEvent(signal->wake.get()); });
    closed_ = item_.Closed([signal](auto&&, auto&&) {
      signal->closed.store(true); SetEvent(signal->wake.get());
    });
    session_.StartCapture();
    return true;
  }

  int wait(DWORD timeout, NexDeskDesktopFrame& result) {
    const ULONGLONG deadline = GetTickCount64() + timeout;
    for (;;) {
      const auto now = GetTickCount64();
      const int code = next(static_cast<DWORD>(deadline > now ? deadline - now : 0), result);
      if (code || GetTickCount64() >= deadline) return code;
    }
  }

  CaptureSurface& surface() { return duplication_ ? duplication_->surface() : surface_; }

 private:
  int next(DWORD timeout, NexDeskDesktopFrame& result) {
    if (duplication_) {
      const int result_code = duplication_->next(timeout, result);
      if (result_code >= 0) return result_code;
      duplication_.reset();
      // Display rotation, access loss or a driver-composited cursor: restart
      // WGC on the very same monitor. Invalidate its previously mapped frame.
      return start_wgc() ? 2 : -1;
    }
    if (signal_->closed.load()) return -2;
    auto status = WaitForSingleObject(signal_->wake.get(), timeout);
    if (status == WAIT_TIMEOUT) return 0;
    if (status != WAIT_OBJECT_0) return -1;
    if (signal_->closed.load()) return -2;
    auto frame = pool_.TryGetNextFrame();
    if (!frame) return 0;
    // The pool is bounded at two frames. Discard an older queued frame.
    auto newer = pool_.TryGetNextFrame();
    [[maybe_unused]] const bool coalesced = static_cast<bool>(newer);
    if (newer) frame = std::move(newer);
    const auto size = frame.ContentSize();
    if (!valid(size)) return -1;
    if (size.Width != extent_.Width || size.Height != extent_.Height) {
      frame.Close();
      extent_ = size;
      last_pixels_.clear();
      surface_.Reset();
      retained_ = false;
      pool_.Recreate(direct_, kFormat, 2, extent_);
      return 2;
    }
#if defined(NTDDI_WIN11_GE)
    if ((retained_ || (mapped_ && stage_width_ == UINT(size.Width) && stage_height_ == UINT(size.Height))) &&
        !coalesced) {
      if (auto dirty = frame.try_as<IDirect3D11CaptureFrame2>(); dirty &&
          dirty.DirtyRegionMode() == GraphicsCaptureDirtyRegionMode::ReportOnly && !dirty.DirtyRegions().Size()) return 0;
    }
#endif
    auto access = frame.Surface().as<::Windows::Graphics::DirectX::Direct3D11::IDirect3DDxgiInterfaceAccess>();
    com_ptr<ID3D11Texture2D> texture;
    check_hresult(access->GetInterface(IID_PPV_ARGS(texture.put())));
    D3D11_TEXTURE2D_DESC desc{}; texture->GetDesc(&desc);
    if (desc.Format != DXGI_FORMAT_B8G8R8A8_UNORM ||
        desc.Width < UINT(size.Width) || desc.Height < UINT(size.Height)) return -1;
    RECT bounds{};
    if (monitor_) {
      MONITORINFO info{sizeof(info)};
      if (!GetMonitorInfoW(monitor_, &info)) return -2;
      bounds = info.rcMonitor;
    } else if (FAILED(DwmGetWindowAttribute(window_, DWMWA_EXTENDED_FRAME_BOUNDS, &bounds, sizeof(bounds))) &&
               !GetWindowRect(window_, &bounds)) return -2;
    if (gpu_) {
      result = {nullptr, UINT(size.Width), UINT(size.Height), 0, bounds.left, bounds.top};
      retained_ = surface_.Retain(texture.get(), result);
      return retained_ ? 1 : -1;
    }
    if (mapped_) { context_->Unmap(staging_.get(), 0); mapped_ = false; }
    if (!staging_ || stage_width_ != desc.Width || stage_height_ != desc.Height) {
      staging_ = nullptr;
      desc.BindFlags = desc.MiscFlags = 0; desc.CPUAccessFlags = D3D11_CPU_ACCESS_READ;
      desc.Usage = D3D11_USAGE_STAGING;
      check_hresult(device_->CreateTexture2D(&desc, nullptr, staging_.put()));
      stage_width_ = desc.Width; stage_height_ = desc.Height;
    }
    context_->CopyResource(staging_.get(), texture.get());
    D3D11_MAPPED_SUBRESOURCE mapped{};
    check_hresult(context_->Map(staging_.get(), 0, D3D11_MAP_READ, 0, &mapped));
    mapped_ = true;
    const auto* pixels = static_cast<const uint8_t*>(mapped.pData);
    UINT stride = mapped.RowPitch;
    if (!reports_dirty_) {
      // Downlevel WGC often emits a frame on every compositor refresh, even
      // for a motionless window. Compare every visible byte including the last
      // row so a one-pixel edit wakes the encoder on the very next event.
      const size_t row = size_t(size.Width) * 4, bytes = row * size.Height;
      if (stride < row) return -1;
      const bool same_extent = last_pixels_.size() == bytes && bounds.left == last_origin_.x && bounds.top == last_origin_.y;
      size_t first = 0;
      if (same_extent) {
        while (first < size_t(size.Height) &&
               !std::memcmp(last_pixels_.data() + first * row, pixels + first * stride, row)) ++first;
        if (first == size_t(size.Height)) return 0;
      } else {
        last_pixels_.resize(bytes);
      }
      for (size_t y = first; y < size_t(size.Height); ++y)
        std::memcpy(last_pixels_.data() + y * row, pixels + y * stride, row);
      last_origin_ = {bounds.left, bounds.top};
      pixels = last_pixels_.data();
      stride = static_cast<UINT>(row);
    }
    result = {pixels, UINT(size.Width), UINT(size.Height), stride, bounds.left, bounds.top};
    return 1;
  }
  // First member so all WinRT and D3D resources are released before COM.
  CaptureApartment apartment_;
  // Scope the finer waits to the visible capture, including encoder polling.
  CaptureTimer timer_;
  POINT last_origin_{};
  std::unique_ptr<DesktopDuplication> duplication_;
  CaptureSurface surface_;
  bool gpu_ = false, retained_ = false;
  bool include_cursor_ = true, reports_dirty_ = false;
  std::vector<uint8_t> last_pixels_;
  std::shared_ptr<Signal> signal_ = std::make_shared<Signal>();
  GraphicsCaptureItem item_{nullptr};
  Direct3D11CaptureFramePool pool_{nullptr};
  GraphicsCaptureSession session_{nullptr};
  IDirect3DDevice direct_{nullptr};
  event_token arrived_{}, closed_{};
  SizeInt32 extent_{};
  HWND window_ = nullptr; HMONITOR monitor_ = nullptr;
  com_ptr<ID3D11Device> device_;
  com_ptr<ID3D11DeviceContext> context_;
  com_ptr<ID3D11Texture2D> staging_;
  UINT stage_width_ = 0, stage_height_ = 0;
  bool mapped_ = false;
};
}  // namespace

extern "C" void* nexdesk_capture_open(uint32_t kind, uint64_t id, uint32_t cursor) {
  try {
    auto capture = std::make_unique<Capture>();
    if (capture->start(kind, id, cursor != 0)) return capture.release();
  } catch (...) {}
  return nullptr;
}
extern "C" int32_t nexdesk_capture_wait(void* handle, uint32_t timeout, NexDeskDesktopFrame* frame) {
  if (!handle || !frame) return -1;
  try { return static_cast<Capture*>(handle)->wait(timeout, *frame); }
  catch (...) { return -1; }
}
extern "C" void nexdesk_capture_close(void* handle) { delete static_cast<Capture*>(handle); }

extern "C" void* nexdesk_gpu_capture_open(uint32_t kind, uint64_t id, uint32_t cursor) {
  try {
    auto capture = std::make_unique<Capture>();
    if (capture->start(kind, id, cursor != 0, true)) return capture.release();
  } catch (...) {}
  return nullptr;
}

extern "C" int32_t nexdesk_gpu_capture_convert(void* handle, uint32_t width, uint32_t height,
    uint32_t coded_width, uint32_t coded_height, void** frame) {
  return nexdesk_gpu_capture_convert_with_color(handle, width, height, coded_width, coded_height,
                                               uint32_t(VideoColorSpace::Bt601Studio), frame);
}

extern "C" int32_t nexdesk_gpu_capture_convert_with_color(void* handle, uint32_t width, uint32_t height,
    uint32_t coded_width, uint32_t coded_height, uint32_t preferred_color, void** frame) {
  if (!handle || !frame || preferred_color > uint32_t(VideoColorSpace::Bt709Full)) return -1;
  *frame = nullptr;
  try {
    auto lease = std::make_unique<NexDeskGpuFrame>();
    const auto result = static_cast<Capture*>(handle)->surface().Convert(
        width, height, coded_width, coded_height, *lease, static_cast<VideoColorSpace>(preferred_color));
    if (result == 1) *frame = lease.release();
    return result;
  } catch (...) { return -1; }
}

extern "C" int32_t nexdesk_gpu_capture_convert_444(void* handle, uint32_t width, uint32_t height,
    uint32_t coded_width, uint32_t coded_height, void** frame) {
  if (!handle || !frame) return -1;
  *frame = nullptr;
  try {
    auto lease = std::make_unique<NexDeskGpuFrame>();
    const auto result = static_cast<Capture*>(handle)->surface().Convert444(
        width, height, coded_width, coded_height, *lease);
    if (result == 1) *frame = lease.release();
    return result;
  } catch (...) { return -1; }
}

extern "C" int32_t nexdesk_gpu_capture_snapshot(void* handle, NexDeskDesktopFrame* frame) {
  return handle && frame && static_cast<Capture*>(handle)->surface().Snapshot(*frame);
}

extern "C" void nexdesk_gpu_capture_unmap(void* handle) {
  if (handle) static_cast<Capture*>(handle)->surface().Unmap();
}
