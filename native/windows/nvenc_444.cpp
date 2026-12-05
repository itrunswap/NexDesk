#include "capture_surface.h"
#include "nvidia_444.h"
#include "encoder_rate.h"
#include "nvidia_driver.h"
#include "vendor/ffnvcodec/nvEncodeAPI.h"

#include <algorithm>
#include <array>
#include <limits>
#include <vector>

namespace {
using Microsoft::WRL::ComPtr;
using nexdesk::nvidia::DriverModule;
constexpr size_t kMaxOutput = 16 * 1024 * 1024;

struct EncoderApi {
  DriverModule module{L"nvEncodeAPI64.dll"};
  const decltype(&NvEncodeAPICreateInstance) initialize =
      module.symbol<decltype(&NvEncodeAPICreateInstance)>("NvEncodeAPICreateInstance");
  const decltype(&NvEncodeAPIGetMaxSupportedVersion) maximum =
      module.symbol<decltype(&NvEncodeAPIGetMaxSupportedVersion)>("NvEncodeAPIGetMaxSupportedVersion");

  bool Load(NV_ENCODE_API_FUNCTION_LIST& functions) const {
    // An MF encoder can load the same driver with an older API. Ask for
    // our version when opening each session, including after a 4:2:0 switch.
    uint32_t version = 0;
    functions.version = NV_ENCODE_API_FUNCTION_LIST_VER;
    return maximum && initialize && maximum(&version) == NV_ENC_SUCCESS &&
        version >= ((NVENCAPI_MAJOR_VERSION << 4) | NVENCAPI_MINOR_VERSION) &&
        initialize(&functions) == NV_ENC_SUCCESS;
  }
};

const EncoderApi& Api() {
  static const EncoderApi api;
  return api;
}

class Encoder444 {
 public:
  ~Encoder444() {
    if (!encoder_) return;
    for (const auto& slot : slots_) {
      if (slot.registration) api_.nvEncUnregisterResource(encoder_, slot.registration);
    }
    if (output_) api_.nvEncDestroyBitstreamBuffer(encoder_, output_);
    api_.nvEncDestroyEncoder(encoder_);
  }

  bool Start(ID3D11Device* device, uint32_t width, uint32_t height, uint32_t fps,
             uint32_t bitrate, bool relayed = false) {
    if (!device || width < 2 || height < 2 || width > 4096 || height > 4096 ||
        width * height > 4096 * 2304 || ((width | height) & 1) ||
        fps < 1 || fps > 240 || !bitrate || !Api().Load(api_)) return false;
    device_ = device;
    relayed_ = relayed;
    NV_ENC_OPEN_ENCODE_SESSION_EX_PARAMS session{};
    session.version = NV_ENC_OPEN_ENCODE_SESSION_EX_PARAMS_VER;
    session.device = device;
    session.deviceType = NV_ENC_DEVICE_TYPE_DIRECTX;
    session.apiVersion = NVENCAPI_VERSION;
    if (api_.nvEncOpenEncodeSessionEx(&session, &encoder_) != NV_ENC_SUCCESS) return false;
    NV_ENC_CAPS_PARAM caps{};
    caps.version = NV_ENC_CAPS_PARAM_VER;
    caps.capsToQuery = NV_ENC_CAPS_SUPPORT_YUV444_ENCODE;
    int supported = 0;
    if (api_.nvEncGetEncodeCaps(encoder_, NV_ENC_CODEC_HEVC_GUID, &caps, &supported) !=
        NV_ENC_SUCCESS || !supported) return false;
    NV_ENC_PRESET_CONFIG preset{};
    preset.version = NV_ENC_PRESET_CONFIG_VER;
    preset.presetCfg.version = NV_ENC_CONFIG_VER;
    if (api_.nvEncGetEncodePresetConfigEx(encoder_, NV_ENC_CODEC_HEVC_GUID, NV_ENC_PRESET_P1_GUID,
        NV_ENC_TUNING_INFO_ULTRA_LOW_LATENCY, &preset) != NV_ENC_SUCCESS) return false;
    config_ = preset.presetCfg;
    config_.profileGUID = NV_ENC_HEVC_PROFILE_FREXT_GUID;
    config_.gopLength = NVENC_INFINITE_GOPLENGTH;
    config_.frameIntervalP = 1;
    auto& hevc = config_.encodeCodecConfig.hevcConfig;
    hevc.chromaFormatIDC = 3;
    hevc.inputBitDepth = hevc.outputBitDepth = NV_ENC_BIT_DEPTH_8;
    hevc.idrPeriod = NVENC_INFINITE_GOPLENGTH;
    hevc.repeatSPSPPS = 1;
    auto& vui = hevc.hevcVUIParameters;
    vui.videoSignalTypePresentFlag = 1;
    vui.videoFormat = NV_ENC_VUI_VIDEO_FORMAT_UNSPECIFIED;
    vui.videoFullRangeFlag = 1;
    vui.colourDescriptionPresentFlag = 1;
    vui.colourPrimaries = NV_ENC_VUI_COLOR_PRIMARIES_BT709;
    vui.transferCharacteristics = NV_ENC_VUI_TRANSFER_CHARACTERISTIC_SRGB;
    vui.colourMatrix = NV_ENC_VUI_MATRIX_COEFFS_BT709;
    config_.rcParams.rateControlMode = NV_ENC_PARAMS_RC_VBR;
    config_.rcParams.multiPass = NV_ENC_MULTI_PASS_DISABLED;
    config_.rcParams.enableLookahead = 0;
    config_.rcParams.lookaheadDepth = 0;
    config_.rcParams.zeroReorderDelay = 1;
    config_.rcParams.enableAQ = 1;
    config_.rcParams.enableTemporalAQ = 0;
    ConfigureRate(config_, bitrate);

    params_.version = NV_ENC_INITIALIZE_PARAMS_VER;
    params_.encodeGUID = NV_ENC_CODEC_HEVC_GUID;
    params_.presetGUID = NV_ENC_PRESET_P1_GUID;
    params_.tuningInfo = NV_ENC_TUNING_INFO_ULTRA_LOW_LATENCY;
    params_.encodeWidth = params_.darWidth = width;
    params_.encodeHeight = params_.darHeight = height;
    params_.frameRateNum = fps;
    params_.frameRateDen = 1;
    params_.enablePTD = 1;
    params_.enableEncodeAsync = 0;
    params_.encodeConfig = &config_;
    if (api_.nvEncInitializeEncoder(encoder_, &params_) != NV_ENC_SUCCESS) return false;
    NV_ENC_CREATE_BITSTREAM_BUFFER output{};
    output.version = NV_ENC_CREATE_BITSTREAM_BUFFER_VER;
    if (api_.nvEncCreateBitstreamBuffer(encoder_, &output) != NV_ENC_SUCCESS) return false;
    output_ = output.bitstreamBuffer;
    return true;
  }

  bool Bitrate(uint32_t bitrate) {
    if (!bitrate) return false;
    auto config = config_;
    ConfigureRate(config, bitrate);
    NV_ENC_RECONFIGURE_PARAMS change{};
    change.version = NV_ENC_RECONFIGURE_PARAMS_VER;
    change.reInitEncodeParams = params_;
    change.reInitEncodeParams.encodeConfig = &config;
    if (api_.nvEncReconfigureEncoder(encoder_, &change) != NV_ENC_SUCCESS) return false;
    config_ = config;
    return true;
  }

  bool ProbeTexture(ID3D11Texture2D* texture) { return Register(texture) != nullptr; }

  int Encode(const NexDeskGpuFrame& frame, int64_t timestamp, bool key, NexDeskEncodedFrame& output) {
    if (!frame || !frame->ayuv || timestamp < 0) return -1;
    const auto resource = Register(frame->texture.Get());
    if (!resource) return -1;
    NV_ENC_MAP_INPUT_RESOURCE mapped{};
    mapped.version = NV_ENC_MAP_INPUT_RESOURCE_VER;
    mapped.registeredResource = resource;
    if (api_.nvEncMapInputResource(encoder_, &mapped) != NV_ENC_SUCCESS) return -1;
    NV_ENC_PIC_PARAMS pic{};
    pic.version = NV_ENC_PIC_PARAMS_VER;
    pic.inputBuffer = mapped.mappedResource;
    pic.bufferFmt = NV_ENC_BUFFER_FORMAT_AYUV;
    pic.inputWidth = params_.encodeWidth;
    pic.inputHeight = params_.encodeHeight;
    pic.outputBitstream = output_;
    pic.pictureStruct = NV_ENC_PIC_STRUCT_FRAME;
    pic.inputTimeStamp = uint64_t(timestamp);
    if (key) pic.encodePicFlags = NV_ENC_PIC_FLAG_FORCEIDR | NV_ENC_PIC_FLAG_OUTPUT_SPSPPS;
    const bool encoded = api_.nvEncEncodePicture(encoder_, &pic) == NV_ENC_SUCCESS &&
                         ReadOutput(output);
    const auto unmap = api_.nvEncUnmapInputResource(encoder_, mapped.mappedResource);
    return encoded && unmap == NV_ENC_SUCCESS ? 1 : -1;
  }

 private:
  void ConfigureRate(NV_ENC_CONFIG& config, uint32_t mean) const {
    auto& rc = config.rcParams;
    rc.averageBitRate = mean;
    rc.maxBitRate = NexDeskPeakBitrate(mean, relayed_);
    if (relayed_ || mean < 8'000'000u) {
      // Let rate control raise QP when detail would exceed the wire budget.
      rc.enableMaxQP = 0;
      rc.maxQP = {};
      rc.vbvBufferSize = (std::max)(mean / 4, 262'144u);
    } else {
      rc.enableMaxQP = 1;
      rc.maxQP = {26, 26, 26};
      rc.vbvBufferSize = (std::max)(mean, 2'097'152u);
    }
    rc.vbvInitialDelay = rc.vbvBufferSize / 2;
  }

  NV_ENC_REGISTERED_PTR Register(ID3D11Texture2D* texture) {
    for (const auto& slot : slots_) {
      if (slot.texture.Get() == texture) return slot.registration;
    }
    ComPtr<ID3D11Device> device;
    D3D11_TEXTURE2D_DESC desc{};
    texture->GetDevice(&device);
    texture->GetDesc(&desc);
    if (device.Get() != device_.Get() || desc.Format != DXGI_FORMAT_AYUV ||
        desc.Width != params_.encodeWidth || desc.Height != params_.encodeHeight) return nullptr;
    auto& slot = slots_[next_++ % slots_.size()];
    if (slot.registration && api_.nvEncUnregisterResource(encoder_, slot.registration) !=
        NV_ENC_SUCCESS) return nullptr;
    slot = {};
    NV_ENC_REGISTER_RESOURCE input{};
    input.version = NV_ENC_REGISTER_RESOURCE_VER;
    input.resourceType = NV_ENC_INPUT_RESOURCE_TYPE_DIRECTX;
    input.resourceToRegister = texture;
    input.width = desc.Width;
    input.height = desc.Height;
    input.bufferFormat = NV_ENC_BUFFER_FORMAT_AYUV;
    input.bufferUsage = NV_ENC_INPUT_IMAGE;
    if (api_.nvEncRegisterResource(encoder_, &input) != NV_ENC_SUCCESS) return nullptr;
    slot.texture = texture;
    slot.registration = input.registeredResource;
    return slot.registration;
  }

  bool ReadOutput(NexDeskEncodedFrame& output) {
    NV_ENC_LOCK_BITSTREAM locked{};
    locked.version = NV_ENC_LOCK_BITSTREAM_VER;
    locked.outputBitstream = output_;
    if (api_.nvEncLockBitstream(encoder_, &locked) != NV_ENC_SUCCESS) return false;
    const auto* data = static_cast<const uint8_t*>(locked.bitstreamBufferPtr);
    const bool valid = data && locked.bitstreamSizeInBytes > 0 &&
        locked.bitstreamSizeInBytes <= kMaxOutput &&
        locked.outputTimeStamp <= uint64_t(INT64_MAX);
    if (valid) {
      try {
        bytes_.assign(data, data + locked.bitstreamSizeInBytes);
      } catch (...) {
        api_.nvEncUnlockBitstream(encoder_, output_);
        return false;
      }
    }
    if (api_.nvEncUnlockBitstream(encoder_, output_) != NV_ENC_SUCCESS || !valid) return false;
    output = {bytes_.data(), bytes_.size(), uint32_t(locked.pictureType == NV_ENC_PIC_TYPE_IDR),
              int64_t(locked.outputTimeStamp)};
    return true;
  }

  struct Slot {
    ComPtr<ID3D11Texture2D> texture;
    NV_ENC_REGISTERED_PTR registration = nullptr;
  };
  NV_ENCODE_API_FUNCTION_LIST api_{};
  ComPtr<ID3D11Device> device_;
  void* encoder_ = nullptr;
  NV_ENC_OUTPUT_PTR output_ = nullptr;
  NV_ENC_CONFIG config_{};
  bool relayed_ = false;
  NV_ENC_INITIALIZE_PARAMS params_{};
  std::array<Slot, 4> slots_{};
  size_t next_ = 0;
  std::vector<uint8_t> bytes_;
};
}  // namespace

extern "C" void* nexdesk_nvenc_444_open(uint32_t width, uint32_t height, uint32_t fps,
                                       uint32_t bitrate, void* device) {
  return nexdesk_nvenc_444_open_for_path(width, height, fps, bitrate, device, 0);
}

extern "C" void* nexdesk_nvenc_444_open_for_path(uint32_t width, uint32_t height, uint32_t fps,
                                                uint32_t bitrate, void* device, uint32_t relayed) {
  try {
    auto encoder = std::make_unique<Encoder444>();
    if (encoder->Start(static_cast<ID3D11Device*>(device), width, height, fps, bitrate, relayed != 0))
      return encoder.release();
  } catch (...) {}
  return nullptr;
}

extern "C" int32_t nexdesk_nvenc_444_probe() {
  try {
    ComPtr<ID3D11Device> device;
    ComPtr<ID3D11DeviceContext> immediate;
    if (!CreateCaptureDevice(nullptr, true, &device, &immediate)) return 0;
    D3D11_TEXTURE2D_DESC desc{};
    desc.Width = 640;
    desc.Height = 360;
    desc.MipLevels = desc.ArraySize = desc.SampleDesc.Count = 1;
    desc.Format = DXGI_FORMAT_B8G8R8A8_UNORM;
    ComPtr<ID3D11Texture2D> desktop;
    if (FAILED(device->CreateTexture2D(&desc, nullptr, &desktop))) return 0;
    CaptureSurface capture;
    NexDeskGpuFrame frame;
    Encoder444 encoder;
    return capture.Retain(desktop.Get(), {nullptr, desc.Width, desc.Height, 0, 0, 0}) &&
        capture.Convert444(desc.Width, desc.Height, desc.Width, desc.Height, frame) == 1 &&
        encoder.Start(device.Get(), desc.Width, desc.Height, 30, 4'000'000) &&
        encoder.ProbeTexture(frame->texture.Get());
  } catch (...) { return 0; }
}

extern "C" int32_t nexdesk_nvenc_444_bitrate(void* handle, uint32_t bitrate) {
  return handle && static_cast<Encoder444*>(handle)->Bitrate(bitrate);
}

extern "C" int32_t nexdesk_nvenc_444_encode(void* handle, const void* frame, int64_t timestamp,
    uint32_t key, NexDeskEncodedFrame* output) {
  if (!handle || !frame || !output) return -1;
  *output = {};
  try {
    return static_cast<Encoder444*>(handle)->Encode(*static_cast<const NexDeskGpuFrame*>(frame),
                                                    timestamp, key != 0, *output);
  } catch (...) { return -1; }
}

extern "C" void nexdesk_nvenc_444_close(void* handle) { delete static_cast<Encoder444*>(handle); }
