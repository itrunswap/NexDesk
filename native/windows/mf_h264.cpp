#include "mf_h264.h"
#include "capture_surface.h"

#include <windows.h>
#include <codecapi.h>
#include <icodecapi.h>
#include <mfapi.h>
#include <mferror.h>
#include <mfidl.h>
#include <wrl/client.h>
#include <wrl/implements.h>

#include <algorithm>
#include <chrono>
#include <cstring>
#include <iterator>
#include <memory>
#include <thread>
#include <utility>
#include <vector>

namespace {
using Microsoft::WRL::ComPtr;

constexpr DWORD kMaxEncodedSize = 16 * 1024 * 1024;
constexpr UINT32 kMaxFrameRate = 240;
constexpr DWORD kMaxOutputTypes = 64;
constexpr UINT32 kProfiles[] = {
    eAVEncH264VProfile_High, eAVEncH264VProfile_Main, eAVEncH264VProfile_Base,
};

// Media Foundation owns the callback until the input sample is released.
// Holding the slot here prevents the capture thread from overwriting NV12
// even when an asynchronous driver keeps several samples in flight.
class SurfaceLease final
    : public Microsoft::WRL::RuntimeClass<Microsoft::WRL::RuntimeClassFlags<Microsoft::WRL::ClassicCom>,
                                          IMFAsyncCallback> {
 public:
  explicit SurfaceLease(NexDeskGpuFrame frame) : frame_(std::move(frame)) {}
  STDMETHODIMP GetParameters(DWORD*, DWORD*) override { return E_NOTIMPL; }
  STDMETHODIMP Invoke(IMFAsyncResult*) override { return S_OK; }

 private:
  NexDeskGpuFrame frame_;
};

HRESULT EnumerateEncoders(ID3D11Device* device, MFT_REGISTER_TYPE_INFO* input,
                          MFT_REGISTER_TYPE_INFO* output, IMFActivate*** list, UINT32* count) {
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
    return enumerate(MFT_CATEGORY_VIDEO_ENCODER, flags, input, output, attributes.Get(), list, count);
  }
  return MFTEnumEx(MFT_CATEGORY_VIDEO_ENCODER, flags, input, output, list, count);
}

class Encoder {
 public:
  ~Encoder() {
    if (transform_) {
      transform_->ProcessMessage(MFT_MESSAGE_COMMAND_FLUSH, 0);
      transform_->ProcessMessage(MFT_MESSAGE_NOTIFY_END_STREAMING, 0);
    }
    events_.Reset();
    codec_.Reset();
    transform_.Reset();
    if (activation_) activation_->ShutdownObject();
    activation_.Reset();
    device_manager_.Reset();
    if (media_foundation_) MFShutdown();
    if (com_) CoUninitialize();
  }

  bool Start(UINT32 width, UINT32 height, UINT32 fps, UINT32 bitrate, UINT32 max_profile,
             ID3D11Device* device = nullptr, bool av1 = false) {
    if (width < 2 || height < 2 || width > 4096 || height > 4096 ||
        ((width | height) & 1) || width * height > 4096 * 2304 ||
        fps < 1 || fps > kMaxFrameRate || !bitrate ||
        (!av1 && std::find(std::begin(kProfiles), std::end(kProfiles), max_profile) == std::end(kProfiles)) ||
        FAILED(CoInitializeEx(nullptr, COINIT_MULTITHREADED))) {
      return false;
    }
    com_ = true;
    if (FAILED(MFStartup(MF_VERSION))) return false;
    media_foundation_ = true;
    if (device) {
      UINT token = 0;
      if (FAILED(MFCreateDXGIDeviceManager(&token, &device_manager_)) ||
          FAILED(device_manager_->ResetDevice(device, token))) return false;
    }
    fps_ = fps;
    av1_ = av1;
    width_ = width;
    height_ = height;
    nv12_size_ = width * height * 3 / 2;
    bitrate_ = bitrate;
    MFT_REGISTER_TYPE_INFO input{MFMediaType_Video, MFVideoFormat_NV12};
    MFT_REGISTER_TYPE_INFO output{MFMediaType_Video, Subtype()};
    IMFActivate** list = nullptr;
    UINT32 count = 0;
    if (FAILED(EnumerateEncoders(device, &input, &output, &list, &count))) {
      return false;
    }
    bool ready = false;
    for (UINT32 index = 0; index < count; ++index) {
      if (!ready) {
        activation_ = list[index];
        if (SUCCEEDED(activation_->ActivateObject(IID_PPV_ARGS(&transform_)))) {
          profile_ = max_profile;
          ready = Configure();
        }
        if (!ready) {
          events_.Reset();
          codec_.Reset();
          transform_.Reset();
          activation_->ShutdownObject();
          activation_.Reset();
        }
      }
      list[index]->Release();
    }
    CoTaskMemFree(list);
    return ready;
  }

  bool SetBitrate(UINT32 bitrate) {
    if (!bitrate || !codec_) return false;
    VARIANT value{};
    value.vt = VT_UI4;
    value.ulVal = bitrate;
    if (FAILED(codec_->SetValue(&CODECAPI_AVEncCommonMeanBitRate, &value))) return false;
    bitrate_ = bitrate;
    return true;
  }

  UINT32 profile() const { return profile_; }

  int Encode(const uint8_t* pixels, size_t size, int64_t timestamp_us, bool key_frame,
             NexDeskEncodedFrame* output) {
    if (!pixels || size != nv12_size_ || device_manager_) return -1;
    return Encode(pixels, nullptr, timestamp_us, key_frame, output);
  }

  int Encode(const NexDeskGpuFrame& frame, int64_t timestamp_us, bool key_frame,
             NexDeskEncodedFrame* output) {
    if (!frame || !device_manager_) return -1;
    return Encode(nullptr, &frame, timestamp_us, key_frame, output);
  }

 private:
  friend struct EncoderTest;

  int Encode(const uint8_t* pixels, const NexDeskGpuFrame* frame, int64_t timestamp_us,
             bool key_frame, NexDeskEncodedFrame* output) {
    if (!output || timestamp_us < 0 || timestamp_us > INT64_MAX / 10) return -1;
    *output = {};
    if (!events_) {
      const auto submitted = Submit(pixels, frame, timestamp_us, key_frame);
      if (submitted == MF_E_NOTACCEPTING) return Receive(output) < 0 ? -1 : 2;
      if (FAILED(submitted)) return -1;
      return Receive(output);
    }

    bool submitted = false;
    const auto deadline = std::chrono::steady_clock::now() + std::chrono::milliseconds(20);
    while (std::chrono::steady_clock::now() < deadline) {
      if (pending_inputs_ && !submitted) {
        if (FAILED(Submit(pixels, frame, timestamp_us, key_frame))) return -1;
        submitted = true;
        --pending_inputs_;
      }
      ComPtr<IMFMediaEvent> event;
      const auto result = events_->GetEvent(MF_EVENT_FLAG_NO_WAIT, &event);
      if (result == MF_E_NO_EVENTS_AVAILABLE) {
        std::this_thread::sleep_for(std::chrono::milliseconds(1));
        continue;
      }
      if (FAILED(result)) return -1;
      MediaEventType type = MEUnknown;
      HRESULT status = S_OK;
      if (FAILED(event->GetStatus(&status)) || FAILED(status) ||
          FAILED(event->GetType(&type))) {
        return -1;
      }
      if (type == METransformNeedInput) ++pending_inputs_;
      if (type == METransformHaveOutput) {
        const int ready = Receive(output);
        if (ready < 0) return -1;
        if (ready > 0) return submitted ? 1 : 2;
      }
    }
    return submitted ? 0 : 2;
  }

  void RequestKeyFrame(bool key_frame) {
    if (key_frame && codec_) {
      VARIANT force{};
      force.vt = VT_UI4;
      force.ulVal = 1;
      codec_->SetValue(&CODECAPI_AVEncVideoForceKeyFrame, &force);
    }
  }

  const GUID& Subtype() const { return av1_ ? MFVideoFormat_AV1 : MFVideoFormat_H264; }

  bool Configure() {
    ComPtr<IMFAttributes> attributes;
    if (FAILED(transform_->GetAttributes(&attributes))) return false;
    UINT32 async = 0;
    attributes->GetUINT32(MF_TRANSFORM_ASYNC, &async);
    if (async && (FAILED(attributes->SetUINT32(MF_TRANSFORM_ASYNC_UNLOCK, TRUE)) ||
                  FAILED(transform_.As(&events_)))) {
      return false;
    }
    if (device_manager_) {
      UINT32 aware = FALSE;
      if (FAILED(attributes->GetUINT32(MF_SA_D3D11_AWARE, &aware)) || !aware ||
          FAILED(transform_->ProcessMessage(MFT_MESSAGE_SET_D3D_MANAGER,
              reinterpret_cast<ULONG_PTR>(device_manager_.Get())))) return false;
    }
    attributes->SetUINT32(MF_LOW_LATENCY, TRUE);
    if (SUCCEEDED(transform_.As(&codec_))) {
      VARIANT low_latency{};
      low_latency.vt = VT_BOOL;
      low_latency.boolVal = VARIANT_TRUE;
      codec_->SetValue(&CODECAPI_AVLowLatencyMode, &low_latency);
      VARIANT no_b_frames{};
      no_b_frames.vt = VT_UI4;
      codec_->SetValue(&CODECAPI_AVEncMPVDefaultBPictureCount, &no_b_frames);
      VARIANT rate_control{};
      rate_control.vt = VT_UI4;
      // Stay within the bandwidth granted by WebRTC when the driver supports CBR.
      rate_control.ulVal = eAVEncCommonRateControlMode_CBR;
      codec_->SetValue(&CODECAPI_AVEncCommonRateControlMode, &rate_control);
    }
    const auto ids = transform_->GetStreamIDs(1, &input_id_, 1, &output_id_);
    if (ids == E_NOTIMPL) input_id_ = output_id_ = 0;
    else if (FAILED(ids)) return false;
    // Prefer output first as required by Microsoft's H.264 MFT. Some hardware
    // drivers require NV12 to be set before they expose their output types.
    const UINT32 limit = profile_;
    if (!SetType(true, true)) {
      profile_ = limit;
      if (!SetType(false) || !SetType(true)) return false;
    }
    return SUCCEEDED(transform_->ProcessMessage(MFT_MESSAGE_NOTIFY_BEGIN_STREAMING, 0)) &&
           SUCCEEDED(transform_->ProcessMessage(MFT_MESSAGE_NOTIFY_START_OF_STREAM, 0));
  }

  bool SetType(bool output, bool configure_input = false) {
    if (av1_) {
      const auto profile = eAVEncAV1VProfile_Main_420_8;
      return SetMediaType(output, profile) && (!configure_input || SetMediaType(false, profile));
    }
    if (!output) return SetMediaType(false, profile_);
    const UINT32 limit = profile_;
    for (UINT32 profile : kProfiles) {
      if (profile <= limit && SetMediaType(true, profile) &&
          (!configure_input || SetMediaType(false, profile))) {
        return true;
      }
    }
    return false;
  }

  bool SetMediaType(bool output, UINT32 profile) {
    ComPtr<IMFMediaType> type;
    if (FAILED(MFCreateMediaType(&type)) ||
        FAILED(type->SetGUID(MF_MT_MAJOR_TYPE, MFMediaType_Video)) ||
        FAILED(type->SetGUID(MF_MT_SUBTYPE, output ? Subtype() : MFVideoFormat_NV12)) ||
        FAILED(MFSetAttributeSize(type.Get(), MF_MT_FRAME_SIZE, width_, height_)) ||
        FAILED(MFSetAttributeRatio(type.Get(), MF_MT_FRAME_RATE, fps_, 1)) ||
        FAILED(MFSetAttributeRatio(type.Get(), MF_MT_PIXEL_ASPECT_RATIO, 1, 1)) ||
        FAILED(type->SetUINT32(MF_MT_INTERLACE_MODE, MFVideoInterlace_Progressive))) {
      return false;
    }
    if (output && FAILED(type->SetUINT32(MF_MT_AVG_BITRATE, bitrate_))) {
      return false;
    }
    // Desktop SDR RGB is converted by libyuv's studio-range BT.601 matrix.
    // Primaries/transfer describe RGB, separately from the YUV matrix.
    type->SetUINT32(MF_MT_VIDEO_NOMINAL_RANGE, MFNominalRange_16_235);
    type->SetUINT32(MF_MT_YUV_MATRIX, MFVideoTransferMatrix_BT601);
    type->SetUINT32(MF_MT_VIDEO_PRIMARIES, MFVideoPrimaries_BT709);
    type->SetUINT32(MF_MT_TRANSFER_FUNCTION, MFVideoTransFunc_sRGB);
    const auto apply = [&] {
      return output ? SetOutputType(type.Get(), profile)
                    : SUCCEEDED(transform_->SetInputType(input_id_, type.Get(), 0));
    };
    if (apply()) return true;
    // Some hardware transforms accept only the minimal media type.
    for (const GUID* key : {&MF_MT_VIDEO_NOMINAL_RANGE, &MF_MT_YUV_MATRIX,
                            &MF_MT_VIDEO_PRIMARIES, &MF_MT_TRANSFER_FUNCTION}) {
      type->DeleteItem(*key);
    }
    return apply();
  }

  bool SetOutputType(IMFMediaType* type, UINT32 profile) {
    if (FAILED(type->SetUINT32(MF_MT_MPEG2_PROFILE, profile))) return false;
    if (codec_ && !av1_) {
      VARIANT cabac{};
      cabac.vt = VT_BOOL;
      cabac.boolVal = profile == eAVEncH264VProfile_Base ? VARIANT_FALSE : VARIANT_TRUE;
      codec_->SetValue(&CODECAPI_AVEncH264CABACEnable, &cabac);
    }
    if (FAILED(transform_->SetOutputType(output_id_, type, 0))) return false;
    profile_ = profile;
    return true;
  }

  HRESULT Submit(const uint8_t* pixels, const NexDeskGpuFrame* frame, int64_t timestamp_us,
                 bool key_frame) {
    ComPtr<IMFSample> sample;
    ComPtr<IMFMediaBuffer> buffer;
    HRESULT result;
    if (frame) {
      ComPtr<IMFTrackedSample> tracked;
      auto lease = Microsoft::WRL::Make<SurfaceLease>(*frame);
      if (!lease) return E_OUTOFMEMORY;
      if (FAILED(result = MFCreateTrackedSample(&tracked)) ||
          FAILED(result = tracked.As(&sample)) ||
          FAILED(result = MFCreateDXGISurfaceBuffer(__uuidof(ID3D11Texture2D),
              (*frame)->texture.Get(), 0, FALSE, &buffer)) ||
          FAILED(result = tracked->SetAllocator(lease.Get(), nullptr))) return result;
    } else {
      if (FAILED(result = MFCreateSample(&sample)) ||
          FAILED(result = MFCreateMemoryBuffer(nv12_size_, &buffer))) return result;
      BYTE* destination = nullptr;
      if (FAILED(result = buffer->Lock(&destination, nullptr, nullptr))) return result;
      std::memcpy(destination, pixels, nv12_size_);
      if (FAILED(result = buffer->Unlock())) return result;
    }
    const auto duration = 10'000'000LL / fps_;
    const auto timestamp = timestamp_us * 10;
    if (FAILED(result = buffer->SetCurrentLength(nv12_size_)) ||
        FAILED(result = sample->AddBuffer(buffer.Get())) ||
        FAILED(result = sample->SetSampleTime(timestamp)) ||
        FAILED(result = sample->SetSampleDuration(duration))) return result;
    RequestKeyFrame(key_frame);
    result = transform_->ProcessInput(input_id_, sample.Get(), 0);
    return result;
  }

  int Receive(NexDeskEncodedFrame* frame) {
    constexpr int kStreamChanged = -2;
    const auto result = ReadOutput(frame, kStreamChanged);
    if (result != kStreamChanged) return result;
    // Renegotiate once per output request. A second change goes to software fallback.
    if (!RefreshOutputType() && !SetType(true)) return -1;
    return ReadOutput(frame, -1);
  }

  bool RefreshOutputType() {
    const UINT32 active = profile_;
    std::vector<ComPtr<IMFMediaType>> lower_profiles;
    // Some drivers repeat an incompatible type instead of reporting MF_E_NO_MORE_TYPES.
    for (DWORD index = 0; index < kMaxOutputTypes; ++index) {
      ComPtr<IMFMediaType> type;
      if (FAILED(transform_->GetOutputAvailableType(output_id_, index, &type)) || !type) break;
      GUID subtype{};
      UINT32 width = 0, height = 0, profile = active;
      if (FAILED(type->GetGUID(MF_MT_SUBTYPE, &subtype)) || subtype != Subtype()) continue;
      if (SUCCEEDED(MFGetAttributeSize(type.Get(), MF_MT_FRAME_SIZE, &width, &height)) &&
          (width != width_ || height != height_)) {
        continue;
      }
      if (FAILED(type->GetUINT32(MF_MT_MPEG2_PROFILE, &profile))) profile = active;
      if (profile > active || (av1_ && profile != active)) continue;
      if (FAILED(MFSetAttributeSize(type.Get(), MF_MT_FRAME_SIZE, width_, height_)) ||
          FAILED(MFSetAttributeRatio(type.Get(), MF_MT_FRAME_RATE, fps_, 1)) ||
          FAILED(type->SetUINT32(MF_MT_AVG_BITRATE, bitrate_))) {
        continue;
      }
      if (profile == active) {
        if (SetOutputType(type.Get(), active)) return true;
      } else {
        lower_profiles.push_back(std::move(type));
      }
    }
    for (UINT32 profile : kProfiles) {
      if (profile >= active) continue;
      for (const auto& type : lower_profiles) {
        UINT32 candidate = 0;
        if (SUCCEEDED(type->GetUINT32(MF_MT_MPEG2_PROFILE, &candidate)) &&
            candidate == profile && SetOutputType(type.Get(), profile)) {
          return true;
        }
      }
    }
    return false;
  }

  int ReadOutput(NexDeskEncodedFrame* frame, int stream_changed) {
    MFT_OUTPUT_STREAM_INFO info{};
    if (FAILED(transform_->GetOutputStreamInfo(output_id_, &info))) return -1;
    ComPtr<IMFSample> supplied;
    if (!(info.dwFlags & (MFT_OUTPUT_STREAM_PROVIDES_SAMPLES |
                         MFT_OUTPUT_STREAM_CAN_PROVIDE_SAMPLES))) {
      ComPtr<IMFMediaBuffer> buffer;
      const auto size = (std::max)(info.cbSize, nv12_size_);
      if (size > kMaxEncodedSize || FAILED(MFCreateSample(&supplied)) ||
          FAILED(MFCreateMemoryBuffer(size, &buffer)) ||
          FAILED(supplied->AddBuffer(buffer.Get()))) return -1;
    }
    MFT_OUTPUT_DATA_BUFFER output{output_id_, supplied.Get(), 0, nullptr};
    DWORD status = 0;
    const auto result = transform_->ProcessOutput(0, 1, &output, &status);
    ComPtr<IMFCollection> events;
    events.Attach(output.pEvents);
    ComPtr<IMFSample> produced;
    if (output.pSample && output.pSample != supplied.Get()) produced.Attach(output.pSample);
    if (result == MF_E_TRANSFORM_NEED_MORE_INPUT) return 0;
    if (result == MF_E_TRANSFORM_STREAM_CHANGE) return stream_changed;
    if (FAILED(result) || !output.pSample) return -1;
    ComPtr<IMFMediaBuffer> buffer;
    if (FAILED(output.pSample->ConvertToContiguousBuffer(&buffer))) return -1;
    DWORD size = 0;
    if (FAILED(buffer->GetCurrentLength(&size)) || size > kMaxEncodedSize) return -1;
    if (size == 0) return 0;
    bytes_.resize(size);
    BYTE* bytes = nullptr;
    if (FAILED(buffer->Lock(&bytes, nullptr, nullptr))) return -1;
    std::memcpy(bytes_.data(), bytes, size);
    if (FAILED(buffer->Unlock())) return -1;
    UINT32 key = 0;
    output.pSample->GetUINT32(MFSampleExtension_CleanPoint, &key);
    LONGLONG timestamp = 0;
    if (FAILED(output.pSample->GetSampleTime(&timestamp))) return -1;
    *frame = {bytes_.data(), bytes_.size(), key, timestamp / 10};
    return 1;
  }

  bool com_ = false;
  bool media_foundation_ = false;
  bool av1_ = false;
  UINT32 pending_inputs_ = 0;
  DWORD input_id_ = 0, output_id_ = 0;
  UINT32 fps_ = 30;
  UINT32 profile_ = eAVEncH264VProfile_Base;
  UINT32 width_ = 0, height_ = 0, bitrate_ = 0;
  DWORD nv12_size_ = 0;
  ComPtr<IMFDXGIDeviceManager> device_manager_;
  ComPtr<IMFActivate> activation_;
  ComPtr<IMFTransform> transform_;
  ComPtr<IMFMediaEventGenerator> events_;
  ComPtr<ICodecAPI> codec_;
  std::vector<uint8_t> bytes_;
};
}  // namespace

extern "C" void* nexdesk_mf_h264_open(uint32_t width, uint32_t height, uint32_t fps, uint32_t bitrate) {
  return nexdesk_mf_h264_open_with_profile(width, height, fps, bitrate, eAVEncH264VProfile_High);
}

extern "C" void* nexdesk_mf_h264_open_with_profile(uint32_t width, uint32_t height, uint32_t fps,
                                                   uint32_t bitrate, uint32_t max_profile) {
  try {
    auto encoder = std::make_unique<Encoder>();
    if (!encoder->Start(width, height, fps, bitrate, max_profile)) return nullptr;
    return encoder.release();
  } catch (...) {
    return nullptr;
  }
}

extern "C" uint32_t nexdesk_mf_h264_profile(void* handle) {
  return handle ? static_cast<Encoder*>(handle)->profile() : 0;
}

extern "C" void* nexdesk_gpu_frame_device(const void* frame) {
  if (!frame) return nullptr;
  ComPtr<ID3D11Device> device;
  (*static_cast<const NexDeskGpuFrame*>(frame))->texture->GetDevice(&device);
  return device.Get();  // The texture keeps the device alive.
}

extern "C" void nexdesk_gpu_frame_release(void* frame) {
  delete static_cast<NexDeskGpuFrame*>(frame);
}

extern "C" void* nexdesk_mf_h264_open_dxgi(uint32_t width, uint32_t height, uint32_t fps,
    uint32_t bitrate, uint32_t max_profile, void* device) {
  if (!device) return nullptr;
  try {
    auto encoder = std::make_unique<Encoder>();
    if (encoder->Start(width, height, fps, bitrate, max_profile, static_cast<ID3D11Device*>(device)))
      return encoder.release();
  } catch (...) {}
  return nullptr;
}

extern "C" void* nexdesk_mf_av1_open(uint32_t width, uint32_t height, uint32_t fps,
    uint32_t bitrate, void* device) {
  try {
    auto encoder = std::make_unique<Encoder>();
    if (encoder->Start(width, height, fps, bitrate, eAVEncAV1VProfile_Main_420_8,
                       static_cast<ID3D11Device*>(device), true)) return encoder.release();
  } catch (...) {}
  return nullptr;
}

extern "C" int32_t nexdesk_mf_h264_encode_dxgi(void* handle, const void* frame, int64_t timestamp_us,
    uint32_t key_frame, NexDeskEncodedFrame* output) {
  if (!handle || !frame) return -1;
  try {
    return static_cast<Encoder*>(handle)->Encode(*static_cast<const NexDeskGpuFrame*>(frame),
        timestamp_us, key_frame != 0, output);
  } catch (...) { return -1; }
}

extern "C" int32_t nexdesk_mf_h264_set_bitrate(void* handle, uint32_t bitrate) {
  try { return handle && static_cast<Encoder*>(handle)->SetBitrate(bitrate); }
  catch (...) { return 0; }
}

extern "C" int32_t nexdesk_mf_h264_encode(void* handle, const uint8_t* nv12,
                                        size_t size, int64_t timestamp_us, uint32_t key_frame,
                                        NexDeskEncodedFrame* output) {
  if (!handle) return -1;
  try {
    return static_cast<Encoder*>(handle)->Encode(nv12, size, timestamp_us, key_frame != 0, output);
  } catch (...) {
    return -1;
  }
}

extern "C" void nexdesk_mf_h264_close(void* handle) {
  delete static_cast<Encoder*>(handle);
}
