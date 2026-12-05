#include "mf_h264.h"
#include "encoder_rate.h"
#include "capture_surface.h"
#include "mf_transform.h"

#include <windows.h>
#include <codecapi.h>
#include <icodecapi.h>
#include <mfapi.h>
#include <mferror.h>
#include <mfidl.h>
#include <wrl/client.h>
#include <wrl/implements.h>

#include <algorithm>
#include <array>
#include <chrono>
#include <cstring>
#include <iterator>
#include <memory>
#include <utility>
#include <vector>

namespace {
using Microsoft::WRL::ComPtr;
using nexdesk::mf::TransformEvents;

constexpr DWORD kMaxEncodedSize = 16 * 1024 * 1024;
constexpr UINT32 kMaxFrameRate = 240;
constexpr DWORD kMaxOutputTypes = 64;
constexpr auto kEncodeTimeout = std::chrono::milliseconds(20);
constexpr UINT32 kProfiles[] = {
    eAVEncH264VProfile_High, eAVEncH264VProfile_Main, eAVEncH264VProfile_Base,
};

enum class Format : uint32_t { H264 = 1, Hevc = 2, Av1 = 3 };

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

class Encoder {
 public:
  ~Encoder() {
    ReleaseTransform();
    device_manager_.Reset();
    if (media_foundation_) MFShutdown();
    if (com_) CoUninitialize();
  }

  bool Start(UINT32 width, UINT32 height, UINT32 fps, UINT32 bitrate, UINT32 max_profile,
             ID3D11Device* device = nullptr, Format format = Format::H264,
             bool software = false, VideoColorSpace color_space = VideoColorSpace::Bt601Studio,
             UINT32 max_qp = 0, bool prefer_peak_vbr = false, bool relayed = false) {
    if (width < 2 || height < 2 || width > 4096 || height > 4096 ||
        ((width | height) & 1) || width * height > 4096 * 2304 ||
        fps < 1 || fps > kMaxFrameRate || !bitrate ||
        (max_qp && (max_qp < 12 || max_qp > 51)) ||
        (format == Format::H264 && std::find(std::begin(kProfiles), std::end(kProfiles), max_profile) == std::end(kProfiles)) ||
        (software && (device || format != Format::H264)) ||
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
    format_ = format;
    width_ = width;
    height_ = height;
    nv12_size_ = width * height * 3 / 2;
    bitrate_ = bitrate;
    relayed_ = relayed;
    color_space_ = color_space;
    max_qp_ = max_qp;
    MFT_REGISTER_TYPE_INFO input{MFMediaType_Video, MFVideoFormat_NV12};
    MFT_REGISTER_TYPE_INFO output{MFMediaType_Video, Subtype()};
    IMFActivate** list = nullptr;
    UINT32 count = 0;
    const auto enumeration = software
        ? MFTEnumEx(MFT_CATEGORY_VIDEO_ENCODER, MFT_ENUM_FLAG_SYNCMFT | MFT_ENUM_FLAG_SORTANDFILTER,
                    &input, &output, &list, &count)
        : nexdesk::mf::EnumerateHardware(MFT_CATEGORY_VIDEO_ENCODER, device,
                                        &input, &output, &list, &count);
    if (FAILED(enumeration)) {
      return false;
    }
    bool ready = false;
    for (UINT32 index = 0; index < count; ++index) {
      if (!ready) {
        for (const bool peak : {prefer_peak_vbr, false}) {
          activation_ = list[index];
          if (SUCCEEDED(activation_->ActivateObject(IID_PPV_ARGS(&transform_)))) {
            profile_ = max_profile;
            ready = Configure(peak);
          }
          if (!ready) ReleaseTransform();
          if (ready || !peak) break;
        }
      }
      list[index]->Release();
    }
    CoTaskMemFree(list);
    return ready;
  }

  bool SetBitrate(UINT32 bitrate) {
    if (!bitrate || !codec_) return false;
    const UINT32 old_peak = PeakBitrate(bitrate_);
    const UINT32 peak = PeakBitrate(bitrate);
    const bool raise_peak = peak_vbr_ && peak > old_peak;
    if (raise_peak && !SetProperty(CODECAPI_AVEncCommonMaxBitRate, peak)) return false;
    if (!SetProperty(CODECAPI_AVEncCommonMeanBitRate, bitrate)) {
      if (raise_peak) SetProperty(CODECAPI_AVEncCommonMaxBitRate, old_peak);
      return false;
    }
    if (peak_vbr_ && peak < old_peak && !SetProperty(CODECAPI_AVEncCommonMaxBitRate, peak)) {
      SetProperty(CODECAPI_AVEncCommonMeanBitRate, bitrate_);
      return false;
    }
    bitrate_ = bitrate;
    return true;
  }

  UINT32 profile() const { return profile_; }
  bool peak_vbr() const { return peak_vbr_; }

  int Encode(const uint8_t* pixels, size_t size, int64_t timestamp_us, bool key_frame,
             NexDeskEncodedFrame* output) {
    if (!pixels || size != nv12_size_ || device_manager_) return -1;
    return CheckPeak(Encode(pixels, nullptr, timestamp_us, key_frame, output), output);
  }

  int Encode(const NexDeskGpuFrame& frame, int64_t timestamp_us, bool key_frame,
             NexDeskEncodedFrame* output) {
    if (!frame || !device_manager_ || frame->color_space != color_space_) return -1;
    return CheckPeak(Encode(nullptr, &frame, timestamp_us, key_frame, output), output);
  }

 private:
  friend struct EncoderTest;

  void ReleaseTransform() {
    if (events_) events_->Stop();
    if (transform_) {
      transform_->ProcessMessage(MFT_MESSAGE_COMMAND_FLUSH, 0);
      transform_->ProcessMessage(MFT_MESSAGE_NOTIFY_END_STREAMING, 0);
    }
    events_.Reset();
    codec_.Reset();
    transform_.Reset();
    if (activation_) activation_->ShutdownObject();
    activation_.Reset();
    pending_inputs_ = 0;
    peak_timestamp_ = -1;
    peak_credit_bits_ = 0;
  }

  UINT32 PeakBitrate(UINT32 mean) const {
    return NexDeskPeakBitrate(mean, relayed_);
  }

  static UINT32 BufferSize(UINT32 mean) { return (std::max)(mean / 8, 256u * 1024); }

  int CheckPeak(int status, NexDeskEncodedFrame* output) {
    if (!peak_vbr_ || status < 1 || !output->size) return status;
    if (output->timestamp_us < 0) return -1;
    // Some drivers accept VBR properties but violate their own VBV when a
    // frame cannot meet both the QP bound and the peak. Keep this unit off the
    // wire and reopen in CBR with an IDR instead of accumulating a send queue.
    const uint64_t capacity = uint64_t{BufferSize(bitrate_)} * 8;
    if (peak_timestamp_ < 0) {
      peak_credit_bits_ = capacity;
    } else {
      const auto elapsed = std::clamp<int64_t>(output->timestamp_us - peak_timestamp_, 0, 1'000'000);
      const auto refill = uint64_t{PeakBitrate(bitrate_)} * uint64_t(elapsed) / 1'000'000;
      peak_credit_bits_ = (std::min)(capacity, peak_credit_bits_ + refill);
    }
    peak_timestamp_ = (std::max)(peak_timestamp_, output->timestamp_us);
    const auto cost = uint64_t(output->size) * 8;
    if (cost > peak_credit_bits_) {
      *output = {};
      return NEXDESK_ENCODE_PEAK_EXCEEDED;
    }
    peak_credit_bits_ -= cost;
    return status;
  }

  bool SetProperty(const GUID& key, UINT32 value) {
    VARIANT setting{};
    setting.vt = VT_UI4;
    setting.ulVal = value;
    return SUCCEEDED(codec_->SetValue(&key, &setting));
  }

  void SetQp(const GUID& key, UINT32 qp) {
    if (SetProperty(key, qp) || format_ == Format::Av1) return;
    // Drivers accepting packed bounds use the same QP for I, P and B pictures.
    VARIANT setting{};
    setting.vt = VT_UI8;
    setting.ullVal = uint64_t{qp} | (uint64_t{qp} << 16) | (uint64_t{qp} << 32);
    codec_->SetValue(&key, &setting);
  }

  bool ConfigureRateControl(bool prefer_peak_vbr) {
    peak_vbr_ = prefer_peak_vbr &&
        SetProperty(CODECAPI_AVEncCommonRateControlMode, eAVEncCommonRateControlMode_PeakConstrainedVBR);
    if (peak_vbr_) {
      // Discard a partially configured VBR transform and reopen it in CBR.
      if (!SetProperty(CODECAPI_AVEncCommonMaxBitRate, PeakBitrate(bitrate_)) ||
          !SetProperty(CODECAPI_AVEncCommonMeanBitRate, bitrate_)) return false;
      SetProperty(CODECAPI_AVEncCommonBufferSize, BufferSize(bitrate_));
    } else {
      SetProperty(CODECAPI_AVEncCommonRateControlMode, eAVEncCommonRateControlMode_CBR);
      SetProperty(CODECAPI_AVEncCommonMeanBitRate, bitrate_);
    }
    if (peak_vbr_ && max_qp_) {
      SetQp(CODECAPI_AVEncVideoMinQP, 12);
      SetQp(CODECAPI_AVEncVideoMaxQP, max_qp_);
      SetProperty(CODECAPI_AVEncCommonQualityVsSpeed, 33);
    }
    return true;
  }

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
    const auto deadline = std::chrono::steady_clock::now() + kEncodeTimeout;
    while (std::chrono::steady_clock::now() < deadline) {
      if (pending_inputs_ && !submitted) {
        if (FAILED(Submit(pixels, frame, timestamp_us, key_frame))) return -1;
        submitted = true;
        --pending_inputs_;
      }
      MediaEventType type = MEUnknown;
      const DWORD result = events_->WaitUntil(deadline, type);
      if (result == WAIT_TIMEOUT) break;
      if (result != WAIT_OBJECT_0) return -1;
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

  const GUID& Subtype() const {
    switch (format_) {
      case Format::Hevc: return MFVideoFormat_HEVC;
      case Format::Av1: return MFVideoFormat_AV1;
      default: return MFVideoFormat_H264;
    }
  }

  bool Configure(bool prefer_peak_vbr = false) {
    peak_vbr_ = false;
    ComPtr<IMFAttributes> attributes;
    if (FAILED(transform_->GetAttributes(&attributes))) return false;
    ComPtr<IMFMediaEventGenerator> generator;
    UINT32 async = 0;
    attributes->GetUINT32(MF_TRANSFORM_ASYNC, &async);
    if (async && (FAILED(attributes->SetUINT32(MF_TRANSFORM_ASYNC_UNLOCK, TRUE)) ||
                  FAILED(transform_.As(&generator)))) {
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
      if (!ConfigureRateControl(prefer_peak_vbr)) return false;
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
    if (FAILED(transform_->ProcessMessage(MFT_MESSAGE_NOTIFY_BEGIN_STREAMING, 0)) ||
        FAILED(transform_->ProcessMessage(MFT_MESSAGE_NOTIFY_START_OF_STREAM, 0))) return false;
    if (!generator) return true;
    auto events = Microsoft::WRL::Make<TransformEvents>(generator.Get());
    if (!events || !events->Start()) {
      transform_->ProcessMessage(MFT_MESSAGE_COMMAND_FLUSH, 0);
      transform_->ProcessMessage(MFT_MESSAGE_NOTIFY_END_STREAMING, 0);
      return false;
    }
    events_ = std::move(events);
    return true;
  }

  bool SetType(bool output, bool configure_input = false) {
    if (format_ != Format::H264) {
      const UINT32 profile = format_ == Format::Av1
          ? UINT32(eAVEncAV1VProfile_Main_420_8) : UINT32(eAVEncH265VProfile_Main_420_8);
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
    if (!nexdesk::mf::SetSdrColor(type.Get(), color_space_) && color_space_ == VideoColorSpace::Bt709Full)
      return false;
    const auto apply = [&] {
      return output ? SetOutputType(type.Get(), profile)
                    : SUCCEEDED(transform_->SetInputType(input_id_, type.Get(), 0));
    };
    if (apply()) return true;
    if (color_space_ == VideoColorSpace::Bt709Full) return false;
    // The legacy BT.601 path can use a minimal media type on older hardware.
    for (const GUID* key : {&MF_MT_VIDEO_NOMINAL_RANGE, &MF_MT_YUV_MATRIX,
                            &MF_MT_VIDEO_PRIMARIES, &MF_MT_TRANSFER_FUNCTION}) {
      type->DeleteItem(*key);
    }
    return apply();
  }

  bool SetOutputType(IMFMediaType* type, UINT32 profile) {
    if (FAILED(type->SetUINT32(MF_MT_MPEG2_PROFILE, profile))) return false;
    if (codec_ && format_ == Format::H264) {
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
      if (profile > active || (format_ != Format::H264 && profile != active)) continue;
      if (FAILED(MFSetAttributeSize(type.Get(), MF_MT_FRAME_SIZE, width_, height_)) ||
          FAILED(MFSetAttributeRatio(type.Get(), MF_MT_FRAME_RATE, fps_, 1)) ||
          FAILED(type->SetUINT32(MF_MT_AVG_BITRATE, bitrate_)) ||
          (!nexdesk::mf::SetSdrColor(type.Get(), color_space_) && color_space_ == VideoColorSpace::Bt709Full)) {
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
  bool peak_vbr_ = false;
  bool relayed_ = false;
  int64_t peak_timestamp_ = -1;
  uint64_t peak_credit_bits_ = 0;
  Format format_ = Format::H264;
  VideoColorSpace color_space_ = VideoColorSpace::Bt601Studio;
  UINT32 pending_inputs_ = 0;
  DWORD input_id_ = 0, output_id_ = 0;
  UINT32 fps_ = 30;
  UINT32 profile_ = eAVEncH264VProfile_Base;
  UINT32 width_ = 0, height_ = 0, bitrate_ = 0;
  UINT32 max_qp_ = 0;
  DWORD nv12_size_ = 0;
  ComPtr<IMFDXGIDeviceManager> device_manager_;
  ComPtr<IMFActivate> activation_;
  ComPtr<IMFTransform> transform_;
  ComPtr<TransformEvents> events_;
  ComPtr<ICodecAPI> codec_;
  std::vector<uint8_t> bytes_;
};
}  // namespace

extern "C" void* nexdesk_mf_encoder_open_config(const NexDeskMfEncoderConfig* config) {
  return nexdesk_mf_encoder_open_for_path(config, 0);
}

extern "C" void* nexdesk_mf_encoder_open_for_path(const NexDeskMfEncoderConfig* config,
                                                    uint32_t relayed) {
  if (!config || config->codec < uint32_t(Format::H264) || config->codec > uint32_t(Format::Av1) ||
      config->color_space > uint32_t(VideoColorSpace::Bt709Full)) return nullptr;
  try {
    auto encoder = std::make_unique<Encoder>();
    if (encoder->Start(config->width, config->height, config->fps, config->bitrate, config->max_profile,
        static_cast<ID3D11Device*>(config->device), static_cast<Format>(config->codec),
        config->software != 0, static_cast<VideoColorSpace>(config->color_space), config->max_qp,
        config->prefer_peak_vbr != 0, relayed != 0)) return encoder.release();
  } catch (...) {}
  return nullptr;
}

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

extern "C" int32_t nexdesk_mf_encoder_peak_vbr(const void* handle) {
  return handle && static_cast<const Encoder*>(handle)->peak_vbr();
}

extern "C" void* nexdesk_gpu_frame_device(const void* frame) {
  if (!frame) return nullptr;
  ComPtr<ID3D11Device> device;
  (*static_cast<const NexDeskGpuFrame*>(frame))->texture->GetDevice(&device);
  return device.Get();  // The texture keeps the device alive.
}

extern "C" uint32_t nexdesk_gpu_frame_color(const void* frame) {
  return frame ? uint32_t((*static_cast<const NexDeskGpuFrame*>(frame))->color_space) : 0;
}

extern "C" uint32_t nexdesk_gpu_frame_is_444(const void* frame) {
  return frame && bool((*static_cast<const NexDeskGpuFrame*>(frame))->ayuv);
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
                       static_cast<ID3D11Device*>(device), Format::Av1)) return encoder.release();
  } catch (...) {}
  return nullptr;
}

extern "C" void* nexdesk_mf_hevc_open(uint32_t width, uint32_t height, uint32_t fps,
    uint32_t bitrate, void* device) {
  try {
    auto encoder = std::make_unique<Encoder>();
    if (encoder->Start(width, height, fps, bitrate, eAVEncH265VProfile_Main_420_8,
                       static_cast<ID3D11Device*>(device), Format::Hevc)) return encoder.release();
  } catch (...) {}
  return nullptr;
}

extern "C" void* nexdesk_mf_h264_open_software(uint32_t width, uint32_t height, uint32_t fps,
    uint32_t bitrate) {
  try {
    auto encoder = std::make_unique<Encoder>();
    if (encoder->Start(width, height, fps, bitrate, eAVEncH264VProfile_High,
                       nullptr, Format::H264, true)) return encoder.release();
  } catch (...) {}
  return nullptr;
}

extern "C" int32_t nexdesk_mf_encoder_probe(uint32_t codec) {
  if (codec != uint32_t(Format::Hevc) && codec != uint32_t(Format::Av1)) return 0;
  try {
    ComPtr<ID3D11Device> device;
    ComPtr<ID3D11DeviceContext> context;
    if (!CreateCaptureDevice(nullptr, true, &device, &context)) return 0;
    const auto format = static_cast<Format>(codec);
    Encoder encoder;
    const UINT32 profile = format == Format::Hevc
        ? UINT32(eAVEncH265VProfile_Main_420_8) : UINT32(eAVEncAV1VProfile_Main_420_8);
    return encoder.Start(1920, 1080, 60, 8'000'000, profile, device.Get(), format);
  } catch (...) { return 0; }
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
