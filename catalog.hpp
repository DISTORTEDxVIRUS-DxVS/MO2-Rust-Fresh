#pragma once
#include <cstdint>
#include <span>
#include <string_view>
namespace mo2_rust {
struct Input { const wchar_t* data; std::size_t units; };
struct Span { std::size_t offset, len; };
struct Source { Span name, root; std::size_t rebuilt; };
struct Row {
  Span key, relative;
  std::size_t source;
  std::uint64_t size, modified;
  std::size_t flags;
  bool directory() const { return (flags & 1) != 0; }
  bool highest() const { return (flags & 2) != 0; }
  bool archived() const { return (flags & 4) != 0; }
  // For archived rows relative names the container. UINT32_MAX means unmatched.
  std::uint32_t pluginOrder() const { return static_cast<std::uint32_t>(flags >> 32); }
};
struct CatalogView {
  void* owner;
  const char* text;
  const Source* sources;
  std::size_t source_count;
  const Row* rows;
  std::size_t row_count;
};
struct ArchiveStats { std::size_t containers, parsed, published; };
static_assert(sizeof(wchar_t)==2 && sizeof(CatalogView)==48 &&
              sizeof(Row)==64 && sizeof(Source)==40);
extern "C" {
__declspec(dllimport) int mo2_layout_v7(const Input*,std::size_t,CatalogView*,ArchiveStats*,std::size_t);
__declspec(dllimport) int mo2_profile_v6(const Input*, std::size_t, CatalogView*, ArchiveStats*);
__declspec(dllimport) int mo2_sandbox_v5(const Input*, std::size_t, CatalogView*, ArchiveStats*);
__declspec(dllimport) int mo2_catalog_v2(const Input*, std::size_t, CatalogView*);
#ifdef MO2_ARCHIVE_CATALOG
__declspec(dllimport) int mo2_conflicts_v3(const Input*, std::size_t, CatalogView*);
#endif
__declspec(dllimport) void mo2_catalog_free_v2(CatalogView*);
}
class Catalog {
  CatalogView v{};
public:
  Catalog() = default;
  Catalog(const Catalog&) = delete;
  Catalog& operator=(const Catalog&) = delete;
  ~Catalog() { mo2_catalog_free_v2(&v); }
  int resolved(const std::wstring_view (&paths)[6], ArchiveStats& stats, std::size_t mode) {
    Input args[6]{};
    for (size_t i=0; i<6; ++i) args[i]={paths[i].data(),paths[i].size()};
    CatalogView next{};
    int result = mo2_layout_v7(args,8,&next,&stats,mode);
    if (!result) { mo2_catalog_free_v2(&v); v=next; }
    return result;
  }
  // A failed refresh leaves the last good in-memory view available.
  int load(std::wstring_view instance, std::wstring_view profile,
           std::wstring_view data, std::wstring_view cache, std::size_t workers=8,
           ArchiveStats* sandbox=nullptr, bool profileOnly=false) {
    const Input args[] = {{instance.data(),instance.size()}, {profile.data(),profile.size()},
                          {data.data(),data.size()}, {cache.data(),cache.size()}};
    CatalogView next{};
#ifdef MO2_ARCHIVE_CATALOG
    const int result = sandbox ? (profileOnly ? mo2_profile_v6 : mo2_sandbox_v5)(args, workers, &next, sandbox)
                               : mo2_conflicts_v3(args, workers, &next);
#else
    const int result = mo2_catalog_v2(args, workers, &next);
#endif
    if (!result) { mo2_catalog_free_v2(&v); v = next; }
    return result;
  }
  std::span<const Row> rows() const { return {v.rows,v.row_count}; }
  std::span<const Source> sources() const { return {v.sources,v.source_count}; }
  std::string_view utf8(Span s) const { return {v.text+s.offset,s.len}; }
};
} // namespace mo2_rust
