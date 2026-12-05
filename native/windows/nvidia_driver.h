#pragma once

#include <windows.h>
#include <cstring>

namespace nexdesk::nvidia {

class DriverModule {
 public:
  // Keep this reference for the process lifetime. A static destructor can run
  // under the Windows loader lock when the FFI DLL is detached.
  explicit DriverModule(const wchar_t* name)
      : handle_(LoadLibraryExW(name, nullptr, LOAD_LIBRARY_SEARCH_SYSTEM32)) {}
  DriverModule(const DriverModule&) = delete;
  DriverModule& operator=(const DriverModule&) = delete;

  template <typename T>
  T symbol(const char* name) const {
    const auto address = handle_ ? GetProcAddress(handle_, name) : nullptr;
    if (!address) return nullptr;
    T result = nullptr;
    static_assert(sizeof(result) == sizeof(address));
    std::memcpy(&result, &address, sizeof(result));
    return result;
  }

 private:
  const HMODULE handle_;
};

}  // namespace nexdesk::nvidia
