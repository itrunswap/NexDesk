#pragma once

#include "video_color.h"

#include <d3d11.h>
#include <dxgi.h>
#include <mfapi.h>
#include <mfidl.h>
#include <wrl/client.h>
#include <wrl/implements.h>

#include <array>
#include <chrono>
#include <condition_variable>
#include <cstring>
#include <mutex>

namespace nexdesk::mf {
using Microsoft::WRL::ComPtr;

inline bool SetSdrColor(IMFMediaType* type, VideoColorSpace color) {
  const bool full = color == VideoColorSpace::Bt709Full;
  return SUCCEEDED(type->SetUINT32(MF_MT_VIDEO_NOMINAL_RANGE,
                                  full ? MFNominalRange_0_255 : MFNominalRange_16_235)) &&
         SUCCEEDED(type->SetUINT32(MF_MT_YUV_MATRIX,
                                  full ? MFVideoTransferMatrix_BT709 : MFVideoTransferMatrix_BT601)) &&
         (!full || (SUCCEEDED(type->SetUINT32(MF_MT_VIDEO_PRIMARIES, MFVideoPrimaries_BT709)) &&
                    SUCCEEDED(type->SetUINT32(MF_MT_TRANSFER_FUNCTION, MFVideoTransFunc_sRGB))));
}

// Media Foundation may keep its callback alive past shutdown. It holds no
// codec pointer, and Stop detaches the event generator before MFT teardown.
class TransformEvents final
    : public Microsoft::WRL::RuntimeClass<Microsoft::WRL::RuntimeClassFlags<Microsoft::WRL::ClassicCom>,
                                          IMFAsyncCallback> {
 public:
  explicit TransformEvents(IMFMediaEventGenerator* generator) : generator_(generator) {}
  ~TransformEvents() { if (ready_) CloseHandle(ready_); }

  bool Start() { return ready_ && Arm(); }

  void Stop() {
    ComPtr<IMFMediaEventGenerator> generator;
    std::unique_lock lock(mutex_);
    generator.Swap(generator_);
    if (ready_) SetEvent(ready_);
    idle_.wait(lock, [this] { return !invoking_ && !arming_; });
  }

  DWORD WaitUntil(std::chrono::steady_clock::time_point deadline, MediaEventType& type) {
    for (;;) {
      std::unique_lock lock(mutex_);
      if (!generator_ || failed_) return WAIT_FAILED;
      if (count_) {
        const bool rearm = Pop(type);
        lock.unlock();
        return !rearm || Arm() ? WAIT_OBJECT_0 : WAIT_FAILED;
      }
      lock.unlock();
      const auto remaining = std::chrono::duration_cast<std::chrono::milliseconds>(
          deadline - std::chrono::steady_clock::now());
      if (remaining.count() <= 0) return WAIT_TIMEOUT;
      const DWORD result = WaitForSingleObject(ready_, static_cast<DWORD>(remaining.count()));
      if (result != WAIT_OBJECT_0) return result;
    }
  }

  STDMETHODIMP GetParameters(DWORD*, DWORD*) override { return E_NOTIMPL; }

  STDMETHODIMP Invoke(IMFAsyncResult* result) override {
    ComPtr<IMFMediaEventGenerator> generator;
    {
      const std::scoped_lock lock(mutex_);
      if (!generator_) return S_OK;
      generator = generator_;
      invoking_ = true;
    }
    ComPtr<IMFMediaEvent> event;
    MediaEventType type = MEUnknown;
    HRESULT status = S_OK;
    const bool valid = SUCCEEDED(generator->EndGetEvent(result, &event)) && event &&
        SUCCEEDED(event->GetStatus(&status)) && SUCCEEDED(status) &&
        SUCCEEDED(event->GetType(&type));
    generator.Reset();

    {
      const std::scoped_lock lock(mutex_);
      armed_ = invoking_ = false;
      idle_.notify_all();
      if (!generator_) return S_OK;
      if (valid) {
        queue_[(head_ + count_) % queue_.size()] = type;
        ++count_;
      } else {
        failed_ = true;
      }
      SetEvent(ready_);
    }
    if (valid) Arm();
    return S_OK;
  }

 private:
  // Keep one request pending. BeginGetEvent can re-enter Invoke, which
  // consumes that request but leaves rearming to this loop until Begin returns.
  bool Arm() {
    std::unique_lock lock(mutex_);
    while (generator_ && !failed_ && !arming_ && !armed_ && count_ < queue_.size()) {
      auto generator = generator_;
      arming_ = armed_ = true;
      lock.unlock();
      const HRESULT result = generator->BeginGetEvent(this, nullptr);
      generator.Reset();
      lock.lock();
      arming_ = false;
      if (FAILED(result)) {
        failed_ = true;
        SetEvent(ready_);
      }
      idle_.notify_all();
    }
    return generator_ && !failed_;
  }

  bool Pop(MediaEventType& type) {
    const bool full = count_ == queue_.size();
    type = queue_[head_];
    head_ = (head_ + 1) % queue_.size();
    if (--count_ == 0) ResetEvent(ready_);
    return full;
  }

  const HANDLE ready_ = CreateEventW(nullptr, TRUE, FALSE, nullptr);
  std::mutex mutex_;
  std::condition_variable idle_;
  ComPtr<IMFMediaEventGenerator> generator_;
  std::array<MediaEventType, 16> queue_{};
  size_t head_ = 0, count_ = 0;
  bool armed_ = false, arming_ = false, invoking_ = false, failed_ = false;
};

inline HRESULT EnumerateHardware(REFGUID category, ID3D11Device* device,
                                 MFT_REGISTER_TYPE_INFO* input, MFT_REGISTER_TYPE_INFO* output,
                                 IMFActivate*** list, UINT32* count) {
  constexpr UINT32 flags = MFT_ENUM_FLAG_HARDWARE | MFT_ENUM_FLAG_SORTANDFILTER;
  if (device) {
    // MFTEnum2 arrived in Windows 10 1709. Resolve it at runtime and keep the
    // legacy CPU path loadable on systems using an older mfplat.
    const auto symbol = GetProcAddress(GetModuleHandleW(L"mfplat.dll"), "MFTEnum2");
    decltype(&MFTEnum2) enumerate = nullptr;
    static_assert(sizeof(enumerate) == sizeof(symbol));
    std::memcpy(&enumerate, &symbol, sizeof(enumerate));
    if (!enumerate) return E_NOINTERFACE;
    ComPtr<IDXGIDevice> dxgi;
    ComPtr<IDXGIAdapter> adapter;
    DXGI_ADAPTER_DESC desc{};
    ComPtr<IMFAttributes> attributes;
    HRESULT result;
    if (FAILED(result = device->QueryInterface(IID_PPV_ARGS(&dxgi))) ||
        FAILED(result = dxgi->GetAdapter(&adapter)) ||
        FAILED(result = adapter->GetDesc(&desc)) ||
        FAILED(result = MFCreateAttributes(&attributes, 1)) ||
        FAILED(result = attributes->SetBlob(MFT_ENUM_ADAPTER_LUID,
            reinterpret_cast<const UINT8*>(&desc.AdapterLuid), sizeof(desc.AdapterLuid)))) return result;
    return enumerate(category, flags, input, output, attributes.Get(), list, count);
  }
  return MFTEnumEx(category, flags, input, output, list, count);
}

}  // namespace nexdesk::mf
