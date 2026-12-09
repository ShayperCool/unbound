# Android Standalone Build Architecture

Unbound builds standalone Android applications (`.apk` and `.aab`) directly from a Unity project's
sources (`Assets/`, `Packages/`, `ProjectSettings/`) without invoking the Unity Editor. This
document defines the build pipeline, crate split, managed execution strategy, binary size budget,
asset packing format, real `AndroidJNI` bridge, Unity Native Plugin ABI on Android, and
`Assets/Plugins/Android/` packaging rules.

## 1. CLI and Build Pipeline

```text
unbound build android \
  -p <project> \
  --out <path.apk|path.aab> \
  [--abi arm64-v8a|armeabi-v7a|x86_64] \
  [--release|--debug] \
  [--min-sdk 24] \
  [--target-sdk 35] \
  [--package-name com.company.product] \
  [--keystore <path> --keystore-pass <pass> --key-alias <alias> --key-pass <pass>] \
  [--export-gradle <dir>]
```

### Toolchain Auto-Discovery

The builder discovers the Android toolchain automatically without requiring manual environment setup:

| Component | Search Order |
|---|---|
| **Android SDK** | `$ANDROID_HOME`, `$ANDROID_SDK_ROOT`, `~/Library/Android/sdk` (macOS) / `~/Android/Sdk` (Linux), Unity Hub `PlaybackEngines/AndroidPlayer/SDK` |
| **Android NDK** | `$ANDROID_NDK_HOME`, `$ANDROID_NDK_ROOT`, `<sdk>/ndk/<highest>`, Unity Hub `PlaybackEngines/AndroidPlayer/NDK` |
| **Build-Tools** | Highest installed `<sdk>/build-tools/<version>` providing `aapt2`, `d8`, `zipalign`, `apksigner` |
| **Platform** | `<sdk>/platforms/android-<target-sdk>/android.jar` (or highest installed `>= min-sdk`) |
| **JDK** | `$JAVA_HOME`, Unity Hub `PlaybackEngines/AndroidPlayer/OpenJDK`, system `javac`/`java`/`keytool` |
| **Gradle / bundletool** | `$GRADLE_HOME`, Unity Hub `PlaybackEngines/AndroidPlayer/Tools/gradle` and `bundletool-all-*.jar`, `gradle` on `PATH` |

### End-to-End Stages

```text
Unity Project (Assets/, Packages/, ProjectSettings/)
  │
  ├── 1. Project & Settings Scan (unbound-project)
  │      PlayerSettings: package name, versionName/versionCode, minSdk/targetSdk,
  │      orientation, build scenes, preloaded assets, Android PluginImporter metadata
  │
  ├── 2. Managed Script Compilation (Unbound.Compiler, target=Android, player=true)
  │      Compiles game assemblies with UNITY_ANDROID, !UNITY_EDITOR;
  │      excludes Editor-only assemblies and Editor-only managed plugins
  │
  ├── 3. Reachable Asset & Shader Packing (host-side)
  │      Walks enabled build scenes + preloaded assets + Resources/
  │      Skips .meta, Editor/, and unreferenced assets
  │      Writes compact assets/unbound/manifest.json + packed scene/asset payloads
  │      (M2+: precompiled mobile SPIR-V/WGSL shaders + ASTC/ETC2 compressed textures)
  │
  ├── 4. Native Runtime Cross-Compile (Cargo -> lib/<abi>/libunbound.so)
  │      Builds crates/unbound-android with [profile.android-release]
  │      Linked with NDK <triple><min_sdk>-clang; optional PhysX/NvCloth feature gates
  │
  ├── 5. Android Plugin & Java/DEX Assembly
  │      Compiles com.unity3d.player.{UnityPlayer,UnityPlayerActivity} shim +
  │      project .java/.kt sources; extracts .aar (classes.jar, jni/<abi>/*.so,
  │      res/, assets/, AndroidManifest.xml); merges .jar -> classes.dex via d8
  │
  └── 6. Packaging, Alignment & Signing
         Fast offline path: aapt2 compile/link -> package lib/, assets/, classes.dex
                            -> zipalign -p 4 -> apksigner sign & verify
         Gradle export path (--export-gradle or custom mainTemplate.gradle):
                            generates standard Android Gradle project + invokes Gradle
```

## 2. Crate Split and Size Discipline

The desktop `unbound` binary bundles Editor-mode services (Roslyn script compilation, file watching,
`unbound-remote` WebRTC/NVENC streaming, runtime `shaderc`/`glslang`, FBX/EXR/BC7 asset importers,
lightmap baking, desktop `winit` X11/Wayland/AppKit backends). None of those belong in a shipped
Android player.

| Crate | Desktop `unbound` | Android `libunbound.so` | Notes |
|---|---|---|---|
| `unbound-android` | No | **Yes (`cdylib`)** | `android_main`, `winit` Android loop, `wgpu` Vulkan/GLES surface, JNI bridge, plugin loader, `AssetManager` pack reader |
| `unbound-plugin-api` | Yes | **Yes** | Shared `IUnityInterfaces`, `IUnityGraphics`, `IUnityLog`, `IUnityProfiler*`, `IUnityMemoryManager`, `IUnityEventQueue` ABI |
| `unbound-graphics`, `unbound-compat` | Yes | **Yes** | Release compatibility profiles and graphics conventions |
| `unbound-yaml`, `unbound-scene`, `unbound-jobs`, `unbound-world` | Yes | **Yes** | Lightweight pure-Rust core runtime crates |
| `unbound-remote` | Yes | **No** | `tokio`, `axum`, `str0m`, NVENC (desktop streaming only) |
| `unbound-shaders` | Yes | **No** | `shaderc`/`glslang` runs on build host; mobile loads precompiled shaders |
| `unbound-assets` importers | Yes | **No** | FBX (`ufbx`), EXR, TIFF, `intel_tex_2` BC7 run on build host |
| `unbound-project` / `unbound-gi` | Yes | **No** | Project discovery, downloader, lightmap bakers stay on host |
| `arboard`, `notify`, `x11rb` | Yes | **No** | Gated out on `target_os = "android"` |
| PhysX / NvCloth native libs | Always | **Opt-in feature** | Omitted when built scenes reference no physics/cloth components |

### Size-Optimized Cargo Profile

Workspace `Cargo.toml` defines `[profile.android-release]`:

```toml
[profile.android-release]
inherits = "release"
opt-level = "z"
lto = "thin"
codegen-units = 1
panic = "abort"
strip = true
debug = false
```

## 3. Managed Runtime Strategy and Size Budget

Android APKs must remain smaller than or comparable to Unity 6000.0's minimal IL2CPP `arm64-v8a`
APK (~16–22 MB compressed baseline).

### .NET 10 Android Execution Evaluation

1. **Production Target — NativeAOT / Trimmed .NET 10 Android (`android-arm64`)**:
   - Uses .NET 10 IL trimming (`PublishTrimmed=true`, `TrimMode=full`) + AOT compilation
     (`PublishAot=true` or Mono AOT via the .NET `android` workload) to emit a stripped native
     managed payload (`libunbound_managed.so`) with zero JIT compiler and zero unused BCL types.
   - Matches iOS App Store non-JIT requirements so Android and iOS share one managed pipeline.
   - Expected compressed contribution: **~6–10 MB** (trimmed runtime + BCL + `UnityEngine` + game).
2. **Fast Development Iteration Path — Precompiled Managed Assemblies (`assets/unbound/managed/*.dll`)**:
   - Host `Unbound.Compiler` compiles game scripts (`UNITY_ANDROID`, `!UNITY_EDITOR`) into compact
     IL `.dll` assemblies packaged under `assets/unbound/managed/`.
   - Works out of the box on machines without the .NET `android` workload installed (such as a stock
     .NET 10 SDK installation), enabling sub-second script-only rebuilds and hot deployment while
     the AOT runtime host (`libmonosgen` / CoreCLR Android runtime) is integrated in Milestone 2.

### Size Budget Table (`arm64-v8a` Minimal Scene APK)

| Component | Unity 6000.0 IL2CPP Baseline (compressed) | Unbound Target Budget (compressed) | Milestone 2 Measured (`arm64-v8a`, live CoreCLR) |
|---|---|---|---|
| Native engine (`libunity.so` / `libunbound.so`) | ~9–12 MB | 1.5–4.0 MB | **2.03 MB** compressed (4.17 MB stripped raw) |
| Managed runtime `.so` (`libcoreclr.so` + `libSystem.*.so`, `linux-bionic-arm64`, direct `coreclr_initialize` without `hostfxr`/`hostpolicy`) | Included in `libil2cpp.so` | 2.0–3.0 MB | **2.01 MB** compressed (4.47 MB raw) |
| Trimmed .NET 10 BCL + `UnityEngine.CoreModule` + `Unbound.AndroidHost` + facades | ~5–8 MB | 6.0–9.0 MB | **7.13 MB** compressed (2.35 MB trimmed BCL + 4.67 MB `UnityEngine`+`AndroidHost` + 0.11 MB facades) |
| Game assemblies (`Assembly-CSharp.dll`) + native test plugin | Included above | <0.2 MB | **5.6 KB** compressed (8.2 KB IL + 5.0 KB `libtestplugin.so`) |
| Optional PhysX / NvCloth | Included unless stripped | 0 MB (unused) / ~2.5 MB (opt-in) | **0 MB** (gated out when unused) |
| Java / DEX (`classes.dex`: `UnityPlayer`, `UnityPlayerActivity`, `ReflectionHelper`) | ~0.2–0.5 MB | <0.05 MB | **4.5 KB** compressed (8.3 KB raw) |
| Packed scenes & manifest | ~0.5–1.5 MB | ~0.2–1.0 MB | **2.1 KB** compressed (9.9 KB raw) |
| **Total Minimal APK** | **~16–22 MB** | **~10–16 MB (<= Unity)** | **11.23 MB** (11,779,438 bytes signed & zipaligned; **~5–11 MB smaller than Unity**) |

### Milestone 2 Wired vs Milestone 3 Remaining

- **Wired in M002**:
  - Embedded .NET 10 `linux-bionic-arm64` CoreCLR (`libcoreclr.so` + trimmed BCL via ILLink) hosted directly in `libunbound.so` via `coreclr_initialize` / `coreclr_execute_assembly` + `[UnmanagedCallersOnly]` lifecycle callbacks.
  - Full `UnityEngine.CoreModule` + `Assembly-CSharp.dll` `MonoBehaviour` lifecycle (`Awake`, `Start`, `Update`, `LateUpdate`, `OnDestroy`) with `Debug.Log*` routed to Android `logcat`.
  - End-to-end `AndroidJNI` / `AndroidJavaClass` / `AndroidJavaObject` / `AndroidJavaProxy` / `AndroidApplication` P/Invoke bridge backed by `libunbound.so`'s live `JavaVM*` + `com.unity3d.player.{UnityPlayer,UnityPlayerActivity,ReflectionHelper}`.
  - Native `.so` plugin loading (`Assets/Plugins/Android/libs/arm64-v8a/*.so`), `UnityPluginLoad(IUnityInterfaces*)`, `IUnityGraphics` (`RENDERER_VULKAN` / `RENDERER_OPENGLES30`), `IUnityGraphicsVulkan`, device event callbacks, and `GL.IssuePluginEvent`.
  - Real `.unity` scene loading (`unbound-yaml` + `unbound-scene`), `Transform` / `Camera` / `MeshFilter` / `MeshRenderer` 3D lit rendering over `wgpu` Vulkan/GLES with depth buffering and GPU mesh caching.
- **Remaining for M003**:
  - Host-side precompiled mobile SPIR-V/WGSL shader packs (`unbound-shaders`) + ASTC/ETC2 texture transcoding + custom material/texture/sprite/UI/Canvas/TextMeshPro rendering via full `FrameBuilder` command stream on `wgpu`.
  - Android touch/input forwarding into `UnityEngine.Input` / Input System, Android audio backend (Oboe/AAudio), and opt-in PhysX/NvCloth NDK cross-build when scenes reference physics/cloth.
  - Multi-scene loading, `Resources` / `AssetBundle` APK streaming, and `UnityEngine.CoreModule` trimming (`TrimMode=full`) to push minimal APK size even lower.

## 4. Asset, Shader, and Texture Packing

The host builder (`unbound build android`) packs only runtime-needed data into `assets/unbound/`:

- **`assets/unbound/manifest.json`**: project identity, package name, version, orientation,
  enabled build scenes, initial camera clear color and graphics API preference, managed assembly
  list, native plugin list, and asset table.
- **`assets/unbound/scenes/<index>.unity`** (M1) -> binary `.ubpak` (M2): only enabled scenes from
  `EditorBuildSettings.asset` and assets reachable via GUID references, `preloadedAssets`, and
  `Resources/`. Zero `.meta` files, zero `Editor/` folders, zero unreferenced assets.
- **Shaders (M2)**: compiled on the host via `unbound-shaders` with `SHADER_API_MOBILE` and
  `SHADER_API_VULKAN` / `SHADER_API_GLES3` into a deduplicated binary shader pack so `libunbound.so`
  never embeds `shaderc`.
- **Textures (M2)**: transcoded on the host to mobile GPU block formats (`ASTC_6x6` / `ASTC_4x4`
  default on `arm64-v8a`, `ETC2` fallback), honoring Android platform overrides in `.meta`.

## 5. Real `AndroidJNI` and `UnityPlayerActivity` Bridge

Third-party Android SDKs (analytics, ads, billing, sign-in, native Android plugins) expect both:
1. Managed `UnityEngine.AndroidJNI`, `AndroidJavaObject`, `AndroidJavaClass`, `AndroidJavaProxy`.
2. Java `com.unity3d.player.UnityPlayer.currentActivity` and `UnityPlayer.UnitySendMessage(...)`.

### Java Compatibility Shim (`classes.dex`)

`unbound build android` compiles and embeds:
- `com.unity3d.player.UnityPlayer`:
  - `public static volatile Activity currentActivity`
  - `public static void UnitySendMessage(String gameObject, String method, String message)` ->
    forwards to `nativeSendMessage` in `libunbound.so`.
- `com.unity3d.player.UnityPlayerActivity extends android.app.NativeActivity`:
  - Loads `System.loadLibrary("unbound")` (if not already loaded by `NativeActivity`).
  - Sets `UnityPlayer.currentActivity = this` in `onCreate` and clears it in `onDestroy`.
  - Passes `(Activity, ClassLoader)` into native `nativeSetActivity` so native/managed threads can
    resolve application and plugin classes reliably.

### Native JNI Bridge (`crates/unbound-android/src/jni_bridge.rs`)

- Captures `JavaVM*` in `JNI_OnLoad` and in `android_main` (`app.vm_as_ptr()`), plus global
  references to `currentActivity` and its `ClassLoader`.
- Exposes C-ABI entry points (`unbound_jni_get_java_vm`, `unbound_jni_attach_current_thread`,
  `unbound_jni_detach_current_thread`, `unbound_jni_find_class`, `unbound_jni_get_method_id`,
  `unbound_jni_get_static_method_id`, `unbound_jni_get_field_id`,
  `unbound_jni_get_static_field_id`, `unbound_jni_new_global_ref`, `unbound_jni_delete_global_ref`,
  `unbound_jni_new_local_ref`, `unbound_jni_delete_local_ref`, `unbound_jni_new_string_utf`,
  `unbound_jni_get_string_utf_chars`, `unbound_jni_exception_occurred`,
  `unbound_jni_exception_clear`, `unbound_jni_call_static_object_method`,
  `unbound_jni_call_object_method`, `unbound_jni_call_void_method`,
  `unbound_jni_get_current_activity`, etc.).
- Because `managed/UnityEngine/Platform/Android/AndroidJava.cs` already implements
  `AndroidJavaObject`, `AndroidJavaClass`, `AndroidJavaProxy`, and `AndroidJNIHelper` on top of
  `UnityEngine.AndroidJNI`, forwarding `AndroidJNI` to `unbound_jni_*` on Android activates the
  entire managed JNI wrapper stack with zero duplication.
- Class resolution falls back from `JNIEnv::FindClass` to `ClassLoader.loadClass` using the cached
  Activity `ClassLoader` global ref so worker threads can find app and plugin classes.

## 6. Unity Native Plugin ABI on Android

`crates/unbound-plugin-api` (shared verbatim with `unbound-runtime` and `unbound-app`) provides
Unity's binary-compatible C plugin interfaces:
- `IUnityInterfaces` (`GetInterface`, `RegisterInterface`, `GetInterfaceSplit`,
  `RegisterInterfaceSplit`)
- `IUnityGraphics` (`GetRenderer` returning `kUnityGfxRendererVulkan = 21` or
  `kUnityGfxRendererOpenGLES30 = 11`, `RegisterDeviceEventCallback`, `UnregisterDeviceEventCallback`,
  `ReserveEventIDRange`)
- `IUnityGraphicsVulkan` / `IUnityGraphicsVulkanV2` backed by `wgpu`'s active `wgpu::hal::api::Vulkan`
  instance, physical device, logical device, queue, and queue family index
- `IUnityLog` (routed to Android logcat + managed log sink), `IUnityProfiler` / `IUnityProfilerV2`,
  `IUnityMemoryManager`, `IUnityEventQueue`

On startup, `crates/unbound-android/src/plugins.rs`:
1. Registers `IUnityGraphics` and (when running on Vulkan) `IUnityGraphicsVulkan` /
   `IUnityGraphicsVulkanV2`.
2. Loads Android native plugins listed in `assets/unbound/manifest.json` (packaged in `lib/<abi>/`)
   via `dlopen(..., RTLD_NOW | RTLD_LOCAL)`.
3. Resolves and calls `UnityPluginLoad(IUnityInterfaces*)`, then dispatches
   `kUnityGfxDeviceEventInitialize` to registered device callbacks.
4. On shutdown, dispatches `kUnityGfxDeviceEventShutdown` and calls `UnityPluginUnload()`.
5. Dispatches `GL.IssuePluginEvent` / `CommandBuffer.IssuePluginEvent` rendering callbacks in
   render-stream order.

## 7. `Assets/Plugins/Android/` Packaging and Gradle Merging

The builder scans `Assets/Plugins/Android/` and all project/package plugin assets whose
`PluginImporter` `.meta` enables `Android` (`Plugin::compatible_with("Android")`):

| Input in `Assets/Plugins/Android/` | Direct APK Pipeline | Gradle Export Pipeline (`--export-gradle`) |
|---|---|---|
| `libs/<abi>/*.so` or `<abi>/*.so` | Copied to `lib/<abi>/` matching target ABI(s) | Copied to `src/main/jniLibs/<abi>/` |
| `*.jar` | Passed to `d8` -> merged into `classes.dex` | Copied to `libs/` (`implementation fileTree`) |
| `*.aar` | Extracted: `classes.jar` + `libs/*.jar` -> `d8`; `jni/<abi>/*.so` -> `lib/<abi>/`; `res/` -> `aapt2`; `assets/` -> APK `assets/`; permissions/components from `AndroidManifest.xml` merged | Copied to `libs/` (full AGP AAR resolution) |
| `*.java` / `*.kt` | `.java` compiled via `javac` against `android.jar` + `UnityPlayer` shim -> `d8` | Copied to `src/main/java/` |
| `AndroidManifest.xml` | Merged with generated launcher manifest (permissions, `<meta-data>`, activities/services/receivers) | Copied/merged into `src/main/AndroidManifest.xml` |
| `mainTemplate.gradle` / `gradleTemplate.properties` / `proguard-user.txt` | Preserved and validated; triggers Gradle export when Maven dependencies are declared | Applied directly to generated `build.gradle`, `gradle.properties`, `proguard-user.txt` |
