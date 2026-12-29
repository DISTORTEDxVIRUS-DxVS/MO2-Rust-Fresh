#Requires -Version 7.0
[CmdletBinding()]
param([Parameter(Mandatory)][string]$Runtime,[Parameter(Mandatory)][string]$Destination,[string]$Python='python.exe')
$ErrorActionPreference='Stop'
$root=$PSScriptRoot
$work=Join-Path $root deps
$Runtime=(Resolve-Path -LiteralPath $Runtime).Path
$Destination=[IO.Path]::GetFullPath($Destination)
$Python=(Get-Command $Python).Source
if(Test-Path -LiteralPath $Destination){throw 'Choose a new destination.'}
if($Destination.StartsWith($Runtime+'\',[StringComparison]::OrdinalIgnoreCase)){throw 'Choose a separate folder.'}
function Invoke-BuildStep {
  param([string]$Tool)
  $Arguments=$args
  & $Tool @Arguments
  if($LASTEXITCODE){throw "$Tool returned $LASTEXITCODE"}
}
Push-Location $root
try {
  foreach($dep in 'mo2/src','usvfs/include','boostsrc/boost_1_85_0','qt/6.7.1/msvc2019_64'){
    if(!(Test-Path -LiteralPath "$work/$dep")){throw "Missing deps/$dep. See BUILD.md."}
  }
  foreach($name in 'uibase.dll','usvfs_x64.dll','dlls/archive.dll','dlls/libbsarch.dll'){
    if(!(Test-Path -LiteralPath "$Runtime/$name")){throw "Missing runtime file $name"}
  }
  Invoke-BuildStep cargo test --locked --offline
  Invoke-BuildStep cargo clippy --all-targets --locked --offline '--' -D warnings
  Invoke-BuildStep cargo build --release --locked --offline
  $target=if($env:CARGO_TARGET_DIR){(Resolve-Path $env:CARGO_TARGET_DIR).Path}else{"$root/target"}
  Invoke-BuildStep $Python "$root/archive_cases.py" "$target/release/mo2-index.exe"
  $b="$work/desktop"
  if(Test-Path "$b/host/src"){throw 'Use a fresh build directory. See BUILD.md.'}
  New-Item -ItemType Directory -Force -Path "$b/host","$b/sdk/bin","$b/sdk/bridge","$b/native","$work/native8"|Out-Null
  Copy-Item -LiteralPath "$work/mo2/src" -Destination "$b/host/src" -Recurse
  Invoke-BuildStep git apply --directory=deps/desktop/host --ignore-space-change "$root/mo2.patch"
  Copy-Item -LiteralPath "$root/Host.cmake" -Destination "$b/host/CMakeLists.txt"
  Copy-Item -LiteralPath "$root/game.cpp","$root/readwinner.cpp" -Destination "$b/host"
  Copy-Item "$root/*.hpp" -Destination "$b/sdk/bridge"
  Copy-Item -LiteralPath "$target/release/mo2_scan.dll.lib" -Destination "$b/sdk/bin"
  Copy-Item -LiteralPath "$root/Native.cmake" -Destination "$work/native8/CMakeLists.txt"
  Copy-Item -LiteralPath "$root/projects.py","$root/build.cmd" -Destination "$work/native8"
  # Patch only the dedicated dependency checkout. Reuse an already patched tree.
  & git -C "$work/usvfs" apply --reverse --check --ignore-space-change "$root/usvfs.patch" 2>$null
  if($LASTEXITCODE){ Invoke-BuildStep git -C "$work/usvfs" apply --ignore-space-change "$root/usvfs.patch" }
  Push-Location "$b/native"
  try {
    Invoke-BuildStep $Python "$root/imports.py" $Runtime
    Invoke-BuildStep cmake -G Ninja -S ../host -B . "-DR:PATH=$b/sdk" -DCMAKE_BUILD_TYPE=Release -DCMAKE_MSVC_DEBUG_INFORMATION_FORMAT=Embedded
    Invoke-BuildStep ninja -j 8 ModOrganizer
  } finally {Pop-Location}
  if(!$env:VCINSTALLDIR){throw 'Use a Visual Studio x64 developer shell.'}
  Invoke-BuildStep "$work/native8/build.cmd" "$env:VCINSTALLDIR\Auxiliary\Build\vcvars64.bat" $Python
  $files=@('helper.exe','libcrypto-3-x64.dll','libssl-3-x64.dll','QtWebEngineProcess.exe','uibase.dll','usvfs_proxy_x64.exe','usvfs_proxy_x86.exe','usvfs_x86.dll')
  $dirs=@('dlls','licenses','loot','platforms','qml','resources','styles','stylesheets','translations','tutorials')
  New-Item -ItemType Directory -Path "$Destination/plugins"|Out-Null
  foreach($item in $files+$dirs){Copy-Item -LiteralPath "$Runtime/$item" -Destination $Destination -Recurse}
  foreach($plugin in 'bsa_extractor bsa_packer check_fnis diagnose_basic game_enderal game_enderalse game_fallout3 game_fallout4 game_fallout4vr game_falloutNV game_morrowind game_nehrim game_oblivion game_skyrim game_skyrimse game_skyrimvr game_starfield game_ttw inibakery inieditor installer_bain installer_bundle installer_fomod_csharp installer_fomod installer_manual installer_quick preview_base preview_bsa'.Split(' ')){
    Copy-Item -LiteralPath "$Runtime/plugins/$plugin.dll" -Destination "$Destination/plugins"
  }
  foreach($folder in 'plugin_python','basic_games'){
    if(Test-Path "$Runtime/plugins/$folder"){Copy-Item -LiteralPath "$Runtime/plugins/$folder" -Destination "$Destination/plugins" -Recurse -Exclude '__pycache__','*.pyc'}
  }
  Copy-Item -LiteralPath "$b/native/ModOrganizer.exe","$target/release/mo2_scan.dll","$target/release/ManageInstances.exe","$work/n8r/usvfs_x64.dll","$root/LICENSE","$root/README.md" -Destination $Destination
  "Ready in $Destination"
}finally{Pop-Location}

