#pragma once
#include <cstddef>
#include <cstdint>
#include <optional>
#include <string_view>

namespace mo2_rust {
struct Event {
  std::uint32_t offset, length, kind, reserved;
  std::uint64_t modified, size;
};
struct View {
  void* owner;
  const Event* events;
  std::size_t count;
  const wchar_t* names;
  std::size_t units;
};
static_assert(sizeof(wchar_t) == 2 && sizeof(Event) == 32 && sizeof(View) == 40);

extern "C" {
__declspec(dllimport) int mo2_scan_v1(const wchar_t*, std::size_t, View*);
__declspec(dllimport) void mo2_free_v1(View*);
__declspec(dllimport) void* mo2_lookup_new_v1();
__declspec(dllimport) void mo2_lookup_drop_v1(void*);
__declspec(dllimport) std::uint32_t mo2_lookup_v1(
    const void*, std::uint32_t, const wchar_t*, std::size_t, std::uint32_t);
}

template<class Open, class Close, class File>
bool walk(std::wstring_view path, Open open, Close close, File file) {
  View v{};
  if (mo2_scan_v1(path.data(), path.size(), &v) != 0)
    return false; // no callbacks yet, safe to use the stock walker
  struct Release {
    View* view;
    ~Release() { mo2_free_v1(view); }
  } release{&v};
  for (std::size_t i = 0; i < v.count; ++i) {
    const auto& e = v.events[i];
    const std::wstring_view name(v.names + e.offset, e.length);
    if (e.kind == 1) open(name);
    else if (e.kind == 2) close(name);
    else file(name, e.modified, e.size);
  }
  return true;
}

class Lookup {
  void* handle = mo2_lookup_new_v1();
public:
  Lookup() = default;
  Lookup(const Lookup&) = delete;
  Lookup& operator=(const Lookup&) = delete;
  ~Lookup() { mo2_lookup_drop_v1(handle); }

  std::optional<unsigned> get(std::wstring_view name) const {
    auto id = mo2_lookup_v1(handle, 0, name.data(), name.size(), 0);
    if (id == UINT32_MAX) return std::nullopt;
    return id;
  }
  void emplace(std::wstring_view name, unsigned id) {
    mo2_lookup_v1(handle, 1, name.data(), name.size(), id);
  }
  void eraseName(std::wstring_view name) {
    mo2_lookup_v1(handle, 2, name.data(), name.size(), 0);
  }
  void clear() { mo2_lookup_v1(handle, 3, nullptr, 0, 0); }
};
} // namespace mo2_rust
