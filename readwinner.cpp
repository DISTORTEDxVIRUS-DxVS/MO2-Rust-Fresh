#include <windows.h>
#include <filesystem>
#include <fstream>
#include <string>
int WINAPI wWinMain(HINSTANCE,HINSTANCE,PWSTR args,int) {
  wchar_t exe[32768];
  auto n=GetModuleFileNameW(nullptr,exe,32768);
  if(!n || n==32768) return 2;
  auto path=std::filesystem::path(exe).parent_path()/L"Data"/L"textures"/L"winner.txt";
  std::wifstream data(path);
  std::wstring line;
  if(!std::getline(data,line)) line=L"File missing";
  if (std::wstring(args)==L"--probe")
    return line==L"Amber" ? 11 : line==L"Indigo" ? 12 : line==L"Base game" ? 13 : 14;
  MessageBoxW(nullptr,(L"Data\\textures\\winner.txt\n\n"+line).c_str(),
              L"MO2 development  |  Virtual file check",MB_OK | MB_ICONINFORMATION);
  return data ? 0 : 1;
}
