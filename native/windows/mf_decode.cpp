#include "mf_decode.h"

#include "capture_surface.h"
#include "mf_transform.h"

#include <codecapi.h>
#include <icodecapi.h>
#include <mferror.h>

#include <algorithm>
#include <limits>
#include <memory>

namespace {
using Microsoft::WRL::ComPtr;
using nexdesk::mf::TransformEvents;
using Clock = std::chrono::steady_clock;
constexpr DWORD kMaxAccessUnit = 16 * 1024 * 1024;
constexpr DWORD kMaxNv12Buffer = 24 * 1024 * 1024;
constexpr DWORD kMaxOutputTypes = 64;
constexpr auto kOutputWait = std::chrono::milliseconds(20);

bool ValidSize(UINT32 width, UINT32 height) {
  return width && height && width <= 4096 && height <= 4096 &&
      ((width | height) & 1) == 0 && width * height <= 4096 * 2304;
}

const GUID* Subtype(uint32_t codec) {
  switch (codec) {
    case NEXDESK_DECODE_H264: return &MFVideoFormat_H264;
    case NEXDESK_DECODE_HEVC: return &MFVideoFormat_HEVC;
    case NEXDESK_DECODE_AV1: return &MFVideoFormat_AV1;
    default: return nullptr;
  }
}

struct Extent {
  UINT32 x = 0, y = 0, width = 0, height = 0;

  bool Fits(UINT32 w, UINT32 h) const {
    return ValidSize(width, height) && ((x | y) & 1) == 0 &&
        width <= w && height <= h && x <= w - width && y <= h - height;
  }
};

struct Foundation {
  const HRESULT started = MFStartup(MF_VERSION);
  ~Foundation() { if (SUCCEEDED(started)) MFShutdown(); }
};

// The D3D-aware MFT owns the decoder surface array. Retaining its sample
// keeps this particular slice out of the allocator's free list.
struct Frame {
  std::shared_ptr<Foundation> foundation;
  ComPtr<IMFSample> sample;
  ComPtr<IMFMediaBuffer> buffer;
  ComPtr<ID3D11Texture2D> texture;
  UINT subresource = 0;
  Extent visible;
  UINT32 coded_height = 0, stride = 0;

  bool CopyNv12(uint8_t* destination, size_t length) const;
};

bool PackNv12(const uint8_t* storage, size_t size, size_t offset, UINT pitch,
              UINT coded_height, const Extent& visible, uint8_t* out) {
  if (!storage || pitch > 65536 || !visible.Fits(pitch, coded_height)) return false;
  const size_t rows = coded_height + visible.y / 2 + visible.height / 2;
  if (offset > size || rows * pitch > size - offset) return false;
  const auto* y = storage + offset + size_t(visible.y) * pitch + visible.x;
  const auto* uv = storage + offset + size_t(coded_height + visible.y / 2) * pitch + visible.x;
  for (UINT row = 0; row < visible.height; ++row) {
    std::memcpy(out, y + size_t(row) * pitch, visible.width);
    out += visible.width;
  }
  for (UINT row = 0; row < visible.height / 2; ++row) {
    std::memcpy(out, uv + size_t(row) * pitch, visible.width);
    out += visible.width;
  }
  return true;
}

bool Frame::CopyNv12(uint8_t* destination, size_t length) const {
  if (!destination || length != size_t(visible.width) * visible.height * 3 / 2) return false;
  if (texture) {
    // Only the explicit CPU fallback reads the GPU surface back.
    ComPtr<ID3D11Device> device;
    ComPtr<ID3D11DeviceContext> context;
    ComPtr<ID3D11Texture2D> staging;
    texture->GetDevice(&device);
    device->GetImmediateContext(&context);
    D3D11_TEXTURE2D_DESC desc{};
    desc.Width = visible.width;
    desc.Height = visible.height;
    desc.ArraySize = desc.MipLevels = desc.SampleDesc.Count = 1;
    desc.Format = DXGI_FORMAT_NV12;
    desc.Usage = D3D11_USAGE_STAGING;
    desc.CPUAccessFlags = D3D11_CPU_ACCESS_READ;
    if (FAILED(device->CreateTexture2D(&desc, nullptr, &staging))) return false;
    const D3D11_BOX box{visible.x, visible.y, 0,
        visible.x + visible.width, visible.y + visible.height, 1};
    context->CopySubresourceRegion(staging.Get(), 0, 0, 0, 0, texture.Get(), subresource, &box);
    D3D11_MAPPED_SUBRESOURCE map{};
    if (FAILED(context->Map(staging.Get(), 0, D3D11_MAP_READ, 0, &map))) return false;
    const bool ok = PackNv12(static_cast<const uint8_t*>(map.pData),
        size_t(map.RowPitch) * (visible.height * 3 / 2), 0, map.RowPitch, visible.height,
        {0, 0, visible.width, visible.height}, destination);
    context->Unmap(staging.Get(), 0);
    return ok;
  }
  ComPtr<IMF2DBuffer2> surface;
  if (SUCCEEDED(buffer.As(&surface))) {
    BYTE *scan = nullptr, *start = nullptr;
    LONG pitch = 0;
    DWORD size = 0;
    if (FAILED(surface->Lock2DSize(MF2DBuffer_LockFlags_Read, &scan, &pitch, &start, &size)))
      return false;
    const auto scan_offset = reinterpret_cast<uintptr_t>(scan) - reinterpret_cast<uintptr_t>(start);
    const bool ok = pitch > 0 && PackNv12(start, size, scan_offset, UINT(pitch), coded_height,
                                        visible, destination);
    return SUCCEEDED(surface->Unlock2D()) && ok;
  }
  BYTE* pixels = nullptr;
  DWORD size = 0;
  if (FAILED(buffer->Lock(&pixels, nullptr, &size))) return false;
  const bool ok = PackNv12(pixels, size, 0, stride, coded_height, visible, destination);
  return SUCCEEDED(buffer->Unlock()) && ok;
}

bool SetLowLatency(IMFAttributes* attributes, IMFTransform* transform, bool h264, bool gpu) {
  const bool attribute = SUCCEEDED(attributes->SetUINT32(MF_LOW_LATENCY, TRUE));
  ComPtr<ICodecAPI> codec;
  if (FAILED(transform->QueryInterface(IID_PPV_ARGS(&codec)))) return attribute;
  VARIANT low_latency{};
  low_latency.vt = VARTYPE(h264 ? VT_UI4 : VT_BOOL);
  if (h264) low_latency.ulVal = 1;
  else low_latency.boolVal = VARIANT_TRUE;
  // The in-box H.264 decoder uses VT_UI4. Other MFTs use VT_BOOL.
  HRESULT configured = codec->SetValue(&CODECAPI_AVLowLatencyMode, &low_latency);
  if (FAILED(configured)) {
    low_latency.vt = VARTYPE(h264 ? VT_BOOL : VT_UI4);
    if (h264) low_latency.boolVal = VARIANT_TRUE;
    else low_latency.ulVal = 1;
    configured = codec->SetValue(&CODECAPI_AVLowLatencyMode, &low_latency);
  }
  if (h264) {
    VARIANT acceleration{};
    acceleration.vt = VT_BOOL;
    acceleration.boolVal = gpu ? VARIANT_TRUE : VARIANT_FALSE;
    codec->SetValue(&CODECAPI_AVDecVideoAcceleration_H264, &acceleration);
  }
  return attribute || SUCCEEDED(configured);
}

bool PrepareDevice(ID3D11Device* device, REFGUID format, IMFDXGIDeviceManager** manager) {
  if ((device->GetCreationFlags() & D3D11_CREATE_DEVICE_VIDEO_SUPPORT) == 0 ||
      FAILED(device->GetDeviceRemovedReason())) return false;
  ComPtr<IDXGIDevice> dxgi;
  ComPtr<IDXGIAdapter> adapter;
  DXGI_ADAPTER_DESC desc{};
  ComPtr<ID3D11VideoDevice> video;
  ComPtr<ID3D11DeviceContext> context;
  ComPtr<ID3D11Multithread> threading;
  const GUID& profile = format == MFVideoFormat_HEVC ? D3D11_DECODER_PROFILE_HEVC_VLD_MAIN :
      format == MFVideoFormat_AV1 ? D3D11_DECODER_PROFILE_AV1_VLD_PROFILE0 :
                                    D3D11_DECODER_PROFILE_H264_VLD_NOFGT;
  BOOL supported = FALSE;
  device->GetImmediateContext(&context);
  if (FAILED(device->QueryInterface(IID_PPV_ARGS(&dxgi))) ||
      FAILED(dxgi->GetAdapter(&adapter)) || FAILED(adapter->GetDesc(&desc)) ||
      desc.VendorId == 0x1414 || FAILED(device->QueryInterface(IID_PPV_ARGS(&video))) ||
      FAILED(video->CheckVideoDecoderFormat(&profile, DXGI_FORMAT_NV12, &supported)) ||
      !supported || FAILED(context.As(&threading))) return false;
  threading->SetMultithreadProtected(TRUE);
  UINT token = 0;
  ComPtr<IMFDXGIDeviceManager> native;
  if (FAILED(MFCreateDXGIDeviceManager(&token, &native)) ||
      FAILED(native->ResetDevice(device, token))) return false;
  *manager = native.Detach();
  return true;
}

class Decoder {
 public:
  ~Decoder() {
    StopTransform();
    manager_.Reset();
    device_.Reset();
    foundation_.reset();
    if (com_) CoUninitialize();
  }

  bool Start(uint32_t codec, UINT32 width, UINT32 height, UINT32 fps,
             ID3D11Device* device, bool prefer_hardware, VideoColorSpace color_space) {
    subtype_ = Subtype(codec);
    if (!subtype_ || !ValidSize(width, height) || !fps || fps > 240 ||
        FAILED(CoInitializeEx(nullptr, COINIT_MULTITHREADED))) return false;
    com_ = true;
    foundation_ = std::make_shared<Foundation>();
    if (FAILED(foundation_->started)) return false;
    width_ = width;
    height_ = height;
    fps_ = fps;
    color_space_ = color_space;
    if (prefer_hardware) {
      device_ = device;
      ComPtr<ID3D11DeviceContext> context;
      if (!device_) CreateCaptureDevice(nullptr, true, &device_, &context);
      if (device_ && PrepareDevice(device_.Get(), *subtype_, &manager_) && OpenTransform(true))
        return true;
      DisableHardware();
    }
    return OpenTransform(false);
  }

  int Push(const uint8_t* bytes, DWORD length, int64_t time, bool key_frame,
           NexDeskDecodedNv12& output) {
    if (!transform_) return NEXDESK_DECODE_FAILED;
    if (!key_frame && needs_key_frame_) return NEXDESK_DECODE_NEEDS_KEY_FRAME;
    const auto started = Clock::now();
    int result = Decode(bytes, length, time, key_frame, output, started);
    if (result != NEXDESK_DECODE_FAILED) return result;
    if (!manager_) {
      StopTransform();
      return NEXDESK_DECODE_FAILED;
    }
    // Discard failed hardware state. A fresh software decoder can start only
    // on a random access unit, which can be retried immediately if still held.
    DisableHardware();
    if (!OpenTransform(false)) return NEXDESK_DECODE_FAILED;
    if (!key_frame) return NEXDESK_DECODE_NEEDS_KEY_FRAME;
    result = Decode(bytes, length, time, true, output, Clock::now());
    if (result == NEXDESK_DECODE_FAILED) StopTransform();
    return result;
  }

  bool hardware() const { return manager_ != nullptr; }

 private:
  void StopTransform() {
    if (events_) events_->Stop();
    if (transform_) {
      transform_->ProcessMessage(MFT_MESSAGE_COMMAND_FLUSH, 0);
      transform_->ProcessMessage(MFT_MESSAGE_NOTIFY_END_STREAMING, 0);
      if (manager_) transform_->ProcessMessage(MFT_MESSAGE_SET_D3D_MANAGER, 0);
    }
    events_.Reset();
    transform_.Reset();
    if (activation_) activation_->ShutdownObject();
    activation_.Reset();
    pending_inputs_ = 0;
    needs_key_frame_ = true;
  }

  void DisableHardware() {
    StopTransform();
    manager_.Reset();
    device_.Reset();
  }

  bool OpenTransform(bool gpu) {
    MFT_REGISTER_TYPE_INFO input{MFMediaType_Video, *subtype_};
    MFT_REGISTER_TYPE_INFO output{MFMediaType_Video, MFVideoFormat_NV12};
    if (gpu && TryTransforms(true, input, output)) return true;
    // In-box decoders also use DXVA but may be registered as synchronous MFTs.
    return TryTransforms(false, input, output);
  }

  bool TryTransforms(bool hardware_category, MFT_REGISTER_TYPE_INFO& input,
                     MFT_REGISTER_TYPE_INFO& output) {
    IMFActivate** list = nullptr;
    UINT32 count = 0;
    const HRESULT result = hardware_category
        ? nexdesk::mf::EnumerateHardware(MFT_CATEGORY_VIDEO_DECODER, device_.Get(),
                                         &input, &output, &list, &count)
        : MFTEnumEx(MFT_CATEGORY_VIDEO_DECODER, MFT_ENUM_FLAG_SYNCMFT | MFT_ENUM_FLAG_ASYNCMFT |
                    MFT_ENUM_FLAG_LOCALMFT | MFT_ENUM_FLAG_SORTANDFILTER,
                    &input, &output, &list, &count);
    if (FAILED(result)) return false;
    bool ready = false;
    for (UINT32 i = 0; i < count; ++i) {
      if (!ready) {
        activation_ = list[i];
        ready = SUCCEEDED(activation_->ActivateObject(IID_PPV_ARGS(&transform_))) && Configure();
        if (!ready) StopTransform();
      }
      list[i]->Release();
    }
    CoTaskMemFree(list);
    return ready;
  }

  bool Configure() {
    ComPtr<IMFAttributes> attributes;
    if (FAILED(transform_->GetAttributes(&attributes))) return false;
    UINT32 async = 0, aware = 0;
    ComPtr<IMFMediaEventGenerator> generator;
    attributes->GetUINT32(MF_TRANSFORM_ASYNC, &async);
    if (async && (FAILED(attributes->SetUINT32(MF_TRANSFORM_ASYNC_UNLOCK, TRUE)) ||
                  FAILED(transform_.As(&generator)))) return false;
    if (!SetLowLatency(attributes.Get(), transform_.Get(), *subtype_ == MFVideoFormat_H264,
                       manager_ != nullptr)) return false;
    if (manager_ && (FAILED(attributes->GetUINT32(MF_SA_D3D11_AWARE, &aware)) || !aware ||
        FAILED(transform_->ProcessMessage(MFT_MESSAGE_SET_D3D_MANAGER,
                   reinterpret_cast<ULONG_PTR>(manager_.Get()))))) return false;
    const auto streams = transform_->GetStreamIDs(1, &input_id_, 1, &output_id_);
    if (streams == E_NOTIMPL) input_id_ = output_id_ = 0;
    else if (FAILED(streams)) return false;
    ComPtr<IMFMediaType> input;
    if (FAILED(MFCreateMediaType(&input)) ||
        FAILED(input->SetGUID(MF_MT_MAJOR_TYPE, MFMediaType_Video)) ||
        FAILED(input->SetGUID(MF_MT_SUBTYPE, *subtype_)) ||
        FAILED(MFSetAttributeSize(input.Get(), MF_MT_FRAME_SIZE, width_, height_)) ||
        FAILED(MFSetAttributeRatio(input.Get(), MF_MT_FRAME_RATE, fps_, 1)) ||
        FAILED(input->SetUINT32(MF_MT_INTERLACE_MODE, MFVideoInterlace_Progressive)) ||
        (color_space_ == VideoColorSpace::Bt709Full && !nexdesk::mf::SetSdrColor(input.Get(), color_space_)) ||
        FAILED(transform_->SetInputType(input_id_, input.Get(), 0)) || !SetOutputType()) return false;
    if (generator) {
      events_ = Microsoft::WRL::Make<TransformEvents>(generator.Get());
      if (!events_ || !events_->Start()) return false;
    }
    return SUCCEEDED(transform_->ProcessMessage(MFT_MESSAGE_NOTIFY_BEGIN_STREAMING, 0)) &&
           SUCCEEDED(transform_->ProcessMessage(MFT_MESSAGE_NOTIFY_START_OF_STREAM, 0));
  }

  bool SetOutputType() {
    if (manager_) {
      ComPtr<IMFAttributes> output;
      if (SUCCEEDED(transform_->GetOutputStreamAttributes(output_id_, &output))) {
        // Request shader views and only the presentation allowance. Reference
        // surfaces required by the codec remain under the decoder's control.
        UINT32 bind = 0;
        output->GetUINT32(MF_SA_D3D11_BINDFLAGS, &bind);
        output->SetUINT32(MF_SA_D3D11_BINDFLAGS, bind | D3D11_BIND_SHADER_RESOURCE);
        output->SetUINT32(MF_SA_MINIMUM_OUTPUT_SAMPLE_COUNT, 1);
        output->SetUINT32(MF_SA_MINIMUM_OUTPUT_SAMPLE_COUNT_PROGRESSIVE, 1);
      }
    }
    for (DWORD index = 0; index < kMaxOutputTypes; ++index) {
      ComPtr<IMFMediaType> type;
      GUID format{};
      if (FAILED(transform_->GetOutputAvailableType(output_id_, index, &type))) break;
      if (FAILED(type->GetGUID(MF_MT_SUBTYPE, &format)) || format != MFVideoFormat_NV12) continue;
      UINT32 coded_width = width_, coded_height = height_;
      MFGetAttributeSize(type.Get(), MF_MT_FRAME_SIZE, &coded_width, &coded_height);
      if (!ValidSize(coded_width, coded_height)) continue;
      Extent visible{0, 0, coded_width, coded_height};
      for (const GUID* key : {&MF_MT_MINIMUM_DISPLAY_APERTURE, &MF_MT_GEOMETRIC_APERTURE}) {
        MFVideoArea aperture{};
        UINT32 size = 0;
        if (SUCCEEDED(type->GetBlob(*key, reinterpret_cast<UINT8*>(&aperture),
                                   sizeof(aperture), &size)) && size == sizeof(aperture) &&
            !aperture.OffsetX.fract && !aperture.OffsetY.fract) {
          const Extent candidate{UINT32(aperture.OffsetX.value), UINT32(aperture.OffsetY.value),
                                  UINT32(aperture.Area.cx), UINT32(aperture.Area.cy)};
          if (candidate.Fits(coded_width, coded_height)) {
            visible = candidate;
            break;
          }
        }
      }
      UINT32 stride = coded_width;
      type->GetUINT32(MF_MT_DEFAULT_STRIDE, &stride);
      if (stride < coded_width || stride > 65536 ||
          (color_space_ == VideoColorSpace::Bt709Full && !nexdesk::mf::SetSdrColor(type.Get(), color_space_)) ||
          FAILED(transform_->SetOutputType(output_id_, type.Get(), 0))) continue;
      coded_height_ = coded_height;
      stride_ = stride;
      visible_ = visible;
      return true;
    }
    return false;
  }

  HRESULT Submit(const uint8_t* bytes, DWORD length, int64_t time, bool key_frame) {
    ComPtr<IMFSample> sample;
    ComPtr<IMFMediaBuffer> buffer;
    if (FAILED(MFCreateSample(&sample)) || FAILED(MFCreateMemoryBuffer(length, &buffer)))
      return E_OUTOFMEMORY;
    BYTE* writable = nullptr;
    HRESULT result = buffer->Lock(&writable, nullptr, nullptr);
    if (FAILED(result)) return result;
    std::memcpy(writable, bytes, length);
    if (FAILED(result = buffer->Unlock()) || FAILED(result = buffer->SetCurrentLength(length)) ||
        FAILED(result = sample->AddBuffer(buffer.Get())) ||
        FAILED(result = sample->SetSampleTime(time * 10)) ||
        FAILED(result = sample->SetSampleDuration(10'000'000 / fps_))) return result;
    if (key_frame) sample->SetUINT32(MFSampleExtension_CleanPoint, TRUE);
    if (needs_key_frame_) sample->SetUINT32(MFSampleExtension_Discontinuity, TRUE);
    result = transform_->ProcessInput(input_id_, sample.Get(), 0);
    if (SUCCEEDED(result)) needs_key_frame_ = false;
    return result;
  }

  int Decode(const uint8_t* bytes, DWORD length, int64_t time, bool key_frame,
             NexDeskDecodedNv12& output, Clock::time_point started) {
    if (!events_) {
      const auto input = Submit(bytes, length, time, key_frame);
      if (FAILED(input) && input != MF_E_NOTACCEPTING) return NEXDESK_DECODE_FAILED;
      const int result = Receive(output, started);
      if (input == MF_E_NOTACCEPTING)
        return result == NEXDESK_DECODE_FRAME ? NEXDESK_DECODE_RETRY_INPUT : NEXDESK_DECODE_FAILED;
      return result;
    }
    bool submitted = false;
    const auto deadline = started + kOutputWait;
    while (Clock::now() < deadline) {
      if (!submitted && pending_inputs_) {
        if (FAILED(Submit(bytes, length, time, key_frame))) return NEXDESK_DECODE_FAILED;
        submitted = true;
        --pending_inputs_;
      }
      MediaEventType event = MEUnknown;
      const DWORD wait = events_->WaitUntil(deadline, event);
      if (wait == WAIT_TIMEOUT) break;
      if (wait != WAIT_OBJECT_0) return NEXDESK_DECODE_FAILED;
      if (event == METransformNeedInput) {
        ++pending_inputs_;
      } else if (event == METransformHaveOutput) {
        const int result = Receive(output, started);
        if (result != NEXDESK_DECODE_MORE_INPUT)
          return !submitted && result == NEXDESK_DECODE_FRAME ? NEXDESK_DECODE_RETRY_INPUT : result;
      }
    }
    return submitted ? NEXDESK_DECODE_MORE_INPUT : NEXDESK_DECODE_FAILED;
  }

  int Receive(NexDeskDecodedNv12& frame, Clock::time_point started) {
    for (int change = 0; change < 4; ++change) {
      const auto result = ReadOutput(frame, started);
      if (result != MF_E_TRANSFORM_STREAM_CHANGE) {
        if (result == MF_E_TRANSFORM_NEED_MORE_INPUT) return NEXDESK_DECODE_MORE_INPUT;
        return SUCCEEDED(result) ? NEXDESK_DECODE_FRAME : NEXDESK_DECODE_FAILED;
      }
      if (!SetOutputType()) break;
    }
    return NEXDESK_DECODE_FAILED;
  }

  HRESULT ReadOutput(NexDeskDecodedNv12& output, Clock::time_point started) {
    MFT_OUTPUT_STREAM_INFO info{};
    HRESULT result = transform_->GetOutputStreamInfo(output_id_, &info);
    if (FAILED(result)) return result;
    ComPtr<IMFSample> supplied;
    if (!(info.dwFlags & (MFT_OUTPUT_STREAM_PROVIDES_SAMPLES | MFT_OUTPUT_STREAM_CAN_PROVIDE_SAMPLES))) {
      if (manager_) return E_NOTIMPL;  // This MFT cannot provide a DXGI sample.
      ComPtr<IMFMediaBuffer> buffer;
      const DWORD size = (std::max)(info.cbSize, DWORD(stride_ * coded_height_ * 3 / 2));
      if (!size || size > kMaxNv12Buffer || FAILED(MFCreateSample(&supplied)) ||
          FAILED(MFCreateAlignedMemoryBuffer(size, info.cbAlignment, &buffer)) ||
          FAILED(supplied->AddBuffer(buffer.Get()))) return E_OUTOFMEMORY;
    }
    MFT_OUTPUT_DATA_BUFFER data{output_id_, supplied.Get(), 0, nullptr};
    DWORD status = 0;
    result = transform_->ProcessOutput(0, 1, &data, &status);
    ComPtr<IMFCollection> events;
    events.Attach(data.pEvents);
    ComPtr<IMFSample> sample;
    if (data.pSample == supplied.Get()) sample = std::move(supplied);
    else sample.Attach(data.pSample);
    if (FAILED(result)) return result;
    if (!sample || (data.dwStatus & MFT_OUTPUT_DATA_BUFFER_NO_SAMPLE) == MFT_OUTPUT_DATA_BUFFER_NO_SAMPLE)
      return MF_E_TRANSFORM_NEED_MORE_INPUT;

    auto frame = std::make_unique<Frame>();
    frame->foundation = foundation_;
    frame->sample = sample;
    frame->coded_height = coded_height_;
    frame->stride = stride_;
    frame->visible = visible_;
    LONGLONG timestamp = 0;
    if (FAILED(sample->GetSampleTime(&timestamp)) || timestamp < 0) return E_FAIL;
    if (manager_) {
      if (!GpuFrame(*frame)) return E_FAIL;
    } else if (FAILED(sample->ConvertToContiguousBuffer(&frame->buffer))) {
      return E_FAIL;
    }
    const auto elapsed = std::chrono::duration_cast<std::chrono::microseconds>(Clock::now() - started);
    output = {frame.get(), frame->texture.Get(), frame->subresource, visible_.x, visible_.y,
              visible_.width, visible_.height,
              uint32_t(std::clamp<int64_t>(elapsed.count(), 1, UINT32_MAX)), timestamp / 10};
    frame.release();
    return S_OK;
  }

  bool GpuFrame(Frame& frame) {
    ComPtr<IMFMediaBuffer> buffer;
    ComPtr<IMFDXGIBuffer> dxgi;
    if (FAILED(frame.sample->GetBufferByIndex(0, &buffer)) || FAILED(buffer.As(&dxgi)) ||
        FAILED(dxgi->GetResource(IID_PPV_ARGS(&frame.texture))) ||
        FAILED(dxgi->GetSubresourceIndex(&frame.subresource))) return false;
    ComPtr<ID3D11Device> owner;
    D3D11_TEXTURE2D_DESC desc{};
    frame.texture->GetDevice(&owner);
    frame.texture->GetDesc(&desc);
    return owner.Get() == device_.Get() && desc.Format == DXGI_FORMAT_NV12 &&
        desc.Usage == D3D11_USAGE_DEFAULT && !desc.CPUAccessFlags &&
        desc.MipLevels == 1 && desc.SampleDesc.Count == 1 && frame.subresource < desc.ArraySize &&
        visible_.Fits(desc.Width, desc.Height);
  }

  bool com_ = false, needs_key_frame_ = true;
  const GUID* subtype_ = nullptr;
  VideoColorSpace color_space_ = VideoColorSpace::Bt601Studio;
  UINT32 fps_ = 60, width_ = 0, height_ = 0;
  UINT32 stride_ = 0, coded_height_ = 0, pending_inputs_ = 0;
  DWORD input_id_ = 0, output_id_ = 0;
  Extent visible_;
  std::shared_ptr<Foundation> foundation_;
  ComPtr<ID3D11Device> device_;
  ComPtr<IMFDXGIDeviceManager> manager_;
  ComPtr<IMFActivate> activation_;
  ComPtr<IMFTransform> transform_;
  ComPtr<TransformEvents> events_;
};
}  // namespace

extern "C" void* nexdesk_mf_decode_open(uint32_t codec, uint32_t width, uint32_t height,
                                        uint32_t fps, void* device, uint32_t prefer_hardware) {
  return nexdesk_mf_decode_open_with_color(codec, width, height, fps, device, prefer_hardware,
                                          uint32_t(VideoColorSpace::Bt601Studio));
}

extern "C" void* nexdesk_mf_decode_open_with_color(uint32_t codec, uint32_t width, uint32_t height,
    uint32_t fps, void* device, uint32_t prefer_hardware, uint32_t color_space) {
  if (color_space > uint32_t(VideoColorSpace::Bt709Full)) return nullptr;
  try {
    auto decoder = std::make_unique<Decoder>();
    if (decoder->Start(codec, width, height, fps, static_cast<ID3D11Device*>(device),
                       prefer_hardware != 0, static_cast<VideoColorSpace>(color_space))) return decoder.release();
  } catch (...) {}
  return nullptr;
}

extern "C" int32_t nexdesk_mf_decode_push(void* decoder, const uint8_t* bytes, size_t length,
                                         int64_t time, uint32_t key_frame, NexDeskDecodedNv12* output) {
  if (!output) return NEXDESK_DECODE_FAILED;
  *output = {};
  if (!decoder || !bytes || !length || length > kMaxAccessUnit || time < 0 ||
      time > (std::numeric_limits<int64_t>::max)() / 10) return NEXDESK_DECODE_FAILED;
  try {
    return static_cast<Decoder*>(decoder)->Push(bytes, DWORD(length), time, key_frame != 0, *output);
  } catch (...) {
    return NEXDESK_DECODE_FAILED;
  }
}

extern "C" void nexdesk_mf_decode_close(void* decoder) { delete static_cast<Decoder*>(decoder); }

extern "C" uint32_t nexdesk_mf_decode_hardware(const void* decoder) {
  return decoder && static_cast<const Decoder*>(decoder)->hardware();
}

extern "C" void nexdesk_mf_decoded_release(void* lease) { delete static_cast<Frame*>(lease); }

extern "C" int32_t nexdesk_mf_decoded_copy_nv12(const void* lease, uint8_t* destination, size_t length) {
  return lease && static_cast<const Frame*>(lease)->CopyNv12(destination, length) ? 1 : 0;
}
