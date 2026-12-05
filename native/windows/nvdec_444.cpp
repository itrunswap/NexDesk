#include "capture_surface.h"
#include "nvidia_444.h"
#include "nvidia_driver.h"
#include "vendor/ffnvcodec/dynlink_cuda.h"
#include "vendor/ffnvcodec/dynlink_nvcuvid.h"

#include <array>
#include <chrono>
#include <cstring>
#include <optional>
#include <utility>

namespace {
using Microsoft::WRL::ComPtr;
using nexdesk::nvidia::DriverModule;
using Clock = std::chrono::steady_clock;
constexpr size_t kMaxInput = 16 * 1024 * 1024;

struct DecoderApi {
  DriverModule cuda{L"nvcuda.dll"}, cuvid{L"nvcuvid.dll"};
#define CUDA_PROC(member, name) t##name* member = cuda.symbol<t##name*>(#name)
#define CUVID_PROC(member, name) t##name* member = cuvid.symbol<t##name*>(#name)
  CUDA_PROC(init, cuInit);
  CUDA_PROC(adapter, cuD3D11GetDevice);
  CUDA_PROC(create_context, cuCtxCreate_v2);
  CUDA_PROC(push_context, cuCtxPushCurrent_v2);
  CUDA_PROC(pop_context, cuCtxPopCurrent_v2);
  CUDA_PROC(destroy_context, cuCtxDestroy_v2);
  CUDA_PROC(register_texture, cuGraphicsD3D11RegisterResource);
  CUDA_PROC(unregister_texture, cuGraphicsUnregisterResource);
  CUDA_PROC(map_textures, cuGraphicsMapResources);
  CUDA_PROC(unmap_textures, cuGraphicsUnmapResources);
  CUDA_PROC(array, cuGraphicsSubResourceGetMappedArray);
  CUDA_PROC(copy, cuMemcpy2DAsync_v2);
  CUDA_PROC(wait, cuStreamSynchronize);
  CUVID_PROC(caps, cuvidGetDecoderCaps);
  CUVID_PROC(create_parser, cuvidCreateVideoParser);
  CUVID_PROC(parse, cuvidParseVideoData);
  CUVID_PROC(destroy_parser, cuvidDestroyVideoParser);
  CUVID_PROC(create_decoder, cuvidCreateDecoder);
  CUVID_PROC(destroy_decoder, cuvidDestroyDecoder);
  CUVID_PROC(decode, cuvidDecodePicture);
  CUVID_PROC(map_frame, cuvidMapVideoFrame64);
  CUVID_PROC(unmap_frame, cuvidUnmapVideoFrame64);
#undef CUDA_PROC
#undef CUVID_PROC
  const bool available = init && adapter && create_context && push_context && pop_context &&
      destroy_context && register_texture && unregister_texture && map_textures && unmap_textures &&
      array && copy && wait && caps && create_parser && parse && destroy_parser &&
      create_decoder && destroy_decoder && decode && map_frame && unmap_frame;
};

const DecoderApi& Api() {
  static const DecoderApi api;
  return api;
}

class CurrentContext {
 public:
  CurrentContext(const DecoderApi& api, CUcontext context)
      : api_(api), active_(context && api.push_context(context) == CUDA_SUCCESS) {}
  ~CurrentContext() {
    if (active_) {
      CUcontext popped = nullptr;
      api_.pop_context(&popped);
    }
  }
  explicit operator bool() const { return active_; }

 private:
  const DecoderApi& api_;
  const bool active_;
};

struct Planes {
  std::array<ComPtr<ID3D11Texture2D>, 3> textures;
};
using PlaneLease = std::shared_ptr<Planes>;

class Decoder444 {
 public:
  ~Decoder444() {
    if (!context_) return;
    {
      const CurrentContext current(api_, context_);
      if (current) {
        if (parser_) api_.destroy_parser(parser_);
        if (decoder_) api_.destroy_decoder(decoder_);
        for (auto& slot : pool_) UnregisterTextures(slot);
      }
    }
    api_.destroy_context(context_);
  }

  bool Start(UINT width, UINT height, ID3D11Device* device) {
    if (!api_.available || width < 2 || height < 2 || width > 4096 || height > 4096 ||
        ((width | height) & 1) || width * height > 4096 * 2304 ||
        api_.init(0) != CUDA_SUCCESS) return false;
    width_ = width;
    height_ = height;
    if (device) {
      if (device->GetCreationFlags() & D3D11_CREATE_DEVICE_SINGLETHREADED) return false;
      ComPtr<ID3D11DeviceContext> immediate;
      ComPtr<ID3D11Multithread> threading;
      device->GetImmediateContext(&immediate);
      if (!immediate || FAILED(immediate.As(&threading))) return false;
      threading->SetMultithreadProtected(TRUE);
      device_ = device;
    } else {
      ComPtr<ID3D11DeviceContext> immediate;
      if (!CreateCaptureDevice(nullptr, true, &device_, &immediate)) return false;
    }
    ComPtr<IDXGIDevice> dxgi;
    ComPtr<IDXGIAdapter> adapter;
    CUdevice ordinal = 0;
    CUcontext popped = nullptr;
    if (FAILED(device_.As(&dxgi)) || FAILED(dxgi->GetAdapter(&adapter)) ||
        api_.adapter(&ordinal, adapter.Get()) != CUDA_SUCCESS ||
        api_.create_context(&context_, CU_CTX_SCHED_BLOCKING_SYNC, ordinal) != CUDA_SUCCESS ||
        api_.pop_context(&popped) != CUDA_SUCCESS) return false;
    const CurrentContext current(api_, context_);
    CUVIDDECODECAPS caps{};
    caps.eCodecType = cudaVideoCodec_HEVC;
    caps.eChromaFormat = cudaVideoChromaFormat_444;
    if (!current || api_.caps(&caps) != CUDA_SUCCESS || !caps.bIsSupported ||
        !(caps.nOutputFormatMask & (1 << cudaVideoSurfaceFormat_YUV444)) ||
        width < caps.nMinWidth || height < caps.nMinHeight ||
        width > caps.nMaxWidth || height > caps.nMaxHeight ||
        ((width + 15) / 16) * ((height + 15) / 16) > caps.nMaxMBCount ||
        !CreateSlot(pool_.front())) return false;
    CUVIDPARSERPARAMS params{};
    params.CodecType = cudaVideoCodec_HEVC;
    params.ulMaxNumDecodeSurfaces = 1;
    params.ulClockRate = 1'000'000;
    params.ulMaxDisplayDelay = 0;
    params.pUserData = this;
    params.pfnSequenceCallback = &Sequence;
    params.pfnDecodePicture = &Decode;
    params.pfnDisplayPicture = &Display;
    return api_.create_parser(&parser_, &params) == CUDA_SUCCESS;
  }

  int Push(const uint8_t* data, size_t size, int64_t timestamp, bool key, NexDeskDecoded444& output) {
    if (!data || !size || size > kMaxInput || timestamp < 0) return NEXDESK_DECODE_FAILED;
    if (!started_ && !key) return NEXDESK_DECODE_NEEDS_KEY_FRAME;
    const CurrentContext current(api_, context_);
    if (!current) return NEXDESK_DECODE_FAILED;
    const auto start = Clock::now();
    pending_.reset();
    CUVIDSOURCEDATAPACKET packet{};
    packet.flags = CUVID_PKT_TIMESTAMP | CUVID_PKT_ENDOFPICTURE;
    packet.payload = data;
    packet.payload_size = static_cast<unsigned long>(size);
    packet.timestamp = timestamp;
    if (api_.parse(parser_, &packet) != CUDA_SUCCESS || callback_failed_) return NEXDESK_DECODE_FAILED;
    started_ = true;
    const auto picture = std::exchange(pending_, std::nullopt);
    if (!picture) return NEXDESK_DECODE_MORE_INPUT;
    for (auto& slot : pool_) {
      if (slot.planes && slot.planes.use_count() != 1) continue;
      if (!slot.planes && !CreateSlot(slot)) return NEXDESK_DECODE_FAILED;
      if (!CopyPicture(slot, *picture)) return NEXDESK_DECODE_FAILED;
      auto lease = std::make_unique<PlaneLease>(slot.planes);
      output = {lease.release(), {slot.planes->textures[0].Get(), slot.planes->textures[1].Get(),
                 slot.planes->textures[2].Get()}, width_, height_,
                uint32_t(std::chrono::duration_cast<std::chrono::microseconds>(Clock::now() - start).count()),
                picture->timestamp};
      return NEXDESK_DECODE_FRAME;
    }
    // Decode already advanced the reference chain. Retire only this output;
    // the caller must neither retry the input nor wait for it to be displayed.
    output.timestamp_us = picture->timestamp;
    return NEXDESK_DECODE_SURFACE_BUSY;
  }

 private:
  struct Slot {
    PlaneLease planes;
    std::array<CUgraphicsResource, 3> resources{};
  };

  void UnregisterTextures(Slot& slot) {
    for (auto& resource : slot.resources) {
      if (resource) api_.unregister_texture(resource);
      resource = nullptr;
    }
  }

  bool CreateSlot(Slot& slot) {
    auto planes = std::make_shared<Planes>();
    D3D11_TEXTURE2D_DESC desc{};
    desc.Width = width_;
    desc.Height = height_;
    desc.ArraySize = desc.MipLevels = desc.SampleDesc.Count = 1;
    desc.Format = DXGI_FORMAT_R8_UNORM;
    desc.BindFlags = D3D11_BIND_SHADER_RESOURCE;
    for (size_t i = 0; i < planes->textures.size(); ++i) {
      CUgraphicsResource resource = nullptr;
      if (FAILED(device_->CreateTexture2D(&desc, nullptr, &planes->textures[i])) ||
          api_.register_texture(&resource, planes->textures[i].Get(), 0) != CUDA_SUCCESS) {
        UnregisterTextures(slot);
        return false;
      }
      slot.resources[i] = resource;
    }
    slot.planes = std::move(planes);
    return true;
  }

  static int CUDAAPI Sequence(void* user, CUVIDEOFORMAT* format) {
    auto& self = *static_cast<Decoder444*>(user);
    const auto area = format->display_area;
    const auto surfaces = format->min_num_decode_surfaces;
    const auto color = format->video_signal_description;
    if (format->codec != cudaVideoCodec_HEVC || format->chroma_format != cudaVideoChromaFormat_444 ||
        format->bit_depth_luma_minus8 || format->bit_depth_chroma_minus8 || !format->progressive_sequence ||
        area.left < 0 || area.top < 0 || area.right <= area.left || area.bottom <= area.top ||
        format->coded_width > 4096 || format->coded_height > 4096 ||
        unsigned(area.right) > format->coded_width || unsigned(area.bottom) > format->coded_height ||
        unsigned(area.right - area.left) != self.width_ || unsigned(area.bottom - area.top) != self.height_ ||
        !surfaces || surfaces > 24 || !color.video_full_range_flag ||
        color.matrix_coefficients != 1) {
      self.callback_failed_ = true;
      return 0;
    }
    if (self.decoder_) {
      self.callback_failed_ = self.coded_width_ != format->coded_width ||
          self.coded_height_ != format->coded_height || self.decode_surfaces_ != surfaces;
      return self.callback_failed_ ? 0 : surfaces;
    }
    CUVIDDECODECREATEINFO config{};
    config.CodecType = cudaVideoCodec_HEVC;
    config.ChromaFormat = cudaVideoChromaFormat_444;
    config.OutputFormat = cudaVideoSurfaceFormat_YUV444;
    config.DeinterlaceMode = cudaVideoDeinterlaceMode_Weave;
    config.ulCreationFlags = cudaVideoCreate_PreferCUVID;
    config.ulNumDecodeSurfaces = surfaces;
    config.ulNumOutputSurfaces = 1;
    config.ulWidth = format->coded_width;
    config.ulHeight = format->coded_height;
    config.ulTargetWidth = self.width_;
    config.ulTargetHeight = self.height_;
    config.display_area = {short(area.left), short(area.top), short(area.right), short(area.bottom)};
    config.target_rect = {0, 0, short(self.width_), short(self.height_)};
    self.callback_failed_ = self.api_.create_decoder(&self.decoder_, &config) != CUDA_SUCCESS;
    self.coded_width_ = format->coded_width;
    self.coded_height_ = format->coded_height;
    self.decode_surfaces_ = surfaces;
    return self.callback_failed_ ? 0 : surfaces;
  }

  static int CUDAAPI Decode(void* user, CUVIDPICPARAMS* picture) {
    auto& self = *static_cast<Decoder444*>(user);
    self.callback_failed_ = !self.decoder_ || self.api_.decode(self.decoder_, picture) != CUDA_SUCCESS;
    return !self.callback_failed_;
  }

  static int CUDAAPI Display(void* user, CUVIDPARSERDISPINFO* picture) {
    auto& self = *static_cast<Decoder444*>(user);
    if (!picture) return 0;
    self.pending_ = *picture;
    return 1;
  }

  bool CopyPicture(Slot& slot, const CUVIDPARSERDISPINFO& picture) {
    CUVIDPROCPARAMS process{};
    process.progressive_frame = picture.progressive_frame;
    process.top_field_first = picture.top_field_first;
    process.unpaired_field = 1;
    unsigned long long pointer = 0;
    unsigned pitch = 0;
    if (api_.map_frame(decoder_, picture.picture_index, &pointer, &pitch, &process) != CUDA_SUCCESS)
      return false;
    auto* resources = slot.resources.data();
    bool ok = pitch >= width_ && api_.map_textures(3, resources, nullptr) == CUDA_SUCCESS;
    if (ok) {
      for (unsigned i = 0; i < 3; ++i) {
        CUDA_MEMCPY2D copy{};
        copy.srcMemoryType = CU_MEMORYTYPE_DEVICE;
        copy.srcDevice = CUdeviceptr(pointer) + size_t(pitch) * height_ * i;
        copy.srcPitch = pitch;
        copy.dstMemoryType = CU_MEMORYTYPE_ARRAY;
        copy.WidthInBytes = width_;
        copy.Height = height_;
        if (api_.array(&copy.dstArray, resources[i], 0, 0) != CUDA_SUCCESS ||
            api_.copy(&copy, nullptr) != CUDA_SUCCESS) {
          ok = false;
          break;
        }
      }
      const auto unmapped = api_.unmap_textures(3, resources, nullptr);
      // All plane copies must finish before the decoder can reuse the picture.
      const auto completed = api_.wait(nullptr);
      ok = ok && unmapped == CUDA_SUCCESS && completed == CUDA_SUCCESS;
    }
    const auto released = api_.unmap_frame(decoder_, pointer);
    return ok && released == CUDA_SUCCESS;
  }

  const DecoderApi& api_ = Api();
  ComPtr<ID3D11Device> device_;
  CUcontext context_ = nullptr;
  CUvideoparser parser_ = nullptr;
  CUvideodecoder decoder_ = nullptr;
  std::array<Slot, 6> pool_{};
  std::optional<CUVIDPARSERDISPINFO> pending_;
  UINT width_ = 0, height_ = 0;
  UINT coded_width_ = 0, coded_height_ = 0, decode_surfaces_ = 0;
  bool started_ = false, callback_failed_ = false;
};
}  // namespace

extern "C" void* nexdesk_nvdec_444_open(uint32_t width, uint32_t height, void* device) {
  try {
    auto decoder = std::make_unique<Decoder444>();
    if (decoder->Start(width, height, static_cast<ID3D11Device*>(device))) return decoder.release();
  } catch (...) {}
  return nullptr;
}

extern "C" int32_t nexdesk_nvdec_444_probe() {
  const std::unique_ptr<void, decltype(&nexdesk_nvdec_444_close)> probe(
      nexdesk_nvdec_444_open(640, 360, nullptr), nexdesk_nvdec_444_close);
  return bool(probe);
}

extern "C" int32_t nexdesk_nvdec_444_push(void* handle, const uint8_t* bytes, size_t length,
    int64_t timestamp, uint32_t key, NexDeskDecoded444* output) {
  if (!handle || !output) return NEXDESK_DECODE_FAILED;
  *output = {};
  try {
    return static_cast<Decoder444*>(handle)->Push(bytes, length, timestamp, key != 0, *output);
  } catch (...) { return NEXDESK_DECODE_FAILED; }
}

extern "C" void nexdesk_nvdec_444_close(void* handle) { delete static_cast<Decoder444*>(handle); }
extern "C" void nexdesk_nvdec_444_release(void* lease) { delete static_cast<PlaneLease*>(lease); }

extern "C" int32_t nexdesk_nvdec_444_copy(const void* lease, uint8_t* out, size_t length) {
  if (!lease || !out) return 0;
  const auto& planes = **static_cast<const PlaneLease*>(lease);
  D3D11_TEXTURE2D_DESC desc{};
  planes.textures[0]->GetDesc(&desc);
  const auto plane_size = size_t(desc.Width) * desc.Height;
  if (length != plane_size * 3) return 0;
  ComPtr<ID3D11Device> device;
  ComPtr<ID3D11DeviceContext> context;
  ComPtr<ID3D11Texture2D> staging;
  planes.textures[0]->GetDevice(&device);
  device->GetImmediateContext(&context);
  desc.BindFlags = 0;
  desc.Usage = D3D11_USAGE_STAGING;
  desc.CPUAccessFlags = D3D11_CPU_ACCESS_READ;
  if (FAILED(device->CreateTexture2D(&desc, nullptr, &staging))) return 0;
  for (size_t i = 0; i < planes.textures.size(); ++i) {
    context->CopyResource(staging.Get(), planes.textures[i].Get());
    D3D11_MAPPED_SUBRESOURCE map{};
    if (FAILED(context->Map(staging.Get(), 0, D3D11_MAP_READ, 0, &map))) return 0;
    const auto* pixels = static_cast<const uint8_t*>(map.pData);
    for (UINT y = 0; y < desc.Height; ++y)
      std::memcpy(out + i * plane_size + size_t(y) * desc.Width,
                  pixels + size_t(y) * map.RowPitch, desc.Width);
    context->Unmap(staging.Get(), 0);
  }
  return 1;
}
