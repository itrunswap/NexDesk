#include <flutter/dart_project.h>
#include <flutter/flutter_view_controller.h>
#include <flutter_windows.h>
#include <windows.h>

#include <algorithm>

#include "flutter_window.h"
#include "utils.h"

namespace {

bool CreateMainWindow(FlutterWindow& window) {
  constexpr int kWidth = 1060;
  constexpr int kHeight = 680;
  RECT work{};
  if (!::SystemParametersInfoW(SPI_GETWORKAREA, 0, &work, 0) ||
      work.right <= work.left || work.bottom <= work.top) {
    return window.Create(L"邻窗 Twinsill", {10, 10}, {kWidth, kHeight});
  }

  const HMONITOR monitor = ::MonitorFromPoint({0, 0}, MONITOR_DEFAULTTOPRIMARY);
  const int dpi = static_cast<int>(FlutterDesktopGetDpiForMonitor(monitor));
  const LONG work_width = work.right - work.left;
  const LONG work_height = work.bottom - work.top;
  const LONG width = (std::min<LONG>)(MulDiv(kWidth, dpi, 96), work_width * 9 / 10);
  const LONG height = (std::min<LONG>)(MulDiv(kHeight, dpi, 96), work_height * 9 / 10);
  const LONG left = work.left + (work_width - width) / 2;
  const LONG top = work.top + (work_height - height) / 2;
  return window.CreateAtPixelBounds(L"邻窗 Twinsill", {left, top, left + width, top + height});
}

}  // namespace

int APIENTRY wWinMain(_In_ HINSTANCE instance, _In_opt_ HINSTANCE prev,
                      _In_ wchar_t *command_line, _In_ int show_command) {
  // Attach to console when present (e.g., 'flutter run') or create a
  // new console when running with a debugger.
  if (!::AttachConsole(ATTACH_PARENT_PROCESS) && ::IsDebuggerPresent()) {
    CreateAndAttachConsole();
  }

  // Initialize COM, so that it is available for use in the library and/or
  // plugins.
  ::CoInitializeEx(nullptr, COINIT_APARTMENTTHREADED);

  flutter::DartProject project(L"data");

  std::vector<std::string> command_line_arguments =
      GetCommandLineArguments();

  project.set_dart_entrypoint_arguments(std::move(command_line_arguments));

  FlutterWindow window(project);
  if (!CreateMainWindow(window)) {
    return EXIT_FAILURE;
  }
  window.SetQuitOnClose(true);

  ::MSG msg;
  while (::GetMessage(&msg, nullptr, 0, 0)) {
    ::TranslateMessage(&msg);
    ::DispatchMessage(&msg);
  }

  ::CoUninitialize();
  return EXIT_SUCCESS;
}
