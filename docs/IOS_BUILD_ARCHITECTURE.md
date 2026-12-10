# iOS Standalone Build Architecture

Unbound builds standalone iOS applications (`.xcodeproj`, `.app`, and `.ipa`) directly from a
Unity project's sources (`Assets/`, `Packages/`, `ProjectSettings/`) without invoking the Unity
Editor. This document defines the `unbound build ios` CLI pipeline, the `libunbound_ios.a` static
library crate split, the Metal `wgpu` surface and `UnityAppController` host, `__Internal` native
plugin and `IUnityGraphicsMetal*` interop, EDM4U `<iosPods>` / CocoaPods integration,
`GoogleService-Info.plist` and `Info.plist` merging, Xcode post-build callbacks, the App Store
non-JIT managed AOT strategy, and the binary size budget versus Unity iOS IL2CPP builds.

## 1. CLI and Build Pipeline

```text
unbound build ios \
  -p <project> \
  --out <dir> \
  [--simulator|--device] \
  [--ipa] \
  [--release|--debug] \
  [--bundle-id com.company.product] \
  [--deployment-target 15.0] \
  [--team-id <APPLE_TEAM_ID>] \
  [--skip-scripts] \
  [--no-xcodebuild] \
  [--pod-install] \
  [--run-build-callbacks|--no-build-callbacks]
```

### Toolchain Auto-Discovery (macOS Host)

| Component | Discovery |
|---|---|
| **Xcode & `xcodebuild`** | Active developer directory (`xcodebuild -version`, `xcrun`) |
| **iOS Device SDK** | `xcrun --sdk iphoneos --show-sdk-path` (`aarch64-apple-ios`) |
| **iOS Simulator SDK** | `xcrun --sdk iphonesimulator --show-sdk-path` (`aarch64-apple-ios-sim`) |
| **Simulator Runtime** | `xcrun simctl list devices available` / `xcrun simctl list runtimes` |
| **CocoaPods** | `pod` on `PATH` (optional unless `--pod-install` is requested) |
| **Rust Targets** | `aarch64-apple-ios` (device), `aarch64-apple-ios-sim` (Apple Silicon Simulator) |

### End-to-End Stages

```text
Unity Project (Assets/, Packages/, ProjectSettings/)
  │
  ├── 1. Project & Settings Scan (unbound-project)
  │      PlayerSettings (iPhone/iOS): bundleIdentifier, bundleVersion, buildNumber,
  │      minimum iOS version, orientations, build scenes, preloaded assets,
  │      PluginImporter iOS metadata, GoogleService-Info.plist, EDM4U *Dependencies.xml
  │
  ├── 2. Editor Build Callbacks — Preprocess
  │      IPreprocessBuildWithReport / IPreprocessBuild (BuildTarget.iOS)
  │
  ├── 3. Managed Script Compilation (Unbound.Compiler, target=iOS, player=true)
  │      Compiles game assemblies with UNITY_IOS, UNITY_IPHONE, !UNITY_EDITOR;
  │      excludes Editor-only assemblies and non-iOS managed plugins
  │
  ├── 4. Reachable Asset Packing (host-side)
  │      Walks enabled build scenes + preloaded assets + Resources/
  │      Writes Data/unbound/manifest.json + packed scenes + managed assemblies
  │      (M2+: precompiled MSL/WGSL shader pack + ASTC textures)
  │
  ├── 5. Native Runtime Cross-Compile (Cargo -> Libraries/libunbound_ios.a)
  │      Builds crates/unbound-ios as staticlib with [profile.ios-release]
  │      Targets aarch64-apple-ios (--device) or aarch64-apple-ios-sim (--simulator)
  │
  ├── 6. Xcode Project & CocoaPods Generation
  │      Generates Unity-iPhone.xcodeproj/project.pbxproj, Classes/UnityAppController.h/.mm,
  │      Classes/main.mm, Classes/PluginBase/Unity/*.h, Info.plist (merged),
  │      LaunchScreen.storyboard, GoogleService-Info.plist resource, and Podfile (<iosPods>)
  │      Integrates Assets/Plugins/iOS/ respecting PluginImporter flags
  │
  ├── 7. Editor Build Callbacks — Postprocess
  │      IPostprocessBuildWithReport / IPostprocessBuild / [PostProcessBuild]
  │      Receives the Xcode project directory so UnityEditor.iOS.Xcode.PBXProject and
  │      PlistDocument post-processors patch project.pbxproj and Info.plist before xcodebuild
  │
  └── 8. Native Compile, Link & Packaging
         Optional `pod install` -> `xcodebuild` (-sdk iphonesimulator|iphoneos, -dead_strip)
         -> runnable `.app` bundle (and `Payload/<App>.app` `.ipa` archive when `--ipa` is set)
```

## 2. Crate Split and Binary Size Discipline

Desktop Editor services (Roslyn compiler host, file watcher, `unbound-remote` streaming,
`shaderc`/`glslang`, FBX/EXR/BC7 importers, lightmap baking, desktop `winit` backends) never link
into `libunbound_ios.a`.

| Crate | Desktop `unbound` | iOS `libunbound_ios.a` | Notes |
|---|---|---|---|
| `unbound-ios` | No | **Yes (`staticlib`)** | Metal `wgpu` surface on `CAMetalLayer`, `IUnityGraphicsMetal*`, `UnityRegisterRenderingPluginV5`, `UnitySendMessage` queue, lifecycle hooks |
| `unbound-plugin-api` | Yes | **Yes** | Shared `IUnityInterfaces`, `IUnityGraphics`, `IUnityGraphicsMetal{,V1,V2}`, `IUnityLog`, `IUnityProfiler*`, `IUnityMemoryManager`, `IUnityEventQueue` |
| `unbound-compat`, `unbound-graphics`, `unbound-yaml` | Yes | **Yes** | Lightweight release profile, graphics conventions, scene/manifest support |
| `unbound-remote`, `unbound-shaders`, `unbound-assets`, `unbound-project`, `unbound-gi`, `winit` | Yes | **No** | Stay on build host; `UnityAppController` owns `UIWindow`/`UIView`/`CADisplayLink` directly |
| PhysX / NvCloth native libs | Always | **Opt-in feature** | Omitted when built scenes reference no physics/cloth components |

### Size-Optimized Cargo & Linker Settings

Workspace `Cargo.toml` defines `[profile.ios-release]`:

```toml
[profile.ios-release]
inherits = "release"
opt-level = "z"
lto = true
codegen-units = 1
panic = "abort"
strip = true
debug = false
```

The generated Xcode project enables dead-code stripping (`DEAD_CODE_STRIPPING = YES`, `-dead_strip`),
`ENABLE_BITCODE = NO`, and `STRIP_STYLE = non-global` in Release so unreferenced static code is
eliminated while retaining `__Internal` and `Unity*` C ABI entry points needed by SDKs.

## 3. `UnityAppController`, Metal Surface, and Commercial SDK ABI

iOS commercial SDKs (Firebase, AppLovin MAX, AppsFlyer, Google Mobile Ads, Facebook, StoreKit,
AppTrackingTransparency, WebView plugins) link statically into the app executable and expect
standard Unity iOS C ABI entry points and `UIApplicationDelegate` hooks:

- **`UnityAppController` (`Classes/UnityAppController.h/.mm`)**:
  - Concrete `UIApplicationDelegate` owning `window`, `rootViewController`, and `unityView` (a
    `CAMetalLayer`-backed `UIView` driven by `CADisplayLink`).
  - Supports `IMPL_APP_CONTROLLER_SUBCLASS(SubClass)` so SDKs that subclass `UnityAppController`
    install cleanly as the app delegate class.
  - Exposes `UnityGetAppDelegate()`, `UnityGetMainWindow()`, `UnityGetGLViewController()`, and
    `UnityGetGLView()`.
  - Forwards `application:didFinishLaunchingWithOptions:`, `applicationDidBecomeActive:`,
    `applicationWillResignActive:`, `applicationDidEnterBackground:`,
    `applicationWillEnterForeground:`, `applicationWillTerminate:`, `application:openURL:options:`,
    and `application:continueUserActivity:restorationHandler:` (Universal Links) into
    `unbound_ios_lifecycle_event(...)` and standard `NSNotificationCenter` notifications.
- **`UnitySendMessage(const char* obj, const char* method, const char* msg)`**:
  - Exported with C linkage and backed by a thread-safe Rust queue (`unbound_ios_unity_send_message`)
    drained on the main engine loop tick, safe to call from any SDK background thread.
- **`__Internal` Static Plugin Linking (`Assets/Plugins/iOS/`)**:
  - Supports `.a`, `.framework`, `.xcframework`, `.m`, `.mm`, `.c`, `.cpp`, `.cc`, `.swift`, `.h`,
    `.bundle`, and `.dylib`.
  - Honors `.meta` `PluginImporter` iOS flags: `SDK` (`DeviceSDK` / `SimulatorSDK` / `AnySDK`),
    `CPU`, `AddToEmbeddedBinaries` (adds dynamic frameworks/dylibs to the `Embed Frameworks` phase),
    `CompileFlags` (per-file `COMPILER_FLAGS`), and `FrameworkDependencies` (links Apple system
    frameworks such as `StoreKit`, `AdSupport`, `AppTrackingTransparency`, `WebKit`).
- **`UnityRegisterRenderingPluginV5` and `IUnityGraphicsMetal{,V1,V2}`**:
  - Because iOS apps link native plugins statically, iOS rendering plugins register via
    `UnityRegisterRenderingPluginV5(load, unload)` (or legacy `UnityRegisterRenderingPlugin`).
  - `crates/unbound-plugin-api::metal` defines the shared `IUnityGraphicsMetal` /
    `IUnityGraphicsMetalV1` / `IUnityGraphicsMetalV2` C vtables used by both macOS desktop and iOS.
  - `crates/unbound-ios` wraps the `CAMetalLayer` via `wgpu::SurfaceTargetUnsafe::CoreAnimationLayer`
    and exposes the active `wgpu-hal` Metal `MTLDevice`, `MTLCommandQueue`, `MTLCommandBuffer`,
    `MTLRenderCommandEncoder`, `MTLRenderPassDescriptor`, and screen/registered `MTLTexture`s.
  - Plugins registered either before Metal init (e.g. Objective-C `+load` / C++ static constructors)
    or after Metal init receive `load(IUnityInterfaces*)` and `kUnityGfxDeviceEventInitialize`.

## 4. EDM4U `<iosPods>`, `GoogleService-Info.plist`, and `Info.plist`

- **EDM4U `<iosPods>` -> `Podfile`**:
  - Scans `Assets/` and `Packages/` for `*Dependencies.xml` and parses `<iosPods>` blocks:
    `<sources><source>`, `<iosPod name="..." version="..." bitcodeEnabled="..." minTargetSdk="..." addToAllTargets="..." path="..." modular_headers="...">`,
    and nested `<subspecs><subspec>`.
  - Deduplicates pods by name, merges sources and highest deployment target, and generates a
    CocoaPods `Podfile` targeting `Unity-iPhone` with `use_frameworks! :linkage => :static`.
- **`GoogleService-Info.plist`**:
  - Automatically discovered under `Assets/` and copied into the Xcode app bundle resources so
    Firebase iOS initializes without manual Xcode edits.
- **`Info.plist` Merging**:
  - Generates the base `Info.plist` from `PlayerSettings` (bundle ID, versions, deployment target,
    launch storyboard, orientations, Metal/arm64 device capabilities) and merges project-supplied
    `Assets/Plugins/iOS/Info.plist` keys (`GADApplicationIdentifier`, `SKAdNetworkItems`,
    `NSUserTrackingUsageDescription`, `CFBundleURLTypes`, `LSApplicationQueriesSchemes`,
    `NSAppTransportSecurity`, and custom keys).
- **Xcode Post-Build Callbacks**:
  - Invokes `IPreprocessBuildWithReport` / `IPreprocessBuild` and `IPostprocessBuildWithReport` /
    `IPostprocessBuild` / `[PostProcessBuild]` with `BuildTarget.iOS`, passing the Xcode project
    directory so commercial SDK scripts using `UnityEditor.iOS.Xcode.PBXProject` and
    `PlistDocument` (supplied via Unity's `UnityEditor.iOS.Extensions.Xcode.dll`) can modify
    `Unity-iPhone.xcodeproj/project.pbxproj` and `Info.plist` before `xcodebuild` compiles.

## 5. Managed AOT Strategy for iOS (Non-JIT App Store Compliance)

Apple's iOS App Store strictly forbids executable JIT memory (`MAP_JIT` / dynamic code generation).
Unbound's iOS managed pipeline targets full AOT compilation:

1. **Production Path (Implemented in M006) — .NET 10 NativeAOT (`ios-arm64` / `iossimulator-arm64`)**:
   - `managed/Unbound.IosHost/` compiles game assemblies (`TrimmerRootAssembly`) + trimmed
     `UnityEngine` (`PublishTrimmed=true`, `TrimMode=full`, `PublishAot=true`,
     `InvariantGlobalization=true`, `OptimizationPreference=Size`, `StackTraceSupport=false` in
     Release) into `Libraries/libunbound_managed.a` (dead-strippable) plus the tiny 6.8 KiB
     `Libraries/libunbound_managed_bootstrap.a` (`libbootstrapperdll.o`, force-loaded so its
     `__mod_init_func` initializer registers the NativeAOT runtime).
   - Resolves `[DllImport("__Internal")]` via `<DirectPInvoke Include="__Internal" />` directly
     against static Objective-C/C++/Rust entry points in the final executable image with zero JIT and
     zero dynamic lookup overhead.
   - Measured compressed contribution (`aarch64-apple-ios`): **~5.55 MiB** in `.ipa` (~11.8 MiB
     uncompressed Mach-O delta on top of `libunbound_ios.a`).
2. **Host-Compiled IL Assemblies (`Data/unbound/managed/*.dll`)**:
   - Host `Unbound.Compiler` compiles game scripts with `UNITY_IOS`, `UNITY_IPHONE`, `!UNITY_EDITOR`
     and feeds them directly into `Unbound.IosHost` for NativeAOT compilation alongside packed
     scene descriptors (`Data/unbound/scenes/*.scene.json`).

## 6. Size Budget vs. Unity 6000.0 iOS IL2CPP Baseline

| Component | Unity 6000.0 IL2CPP iOS Baseline (compressed `.ipa`) | Unbound Target Budget (compressed `.ipa`) | M006 Measured (`aarch64-apple-ios` with Zero-JIT NativeAOT) |
|---|---|---|---|
| Native engine (`libiPhone-lib.a` / `libunbound_ios.a` linked) | ~10–14 MB | 1.5–4.0 MB | **1.52 MiB** compressed in `.ipa` (**4.87 MiB** bare dead-stripped Mach-O) |
| Managed AOT runtime + `UnityEngine` + game (`libil2cpp` / .NET 10 NativeAOT) | ~6–9 MB | 6.0–9.0 MB | **~5.55 MiB** compressed delta in `.ipa` (**~11.78 MiB** stripped Mach-O delta; 98.9 MiB pre-link archive before Xcode `-dead_strip` & `strip -x`) |
| Optional PhysX / NvCloth | Included unless stripped | 0 MB (unused) / ~2.5 MB (opt-in) | **0 MB** (gated out when unused) |
| Packed scenes, descriptors & assets | ~0.5–1.5 MB | ~0.2–1.0 MB | **~4.6 KiB** compressed (`manifest.json`, `scenes/0.scene.json`, `scenes/0.unity`, `GoogleService-Info.plist`) |
| **Total Minimal `.ipa`** | **~18–25 MB** | **~10–16 MB (<= Unity)** | **7.07 MiB** compressed `.ipa` (**16.65 MiB** stripped Mach-O `.app` — **2.5×–3.5× smaller than Unity IL2CPP**) |
