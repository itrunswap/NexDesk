#pragma once
#include "../video/event_capture.h"
#include "capture_surface.h"
#include <windows.h>
#include <d3d11.h>
#include <dxgi1_2.h>
#include <winrt/base.h>

// An explicitly selected monitor only. Keep the cursor separate; if the driver
// composites it into the surface, switch to WGC's OS-level cursor exclusion.
class DesktopDuplication {
 public:
  bool open(HMONITOR monitor, bool gpu);
  int next(DWORD timeout, NexDeskDesktopFrame& result);
  CaptureSurface& surface() { return surface_; }
  ~DesktopDuplication();
 private:
  winrt::com_ptr<ID3D11Device> device_;
  winrt::com_ptr<ID3D11DeviceContext> context_;
  winrt::com_ptr<IDXGIOutputDuplication> output_;
  winrt::com_ptr<ID3D11Texture2D> staging_;
  CaptureSurface surface_;
  RECT bounds_{};
  bool gpu_ = false, retained_ = false;
  bool mapped_ = false;
  bool separate_pointer_ = false;
};
