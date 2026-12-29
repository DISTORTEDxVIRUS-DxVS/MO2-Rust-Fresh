#define NOMINMAX
#include <windows.h>
#include "usvfs_controller.hpp"
#include <filesystem>
#include <fstream>
#include <iostream>
#include <stdexcept>
#include <string>
namespace fs = std::filesystem;
using namespace mo2_rust;

void check(bool ok) {
  if (!ok) throw std::runtime_error("deployment mismatch");
}
int wmain(int argc,wchar_t** argv) try {
  check(argc==3);
  const fs::path root=fs::absolute(argv[1]);
  check(!fs::exists(root) && !fs::exists(argv[2]));
  fs::create_directories(root);
  for (auto dir : {L"Data",L"A/empty",L"A/.git/hidden",L"A/a/child",
                   L"A/z/nested",L"B/a",L"write",L"B/z/nested"})
    fs::create_directories(root/dir);
  for (auto file : {L"A/.git/hidden/ignored",L"A/a/child/a",L"A/a/double.mohidden",
                    L"A/a/shared",L"B/a/shared",L"A/z/nested/\u00e9.dds",
                    L"B/z/nested/other",L"B/info.txt"})
    std::ofstream(root/file)<<"fixture";
  auto params=usvfsCreateParameters();
  const auto tag="dev8test_"+std::to_string(GetCurrentProcessId());
  usvfsSetInstanceName(params,tag.c_str());
  usvfsSetLogLevel(params,LogLevel::Error);
  check(usvfsCreateVFS(params));
  usvfsFreeParameters(params);
  wchar_t suffix[]=L".mohidden",dir[]=L".git";
  usvfsAddSkipFileSuffix(suffix);
  usvfsAddSkipDirectory(dir);
  const Wide skip[]{Wide(suffix)},exclude[]{Wide(dir)};
  const auto a=(root/L"A").wstring(),b=(root/L"B").wstring(),
    out=(root/L"write").wstring(),data=(root/L"Data").wstring(),
    info=(root/L"B/info.txt").wstring(),dest=(root/L"Data/info-alias.txt").wstring();
  MappingV4 mounts[]{{a,data,true,false},{b,data,true,false},
                     {out,data,true,true},{info,dest,false,false}};
  VerifiedController controller;
  std::ofstream evidence(fs::path(argv[2]),std::ios::binary);
  auto run=[&](int mode) {
    UpdateV4 r{};
    check(controller.update(mounts,skip,exclude,3,r));
    check(r.mode==mode);
    auto tree=std::string(controller.verifiedSnapshot());
    check(!tree.empty() && tree.find("ignored")==std::string::npos &&
          tree.find("double.mohidden")==std::string::npos &&
          tree.find("info-alias.txt")!=std::string::npos);
    evidence<<tree;
    check(bool(evidence));
    std::cout<<"mode="<<mode<<" calls="<<r.calls<<" batches="<<controller.batches<<std::endl;
  };
  run(1);
  run(3);
  std::ofstream(root/L"B/a/extra")<<"extra";
  run(2);
  usvfsClearVirtualMappings();
  run(1);
  fs::create_directory(root/L"write/new");
  run(1);
  std::ofstream(root/L"A/newfile")<<"text";
  run(2);
  usvfsDisconnectVFS();
  return 0;
} catch(const std::exception& e) {std::cerr<<e.what()<<std::endl;return 1;}
