#pragma once
#include "vfs.hpp"
#include <algorithm>
#include <chrono>
#include <string>
#include <vector>
#include <utility>
#include <windows.h>
#include <usvfs.h>

namespace mo2_rust {
// One owner per connected USVFS controller. Never reuse after a reconnect.
// Check the live redirection tree before relying on an in-memory baseline.
class VerifiedController {
  using Clock = std::chrono::steady_clock;
  using LinkScan=BOOL (WINAPI *)(LPCWSTR,LPCWSTR,unsigned int,const Event*,
                                 size_t,LPCWSTR,size_t);
  struct Deployment {
    LinkScan link = nullptr;
    size_t batches=0;
    Clock::time_point first{};
    bool started=false;
  };
  MappingSession session;
  std::string previous;
  bool valid=false;
  using Sink9=BOOL (__cdecl *)(void*,const char*,size_t);
  using Stream9=BOOL (WINAPI *)(Sink9,void*,size_t*,size_t*);
  struct Reader {
    std::string& bytes;
    bool compare;
    size_t pos=0;
    static BOOL __cdecl consume(void* context,const char* data,size_t count) noexcept {
      auto& r=*static_cast<Reader*>(context);
      constexpr size_t maxBytes=256u*1024u*1024u;
      if (count>=maxBytes-r.pos) return FALSE;
      try {
        if (r.compare) {
          if (count>r.bytes.size()-r.pos ||
              r.bytes.compare(r.pos,count,data,count)!=0) return FALSE;
        } else {
          r.bytes.append(data,count);
        }
        r.pos+=count;
        return TRUE;
      } catch (...) { return FALSE; }
    }
  };
  bool readTree(Stream9 stream,bool compare,size_t hint=0) {
    if (!stream) {
      if (!compare) return snapshot(previous,hint);
      std::string current;
      return snapshot(current,previous.size()) && current==previous;
    }
    if (!compare) {
      previous.clear();
      if (previous.capacity()<hint) previous.reserve(hint);
    }
    Reader state{previous,compare};
    if (!stream(Reader::consume,&state,&tableCapacity,&tableUsed) ||
        state.pos==0 || state.pos!=previous.size()) return false;
    return true;
  }
  bool snapshot(std::string& text,std::size_t hint) {
    constexpr std::size_t maxBytes=256u*1024u*1024u;
    if (hint>=maxBytes) return false;
    text.resize(hint+1);
    std::size_t bytes=text.size();
    if (!usvfsCreateVFSDump(text.data(),&bytes) || bytes>=text.size()) {
      if (bytes>=maxBytes) return false;
      ++retries;
      text.resize(bytes+1);
      bytes=text.size();
      if (!usvfsCreateVFSDump(text.data(),&bytes) || bytes>=text.size()) return false;
    }
    text.resize(bytes);
    return true;
  }
  static int __cdecl directory(void* context, LPCWSTR source, LPCWSTR target,
      std::uint32_t flags, const Event* events, size_t count,
      LPCWSTR names, size_t units) noexcept {
    auto& time=*static_cast<Deployment*>(context);
    ++time.batches;
    return time.link(source,target,flags,events,count,names,units)!=FALSE;
  }
  static int __cdecl dispatch(void* context, std::uint32_t op,const wchar_t* source,
                               const wchar_t* target,std::uint32_t flags) noexcept {
    try {
      auto& time=*static_cast<Deployment*>(context);
      if (!time.started) {
        time.first=Clock::now();
        time.started=true;
      }
      switch(op) {
      case 0: usvfsClearVirtualMappings(); return 1;
      case 1: return usvfsVirtualLinkDirectoryStatic(source,target,flags)!=FALSE;
      case 2: return usvfsVirtualLinkFile(source,target,flags)!=FALSE;
      default: return 0;
      }
    } catch (...) { return 0; }
  }
public:
  std::int64_t planMs=0, deployMs=0, verifyMs=0;
  unsigned retries=0;
  size_t batches=0;
  size_t tableCapacity=0,tableUsed=0;
  size_t retained() const noexcept { return previous.capacity(); }
  std::string_view verifiedSnapshot() const noexcept {
    return valid ? std::string_view(previous) : std::string_view();
  }
  void invalidate() {
    valid=false;
    std::string{}.swap(previous);
    session.invalidate();
  }
  bool update(std::span<const MappingV4> mounts,std::span<const Wide> suffixes,
              std::span<const Wide> directories,std::size_t workers,UpdateV4& result) {
    try {
      retries=0;
      const auto start=Clock::now();
      auto module=GetModuleHandleW(L"usvfs_x64.dll");
      const auto stream=module ? reinterpret_cast<Stream9>(
          GetProcAddress(module,"usvfsStreamTree9")) : nullptr;
      tableCapacity=tableUsed=0;
      if (valid && !readTree(stream,true)) invalidate();
      if (!valid) session.invalidate();
      Deployment time;
      // Optional extension of the already linked, private x64 controller.
      // Original MO2 libraries continue to receive recursive directory calls.
      if (module)
        time.link=reinterpret_cast<LinkScan>(GetProcAddress(module,"usvfsLinkSnapshot8"));
      const auto plan=Clock::now();
      if (session.update(mounts,suffixes,directories,workers,&time,dispatch,result,time.link ? directory : nullptr)!=0) {
        invalidate();
        return false;
      }
      const auto deployed=Clock::now();
      batches=time.batches;
      if (result.mode!=3) {
        // Keep one baseline. Compare later serializations in bounded blocks.
        // Unmodified controllers still use the size-checked legacy dump.
        const auto entries=std::min<size_t>(result.files+result.directories,131072);
        const auto hint=std::max<size_t>(65536,entries*(stream?208u:384u));
        valid=readTree(stream,false,hint);
        if (!valid) invalidate();
      }
      const auto end=Clock::now();
      const auto apply=time.started ? time.first : deployed;
      using std::chrono::duration_cast;
      using std::chrono::milliseconds;
      planMs=duration_cast<milliseconds>(apply-plan).count();
      deployMs=duration_cast<milliseconds>(deployed-apply).count();
      verifyMs=duration_cast<milliseconds>((plan-start)+(end-deployed)).count();
      return true;
    } catch (...) {
      invalidate();
      return false;
    }
  }
};
} // namespace mo2_rust
