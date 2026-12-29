# Building MO2 Rust Fresh

This repository contains the Rust crate, C++ bridge, MO2 and USVFS patches, Windows launcher, native build files and tests. Source files use explicit paths in Cargo.toml. The original host, native library and plugin projects retain their own licenses. See [Mod Organizer](https://github.com/ModOrganizer2/modorganizer) and [USVFS](https://github.com/ModOrganizer2/usvfs).

## Test the standalone Rust crate

Use a Windows x64 MSVC developer shell with stable Rust (tested with 1.101.0), Clippy and Python 3.12. The crate has no external Cargo dependencies.

~~~powershell
cargo test --locked --offline
cargo clippy --all-targets --locked --offline -- -D warnings
cargo build --release --locked --offline
python archive_cases.py target/release/mo2-index.exe
~~~

The layout test creates disposable roots. The command-line index accepts an explicit instance directory, profile and game Data directory. Run mo2-index.exe --help for options. MO2 uses the v7 layout entry point to supply resolved paths directly.

## Build the desktop program

1. Use a new writable checkout with a short path. Install Visual Studio C++ and the Windows SDK, Qt 6.7.1 msvc2019_64, CMake 4, Ninja, Git and PowerShell 7. Open an x64 MSVC developer shell and run pwsh there. Ensure cl, dumpbin, lib, cmake and ninja are on PATH.
2. Populate deps with dedicated checkouts of the URLs at the commits in revisions.tsv. The first column is relative to deps. Initialize the listed USVFS submodules in their indicated locations. The TTW and Gamebryo source checkouts are optional since this edition uses standard game plugins. Use a disposable dependency tree because the build applies usvfs.patch there.
3. Put Boost 1.85.0 sources in deps/boostsrc/boost_1_85_0 and the Qt SDK in deps/qt/6.7.1/msvc2019_64. Include Widgets, Concurrent, Network, WebEngineWidgets, WebSockets, Test, QuickWidgets, SVG, WebChannel and Positioning.
4. Supply a clean, extracted MO2 2.5.2 Windows distribution for import libraries, standard plugins and runtime dependencies. Keep this separate from existing installations. Choose a destination that does not exist.

~~~powershell
./Build.ps1 -Runtime ../stock-mo2 -Destination ../fresh-desktop
~~~

Rebuild in a fresh dependency tree or move the generated deps/desktop directory aside yourself. The launcher opens the sibling ModOrganizer.exe with --pick. The test-only sandbox target stays out of the program folder. No profile migration or custom game executable is required.

## Verification scope

The Windows development machine built the host, Rust DLL and launcher with the local SDK and a matching custom USVFS library. The upstream patches were checked against the pinned sources. The standalone repository's Rust tests and archive fixtures were rerun separately. The convenience script has not been tested end-to-end on a second machine.

