#include <wrl/implements.h>

#include <cstdio>
#include <thread>

#include "mf_h264.cpp"

namespace {
using Microsoft::WRL::ClassicCom;
using Microsoft::WRL::Make;
using Microsoft::WRL::RuntimeClass;
using Microsoft::WRL::RuntimeClassFlags;

class TestEvents final
    : public RuntimeClass<RuntimeClassFlags<ClassicCom>, IMFMediaEventGenerator> {
 public:
  explicit TestEvents(unsigned inline_events = 0) : inline_events_(inline_events) {}
  ~TestEvents() { if (queue_) queue_->Shutdown(); }
  bool Start() { return SUCCEEDED(MFCreateEventQueue(&queue_)); }
  STDMETHODIMP GetEvent(DWORD, IMFMediaEvent**) override { return E_NOTIMPL; }
  STDMETHODIMP BeginGetEvent(IMFAsyncCallback* callback, IUnknown* state) override {
    if (inline_events_) {
      --inline_events_;
      return callback->Invoke(nullptr);
    }
    return queue_->BeginGetEvent(callback, state);
  }
  STDMETHODIMP EndGetEvent(IMFAsyncResult* result, IMFMediaEvent** event) override {
    if (!result) return MFCreateMediaEvent(METransformNeedInput, GUID_NULL, S_OK, nullptr, event);
    return queue_->EndGetEvent(result, event);
  }
  STDMETHODIMP QueueEvent(MediaEventType type, REFGUID id, HRESULT status,
                          const PROPVARIANT* details) override {
    return queue_->QueueEventParamVar(type, id, status, details);
  }

 private:
  ComPtr<IMFMediaEventQueue> queue_;
  unsigned inline_events_;
};

bool AsyncEventDelivery() {
  auto generator = Make<TestEvents>();
  if (!generator || !generator->Start()) return false;
  auto events = Make<TransformEvents>(generator.Get());
  if (!events || !events->Start()) return false;
  const bool passed = [&] {
    const auto deadline = [] { return std::chrono::steady_clock::now() + std::chrono::seconds(1); };
    MediaEventType type = MEUnknown;
    if (events->WaitUntil(std::chrono::steady_clock::now() + kEncodeTimeout, type) != WAIT_TIMEOUT) {
      return false;
    }
    // Exercise multiple deliveries, including more events than the local
    // callback queue holds, without dropping or reordering notifications.
    for (int i = 0; i < 32; ++i) {
      const MediaEventType expected = i % 2 ? METransformHaveOutput : METransformNeedInput;
      if (FAILED(generator->QueueEvent(expected, GUID_NULL, S_OK, nullptr))) return false;
    }
    for (int i = 0; i < 32; ++i) {
      const MediaEventType expected = i % 2 ? METransformHaveOutput : METransformNeedInput;
      if (events->WaitUntil(deadline(), type) != WAIT_OBJECT_0 || type != expected) return false;
    }
    return SUCCEEDED(generator->QueueEvent(MEError, GUID_NULL, E_FAIL, nullptr)) &&
           events->WaitUntil(deadline(), type) == WAIT_FAILED;
  }();
  events->Stop();
  // Shutdown with a fresh request still pending, as in an idle encoder.
  events = Make<TransformEvents>(generator.Get());
  if (!events || !events->Start()) return false;
  events->Stop();
  MediaEventType type = MEUnknown;
  return passed && events->WaitUntil(std::chrono::steady_clock::now(), type) == WAIT_FAILED;
}

bool ReentrantEventDelivery() {
  constexpr unsigned count = 24;
  auto generator = Make<TestEvents>(count);
  if (!generator || !generator->Start()) return false;
  auto events = Make<TransformEvents>(generator.Get());
  if (!events || !events->Start()) return false;
  bool passed = true;
  for (unsigned i = 0; i < count && passed; ++i) {
    MediaEventType type = MEUnknown;
    const auto deadline = std::chrono::steady_clock::now() + std::chrono::seconds(1);
    passed = events->WaitUntil(deadline, type) == WAIT_OBJECT_0 && type == METransformNeedInput;
  }
  events->Stop();
  return passed;
}

class TestTransform final
    : public RuntimeClass<RuntimeClassFlags<ClassicCom>, IMFTransform, ICodecAPI> {
 public:
  explicit TestTransform(UINT32 supported) : supported(supported) {}

  UINT32 supported, configured = 0, fps = 0, bitrate = 0;
  DWORD candidates = 0, reads = 0;
  bool repeat_change = false;
  bool cabac = false, low_latency = false, zero_b_frames = false, cbr_requested = false;
  bool accept_peak_mode = false, accept_peak_limit = false;
  bool input_full = false, output_full = false;
  UINT32 mean = 0, peak = 0, buffer = 0, min_qp = 0, max_qp = 0, quality_vs_speed = 0;
  std::vector<UINT32> attempts, advertised;

  static bool HasFullColor(IMFMediaType* type) {
    UINT32 range = 0, matrix = 0, primaries = 0, transfer = 0;
    return SUCCEEDED(type->GetUINT32(MF_MT_VIDEO_NOMINAL_RANGE, &range)) && range == MFNominalRange_0_255 &&
        SUCCEEDED(type->GetUINT32(MF_MT_YUV_MATRIX, &matrix)) && matrix == MFVideoTransferMatrix_BT709 &&
        SUCCEEDED(type->GetUINT32(MF_MT_VIDEO_PRIMARIES, &primaries)) && primaries == MFVideoPrimaries_BT709 &&
        SUCCEEDED(type->GetUINT32(MF_MT_TRANSFER_FUNCTION, &transfer)) && transfer == MFVideoTransFunc_sRGB;
  }

  HRESULT STDMETHODCALLTYPE GetAttributes(IMFAttributes** attributes) override {
    return MFCreateAttributes(attributes, 2);
  }
  HRESULT STDMETHODCALLTYPE GetOutputStreamInfo(DWORD, MFT_OUTPUT_STREAM_INFO* info) override {
    *info = {};
    info->dwFlags = MFT_OUTPUT_STREAM_PROVIDES_SAMPLES;
    return S_OK;
  }
  HRESULT STDMETHODCALLTYPE GetOutputAvailableType(DWORD, DWORD index, IMFMediaType** type) override {
    ++candidates;
    if (index >= advertised.size() && !repeat_change) return MF_E_NO_MORE_TYPES;
    if (FAILED(MFCreateMediaType(type))) return E_FAIL;
    (*type)->SetGUID(MF_MT_SUBTYPE, repeat_change ? MFVideoFormat_NV12 : MFVideoFormat_H264);
    if (index < advertised.size()) (*type)->SetUINT32(MF_MT_MPEG2_PROFILE, advertised[index]);
    return S_OK;
  }
  HRESULT STDMETHODCALLTYPE SetOutputType(DWORD, IMFMediaType* type, DWORD) override {
    UINT32 profile = 0, denominator = 0;
    if (FAILED(type->GetUINT32(MF_MT_MPEG2_PROFILE, &profile)) ||
        FAILED(MFGetAttributeRatio(type, MF_MT_FRAME_RATE, &fps, &denominator)) ||
        denominator != 1 || FAILED(type->GetUINT32(MF_MT_AVG_BITRATE, &bitrate))) {
      return E_INVALIDARG;
    }
    if (attempts.empty() || attempts.back() != profile) attempts.push_back(profile);
    if (profile > supported) return MF_E_INVALIDMEDIATYPE;
    configured = profile;
    output_full = HasFullColor(type);
    return S_OK;
  }
  HRESULT STDMETHODCALLTYPE SetInputType(DWORD, IMFMediaType* type, DWORD) override {
    input_full = HasFullColor(type);
    return configured ? S_OK : MF_E_TRANSFORM_TYPE_NOT_SET;
  }
  HRESULT STDMETHODCALLTYPE ProcessMessage(MFT_MESSAGE_TYPE, ULONG_PTR) override {
    return S_OK;
  }
  HRESULT STDMETHODCALLTYPE ProcessOutput(DWORD, DWORD, MFT_OUTPUT_DATA_BUFFER*, DWORD*) override {
    return ++reads == 1 || repeat_change ? MF_E_TRANSFORM_STREAM_CHANGE
                                        : MF_E_TRANSFORM_NEED_MORE_INPUT;
  }
  HRESULT STDMETHODCALLTYPE SetValue(const GUID* key, VARIANT* setting) override {
    if (*key == CODECAPI_AVEncH264CABACEnable) cabac = setting->boolVal == VARIANT_TRUE;
    if (*key == CODECAPI_AVLowLatencyMode) low_latency = setting->boolVal == VARIANT_TRUE;
    if (*key == CODECAPI_AVEncMPVDefaultBPictureCount) zero_b_frames = setting->ulVal == 0;
    if (*key == CODECAPI_AVEncCommonRateControlMode) {
      cbr_requested = setting->ulVal == eAVEncCommonRateControlMode_CBR;
      return !cbr_requested && accept_peak_mode ? S_OK : E_NOTIMPL;
    }
    if (*key == CODECAPI_AVEncCommonMaxBitRate) {
      if (!accept_peak_limit || setting->ulVal < mean) return E_INVALIDARG;
      peak = setting->ulVal;
    }
    if (*key == CODECAPI_AVEncCommonMeanBitRate) {
      if (peak && setting->ulVal > peak) return E_INVALIDARG;
      mean = setting->ulVal;
    }
    if (*key == CODECAPI_AVEncCommonBufferSize) buffer = setting->ulVal;
    if (*key == CODECAPI_AVEncVideoMinQP) min_qp = setting->ulVal;
    if (*key == CODECAPI_AVEncVideoMaxQP) max_qp = setting->ulVal;
    if (*key == CODECAPI_AVEncCommonQualityVsSpeed) quality_vs_speed = setting->ulVal;
    return S_OK;
  }

#define STUB(method, ...) HRESULT STDMETHODCALLTYPE method(__VA_ARGS__) override { return E_NOTIMPL; }
  STUB(GetStreamLimits, DWORD*, DWORD*, DWORD*, DWORD*)
  STUB(GetStreamCount, DWORD*, DWORD*)
  STUB(GetStreamIDs, DWORD, DWORD*, DWORD, DWORD*)
  STUB(GetInputStreamInfo, DWORD, MFT_INPUT_STREAM_INFO*)
  STUB(GetInputStreamAttributes, DWORD, IMFAttributes**)
  STUB(GetOutputStreamAttributes, DWORD, IMFAttributes**)
  STUB(DeleteInputStream, DWORD)
  STUB(AddInputStreams, DWORD, DWORD*)
  STUB(GetInputAvailableType, DWORD, DWORD, IMFMediaType**)
  STUB(GetInputCurrentType, DWORD, IMFMediaType**)
  STUB(GetOutputCurrentType, DWORD, IMFMediaType**)
  STUB(GetInputStatus, DWORD, DWORD*)
  STUB(GetOutputStatus, DWORD*)
  STUB(SetOutputBounds, LONGLONG, LONGLONG)
  STUB(ProcessEvent, DWORD, IMFMediaEvent*)
  STUB(ProcessInput, DWORD, IMFSample*, DWORD)
  STUB(IsSupported, const GUID*)
  STUB(IsModifiable, const GUID*)
  STUB(GetParameterRange, const GUID*, VARIANT*, VARIANT*, VARIANT*)
  STUB(GetParameterValues, const GUID*, VARIANT**, ULONG*)
  STUB(GetDefaultValue, const GUID*, VARIANT*)
  STUB(GetValue, const GUID*, VARIANT*)
  STUB(RegisterForEvent, const GUID*, LONG_PTR)
  STUB(UnregisterForEvent, const GUID*)
  STUB(SetAllDefaults)
  STUB(SetValueWithNotify, const GUID*, VARIANT*, GUID**, ULONG*)
  STUB(SetAllDefaultsWithNotify, GUID**, ULONG*)
  STUB(GetAllSettings, IStream*)
  STUB(SetAllSettings, IStream*)
  STUB(SetAllSettingsWithNotify, IStream*, GUID**, ULONG*)
#undef STUB
};

constexpr UINT32 kHigh = eAVEncH264VProfile_High;
constexpr UINT32 kMain = eAVEncH264VProfile_Main;
constexpr UINT32 kBase = eAVEncH264VProfile_Base;

struct EncoderTest {
  static bool Start(Encoder& encoder, TestTransform* transform, UINT32 limit,
                    bool peak_vbr = false, UINT32 max_qp = 0, UINT32 mean = 8'000'000,
                    bool relayed = false) {
    encoder.transform_ = transform;
    encoder.profile_ = limit;
    encoder.width_ = 1280;
    encoder.height_ = 720;
    encoder.fps_ = kMaxFrameRate;
    encoder.bitrate_ = mean;
    encoder.relayed_ = relayed;
    encoder.max_qp_ = max_qp;
    encoder.color_space_ = peak_vbr ? VideoColorSpace::Bt709Full : VideoColorSpace::Bt601Studio;
    return encoder.Configure(peak_vbr);
  }

  static int Receive(Encoder& encoder) {
    NexDeskEncodedFrame frame{};
    return encoder.Receive(&frame);
  }

  static int CheckPeak(Encoder& encoder, int64_t timestamp_us, size_t bytes) {
    NexDeskEncodedFrame frame{nullptr, bytes, 0, timestamp_us};
    return encoder.CheckPeak(1, &frame);
  }
};

bool Profiles(UINT32 limit, const std::vector<UINT32>& attempts) {
  const UINT32 selected = attempts.back();
  auto transform = Make<TestTransform>(selected);
  Encoder encoder;
  return EncoderTest::Start(encoder, transform.Get(), limit) &&
         transform->attempts == attempts && encoder.profile() == selected &&
         transform->cbr_requested && transform->low_latency && transform->zero_b_frames &&
         transform->cabac == (selected != kBase);
}

bool RateControl() {
  auto driver = Make<TestTransform>(kHigh);
  Encoder vbr;
  driver->accept_peak_mode = driver->accept_peak_limit = true;
  if (!EncoderTest::Start(vbr, driver.Get(), kHigh, true, 28) || !vbr.peak_vbr() ||
      !driver->input_full || !driver->output_full || driver->cbr_requested ||
      driver->mean != 8'000'000 || driver->peak != 16'000'000 || driver->buffer != 1'000'000 ||
      driver->min_qp != 12 || driver->max_qp != 28 || driver->quality_vs_speed != 33) return false;
  if (!vbr.SetBitrate(48'000'000) || driver->mean != 48'000'000 || driver->peak != 80'000'000 ||
      !vbr.SetBitrate(5'000'000) || driver->mean != 5'000'000 || driver->peak != 10'000'000) return false;
  driver->accept_peak_limit = false;
  if (vbr.SetBitrate(3'000'000) || driver->mean != 5'000'000 || driver->peak != 10'000'000) return false;

  auto relay_driver = Make<TestTransform>(kHigh);
  relay_driver->accept_peak_mode = relay_driver->accept_peak_limit = true;
  Encoder relay_vbr;
  if (!EncoderTest::Start(relay_vbr, relay_driver.Get(), kHigh, true, 28, 5'000'000, true) ||
      relay_driver->peak != 6'750'000 || !relay_vbr.SetBitrate(4'000'000) ||
      relay_driver->mean != 4'000'000 || relay_driver->peak != 5'400'000) return false;

  auto legacy = Make<TestTransform>(kHigh);
  Encoder cbr;
  if (!EncoderTest::Start(cbr, legacy.Get(), kHigh, true, 34) || cbr.peak_vbr() ||
      !legacy->cbr_requested || legacy->peak || legacy->max_qp) return false;

  auto partial = Make<TestTransform>(kHigh);
  partial->accept_peak_mode = true;
  Encoder rejected;
  if (EncoderTest::Start(rejected, partial.Get(), kHigh, true, 28)) return false;
  Encoder minimum_buffer;
  auto low_bitrate = Make<TestTransform>(kHigh);
  low_bitrate->accept_peak_mode = low_bitrate->accept_peak_limit = true;
  return EncoderTest::Start(minimum_buffer, low_bitrate.Get(), kHigh, true, 34, 1'000'000) &&
         low_bitrate->buffer == 256 * 1024 && low_bitrate->max_qp == 34 &&
         EncoderTest::CheckPeak(minimum_buffer, 0, 250'000) == 1 &&
         EncoderTest::CheckPeak(minimum_buffer, 50'000, 25'000) == NEXDESK_ENCODE_PEAK_EXCEEDED &&
         EncoderTest::CheckPeak(minimum_buffer, 1'050'000, 250'000) == 1 &&
         EncoderTest::CheckPeak(cbr, 0, 1'500'000) == 1;
}

bool StreamChanges() {
  auto transform = Make<TestTransform>(kHigh);
  Encoder encoder;
  if (!EncoderTest::Start(encoder, transform.Get(), kHigh)) return false;
  transform->advertised = {kBase, kMain, kHigh};
  if (EncoderTest::Receive(encoder) != 0 || encoder.profile() != kHigh ||
      transform->candidates != 3 || transform->fps != kMaxFrameRate ||
      transform->bitrate != 8'000'000) return false;
  transform->reads = 0;
  transform->advertised = {kBase, kMain};
  transform->supported = kMain;
  if (EncoderTest::Receive(encoder) != 0 || encoder.profile() != kMain) return false;
  transform->reads = transform->candidates = 0;
  transform->repeat_change = true;
  return EncoderTest::Receive(encoder) == -1 &&
         transform->candidates == kMaxOutputTypes && transform->reads == 2;
}

bool TracksInputLifetime() {
  auto slot = std::make_shared<NexDeskGpuSurface>();
  ComPtr<IMFSample> retained;
  {
    ComPtr<IMFTrackedSample> sample;
    const auto lease = Make<SurfaceLease>(slot);
    if (!lease || FAILED(MFCreateTrackedSample(&sample)) ||
        FAILED(sample.As(&retained)) ||
        FAILED(sample->SetAllocator(lease.Get(), nullptr))) return false;
  }
  if (slot.use_count() != 2) return false;
  retained.Reset();
  const auto deadline = std::chrono::steady_clock::now() + std::chrono::seconds(1);
  while (slot.use_count() != 1 && std::chrono::steady_clock::now() < deadline) {
    std::this_thread::sleep_for(std::chrono::milliseconds(1));
  }
  return slot.use_count() == 1;
}

bool GpuCaptureToEncoder() {
  ComPtr<ID3D11Device> device;
  ComPtr<ID3D11DeviceContext> context;
  if (!CreateCaptureDevice(nullptr, true, &device, &context)) {
    std::puts("GPU integration skipped: no hardware video device.");
    return true;
  }
  constexpr UINT width = 640, height = 360, out_width = 320, out_height = 180;
  D3D11_TEXTURE2D_DESC desc{};
  desc.Width = width;
  desc.Height = height;
  desc.ArraySize = desc.MipLevels = desc.SampleDesc.Count = 1;
  desc.Format = DXGI_FORMAT_B8G8R8A8_UNORM;
  const std::vector<uint32_t> source_pixels(width * height, 0xff3090e0);
  const D3D11_SUBRESOURCE_DATA initial{source_pixels.data(), width * 4, 0};
  ComPtr<ID3D11Texture2D> source;
  CaptureSurface capture;
  if (FAILED(device->CreateTexture2D(&desc, &initial, &source)) ||
      !capture.Retain(source.Get(), {nullptr, width, height, 0, 0, 0})) return false;

  std::array<NexDeskGpuFrame, 4> leases;
  const auto convert = [&](NexDeskGpuFrame& frame) {
    return capture.Convert(out_width, out_height, out_width, out_height, frame);
  };
  const auto first = convert(leases[0]);
  if (first == -1) {
    std::puts("GPU integration skipped: driver lacks BGRA to NV12 video processing.");
    return true;
  }
  if (first != 1) return false;
  for (size_t i = 1; i < leases.size(); ++i) {
    if (convert(leases[i]) != 1 || leases[i] == leases[i - 1]) return false;
  }
  NexDeskGpuFrame spare;
  if (convert(spare) != 0) return false;
  leases[0].reset();
  if (convert(spare) != 1) return false;
  leases = {};

  // Inspect one intentional still readback; no Map occurred during conversion.
  NexDeskDesktopFrame snapshot{};
  if (!capture.Snapshot(snapshot) || snapshot.width != width || snapshot.height != height ||
      snapshot.pixels[0] != 0xe0 || snapshot.pixels[1] != 0x90 || snapshot.pixels[2] != 0x30)
    return false;
  capture.Unmap();

  for (auto format : {Format::H264, Format::Hevc, Format::Av1}) {
    Encoder encoder;
    const char* name = format == Format::Hevc ? "HEVC" : format == Format::Av1 ? "AV1" : "H.264";
    const UINT profile = format == Format::Hevc ? UINT(eAVEncH265VProfile_Main_420_8) :
                         format == Format::Av1 ? UINT(eAVEncAV1VProfile_Main_420_8) : kHigh;
    if (!encoder.Start(out_width, out_height, 30, 4'000'000, profile, device.Get(), format)) {
      std::printf("GPU integration skipped: no adapter-local D3D11-aware %s encoder.\n",
                  name);
      continue;
    }
    const auto deadline = std::chrono::steady_clock::now() + std::chrono::seconds(2);
    bool produced = false;
    for (int64_t frame = 0; std::chrono::steady_clock::now() < deadline;) {
      NexDeskEncodedFrame packet{};
      const auto result = encoder.Encode(spare, frame * 33'333, frame == 0, &packet);
      if (result < 0) return false;
      if (packet.size) {
        std::printf("GPU BGRA to NV12 to MF passed (%s profile %u).\n",
                    name, encoder.profile());
        produced = packet.key_frame != 0;
        break;
      }
      if (result != 2) {
        ++frame;
        spare.reset();
        if (convert(spare) != 1) return false;
      }
    }
    if (!produced) return false;
  }
  return true;
}
}  // namespace

int main() {
  if (FAILED(CoInitializeEx(nullptr, COINIT_MULTITHREADED))) return 1;
  if (FAILED(MFStartup(MF_VERSION))) {
    CoUninitialize();
    return 1;
  }
  const bool passed =
      Profiles(kHigh, {kHigh}) && Profiles(kHigh, {kHigh, kMain}) &&
      Profiles(kHigh, {kHigh, kMain, kBase}) && Profiles(kBase, {kBase}) && StreamChanges() &&
      RateControl() && AsyncEventDelivery() && ReentrantEventDelivery() &&
      TracksInputLifetime() && GpuCaptureToEncoder();
  MFShutdown();
  CoUninitialize();
  std::puts(passed ? "Media Foundation profile negotiation passed."
                   : "Media Foundation profile negotiation failed.");
  return passed ? 0 : 1;
}
