#pragma once
#include <cstdint>
#include <span>
#include <string_view>
namespace mo2_rust {
struct Wide {
  const wchar_t* data;
  std::size_t len;
  explicit Wide(std::wstring_view s): data(s.data()), len(s.size()) {}
};
struct MappingV4 {
  Wide source, target;
  std::uint32_t flags;
  MappingV4(std::wstring_view s,std::wstring_view t,bool dir,bool create):
    source(s), target(t), flags((dir?1u:0u)|(create?2u:0u)) {}
};
struct UpdateV4 {
  std::uint32_t mode; // 1 full, 2 file patch, 3 unchanged
  std::size_t calls, files, directories;
};
static_assert(sizeof(wchar_t)==2 && sizeof(MappingV4)==40 && sizeof(UpdateV4)==32);
struct Event;
using ApplyScan8=int (__cdecl *)(void*,const wchar_t*,const wchar_t*,std::uint32_t,
  const Event*,std::size_t,const wchar_t*,std::size_t);
using ApplyV4=int (__cdecl *)(void*,std::uint32_t,const wchar_t*,const wchar_t*,std::uint32_t);
extern "C" {
__declspec(dllimport) void* mo2_vfs_new_v4();
__declspec(dllimport) void mo2_vfs_free_v4(void*);
__declspec(dllimport) void mo2_vfs_reset_v4(void*);
__declspec(dllimport) int mo2_vfs_apply_v8(void*,const MappingV4*,std::size_t,
  const Wide*,std::size_t,const Wide*,std::size_t,std::size_t,void*,ApplyV4,ApplyScan8,UpdateV4*);
__declspec(dllimport) int mo2_vfs_apply_v4(void*,const MappingV4*,std::size_t,
  const Wide*,std::size_t,const Wide*,std::size_t,std::size_t,void*,ApplyV4,UpdateV4*);
}
class MappingSession {
  void* handle=mo2_vfs_new_v4();
public:
  MappingSession()=default;
  MappingSession(const MappingSession&)=delete;
  MappingSession& operator=(const MappingSession&)=delete;
  ~MappingSession(){mo2_vfs_free_v4(handle);}
  void invalidate(){mo2_vfs_reset_v4(handle);}
  // The caller owns the input strings through the end of the synchronous call.
  int update(std::span<const MappingV4> mounts, std::span<const Wide> suffixes,
             std::span<const Wide> directories, std::size_t workers,
             void* context, ApplyV4 apply, UpdateV4& result, ApplyScan8 scan=nullptr) {
    result={};
    return mo2_vfs_apply_v8(handle,mounts.data(),mounts.size(),suffixes.data(),suffixes.size(),
      directories.data(),directories.size(),workers,context,apply,scan,&result);
  }
};
}
