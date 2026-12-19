//! Minecraft preparation and launch (phase 2).
//!
//! - `meta`:   reads https://cdn.playplomo.com/meta/v1/ (Minecraft 1.20.1/1.21.1, Forge 47.4.16,
//!   NeoForge 21.1.268, LWJGL, Java runtimes) and checks every file against its parent index.
//! - `java`:   downloads the runtime the manifest asks for (17 or 21) for windows-x64,
//!   macos-aarch64 or macos-x64 into `runtime/`.
//! - `assets`: libraries, LWJGL natives and assets.
//! - `launch`: JVM arguments (classpath, NeoForge module path, memory, `-XstartOnFirstThread` on macOS)
//!   and the game process with its log.
