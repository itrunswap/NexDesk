#include "desktop_duplication.h"

namespace {
struct AcquiredFrame {
  IDXGIOutputDuplication* output;
  ~AcquiredFrame() { output->ReleaseFrame(); }
};
}

bool DesktopDuplication::open(HMONITOR monitor, bool gpu) {
  winrt::com_ptr<IDXGIAdapter1> adapter;
  winrt::com_ptr<IDXGIOutput> output;
  if (!FindCaptureOutput(monitor, adapter.put(), output.put())) return false;
  DXGI_OUTPUT_DESC desc{};
  // Duplication supplies unrotated surfaces. WGC handles rotated outputs.
  if (FAILED(output->GetDesc(&desc)) || !desc.AttachedToDesktop ||
      desc.Rotation != DXGI_MODE_ROTATION_IDENTITY) return false;
  auto selected = output.try_as<IDXGIOutput1>();
  if (!selected || !CreateCaptureDevice(adapter.get(), gpu, device_.put(), context_.put()))
    return false;
  gpu_ = gpu;
  bounds_ = desc.DesktopCoordinates;
  return SUCCEEDED(selected->DuplicateOutput(device_.get(), output_.put()));
}

DesktopDuplication::~DesktopDuplication() {
  if (mapped_) context_->Unmap(staging_.get(), 0);
}

int DesktopDuplication::next(DWORD timeout, NexDeskDesktopFrame& result) {
  DXGI_OUTDUPL_FRAME_INFO info{};
  winrt::com_ptr<IDXGIResource> resource;
  const HRESULT hr = output_->AcquireNextFrame(timeout, &info, resource.put());
  if (hr == DXGI_ERROR_WAIT_TIMEOUT) return 0;
  if (FAILED(hr)) return -1;
  AcquiredFrame acquired{output_.get()};
  if (info.LastMouseUpdateTime.QuadPart) separate_pointer_ = info.PointerPosition.Visible != FALSE;
  if (!separate_pointer_) {
    CURSORINFO cursor{}; cursor.cbSize = sizeof(cursor);
    if (!GetCursorInfo(&cursor) ||
        ((cursor.flags & CURSOR_SHOWING) && PtInRect(&bounds_, cursor.ptScreenPos))) return -1;
  }
  if ((mapped_ || retained_) && !info.LastPresentTime.QuadPart) return 0;  // Only the hardware pointer moved.
  auto texture = resource.try_as<ID3D11Texture2D>();
  if (!texture) return -1;
  D3D11_TEXTURE2D_DESC desc{}; texture->GetDesc(&desc);
  if (desc.Format != DXGI_FORMAT_B8G8R8A8_UNORM || desc.Width < 2 || desc.Height < 2 ||
      desc.Width > 8192 || desc.Height > 8192 || uint64_t(desc.Width) * desc.Height > 8192ULL * 4320 ||
      LONG(desc.Width) != bounds_.right - bounds_.left || LONG(desc.Height) != bounds_.bottom - bounds_.top) return -1;
  if (gpu_) {
    result = {nullptr, desc.Width, desc.Height, 0, bounds_.left, bounds_.top};
    retained_ = surface_.Retain(texture.get(), result);
    return retained_ ? 1 : -1;
  }
  if (mapped_) { context_->Unmap(staging_.get(), 0); mapped_ = false; }
  if (!staging_) {
    desc.BindFlags = desc.MiscFlags = 0; desc.CPUAccessFlags = D3D11_CPU_ACCESS_READ;
    desc.Usage = D3D11_USAGE_STAGING;
    if (FAILED(device_->CreateTexture2D(&desc, nullptr, staging_.put()))) return -1;
  }
  context_->CopyResource(staging_.get(), texture.get());
  D3D11_MAPPED_SUBRESOURCE read{};
  if (FAILED(context_->Map(staging_.get(), 0, D3D11_MAP_READ, 0, &read))) return -1;
  mapped_ = true;
  result = {static_cast<const uint8_t*>(read.pData), desc.Width, desc.Height, read.RowPitch,
            bounds_.left, bounds_.top};
  return 1;
}
