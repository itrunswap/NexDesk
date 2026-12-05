#ifndef RUNNER_PREVIEW_TEXTURE_H_
#define RUNNER_PREVIEW_TEXTURE_H_

#include <flutter/method_channel.h>
#include <flutter/plugin_registrar_windows.h>
#include <windows.h>

#include <memory>
#include <unordered_map>

namespace nexdesk { class PreviewDevice; }

class PreviewTexture {
 public:
  PreviewTexture(flutter::PluginRegistrarWindows* registrar, HWND window);
  ~PreviewTexture();

  PreviewTexture(const PreviewTexture&) = delete;
  PreviewTexture& operator=(const PreviewTexture&) = delete;

  bool OnTimer(WPARAM timer);
  static constexpr UINT WM_APP_FRAME_READY = WM_APP + 64;
  void OnFrameReady(uint64_t viewer, LPARAM gpu_event = 0);
  void OnFileDrop(WPARAM handle);

 private:
  struct Texture;
  bool Register(std::shared_ptr<Texture> candidate);
  bool SetAcceleration(Texture& texture, bool enabled, bool recreate = false);
  void ReportTextureChange(uint64_t viewer);
  std::shared_ptr<nexdesk::PreviewDevice> Graphics();
  void Detach(uint64_t viewer);
  bool SetFullscreen(bool enabled);

  HWND window_;
  flutter::PluginRegistrarWindows* plugin_;
  flutter::TextureRegistrar* registrar_;
  flutter::MethodChannel<flutter::EncodableValue> channel_;
  std::unordered_map<uint64_t, std::shared_ptr<Texture>> textures_;
  UINT_PTR timer_ = 0;
  UINT_PTR recovery_timer_ = 0;
  LONG_PTR window_style_ = 0;
  WINDOWPLACEMENT placement_{};
  bool fullscreen_ = false;
  bool drops_ = false;
  std::shared_ptr<nexdesk::PreviewDevice> graphics_;
  bool graphics_checked_ = false;
  uint32_t graphics_generation_ = 0;
};

#endif  // RUNNER_PREVIEW_TEXTURE_H_
