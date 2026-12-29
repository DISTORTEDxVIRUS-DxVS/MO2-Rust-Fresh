@echo off
setlocal
call "%~1" >nul || exit /b 1
set "PATH=%~dp2;%PATH%"
cd /d "%~dp0.."
if not exist n8r mkdir n8r
if not exist usvfs\udis86\libudis86\itab.c "%~2" usvfs\udis86\scripts\ud_itab.py usvfs\udis86\docs\x86\optable.xml usvfs\udis86\libudis86 || exit /b 1
"%~2" native8\projects.py n8r\sources.cmake || exit /b 1
cmake -GNinja -S native8 -B n8r -DCMAKE_BUILD_TYPE=Release -DCMAKE_MSVC_DEBUG_INFORMATION_FORMAT=Embedded -DCMAKE_TRY_COMPILE_CONFIGURATION=Release || exit /b 1
ninja -C n8r -j 10 || exit /b 1
exit /b %errorlevel%
