# MO2 Rust Fresh

A clean-start Windows x64 edition of Mod Organizer 2.5.2 with a Rust index and incremental native VFS. The desktop interface and instance manager are MO2's C++/Qt implementation. This is an unofficial development build.

## First launch

1. Extract the whole program into a writable folder outside any existing MO2 installation. Open **ModOrganizer.exe**. The wizard starts with no imported instances or profiles.
2. Choose **Portable** to keep an instance beside the program, or **Global** to create a named instance in `%LOCALAPPDATA%\MO2RustFresh\Instances`. You can keep one portable and several named instances. The selected instance is remembered in MO2RustFresh.ini next to the program.
3. Select your game and its installation directory. Use a new base folder and new profile, mods and overwrite folders. Leave the profile-specific save and INI options selected for separate saves and settings. MO2 may initialize the profile from game INIs. Pointing advanced settings at existing folders would share their data.
4. Start with the new Default profile and install the mods you want. An empty profile does not include TTW or another mod list. You can choose a game installation directly. No full game copy is required.

Use **ManageInstances.exe** while MO2 is closed, the instance manager in the program, or `ModOrganizer.exe --pick`. Use `ModOrganizer.exe -i "Name"` to open a specific named instance. Close other MO2 sessions before launching a game.

## Index and compatibility

**Ctrl+Shift+I** opens the Rust index for the active instance and profile. The cache is stored under cache/RustIndex in that instance's data directory. The index reads saved lists. Its archive coverage depends on the game's format and available lists. If it cannot index archives the panel labels its loose-file fallback. Use MO2's native conflict views for game-specific rules.

The local program includes 28 native plugins, the Python plugin runtime and basic games. It excludes personal plugin state, third-party modding tools, installed mods, credentials and saves. System NXM association is left alone. Update checking defaults to off. This edition uses the game path you select and is not a sandbox for games, plugins or external tools.

## Verification

21 Rust tests, Clippy and six archive tests passed. An offscreen QA build exercised the setup wizard, portable and named instances, custom paths, reopening, switching and indexing with a synthetic game. The real game list included New Vegas and Tale of Two Wastelands. The distributed executable excludes the test harness and sandbox plugin. Real-game launches and every plugin combination were not tested in this edition.

## Building from source

[Build instructions](BUILD.md) cover the dependency revisions, upstream patches, native targets and Rust tests. The repository contains source only. Supply the matching MO2 2.5.2 runtime and plugins separately.

