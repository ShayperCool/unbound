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

1. **Production Target (M006) — .NET 10 NativeAOT / Mono AOT (`ios-arm64` / `iossimulator-arm64`)**:
   - Compiles game assemblies + trimmed `UnityEngine` + trimmed BCL (`PublishTrimmed=true`,
     `TrimMode=full`, `PublishAot=true` or Mono Full-AOT) into a static archive (`libunbound_managed.a`)
     linked directly alongside `libunbound_ios.a` in the Xcode project.
   - Resolves `[DllImport("__Internal")]` natively against the same executable image with zero
     dynamic library lookup overhead.
   - Expected compressed contribution: **~6–10 MB**.
2. **Milestone 1 Path — Host-Compiled IL Assemblies (`Data/unbound/managed/*.dll`)**:
   - Host `Unbound.Compiler` compiles game scripts with `UNITY_IOS`, `UNITY_IPHONE`, `!UNITY_EDITOR`
     and packs them into `Data/unbound/managed/` so script compilation, define filtering, and build
     callbacks are validated end-to-end immediately while M006 integrates the AOT static runtime.

## 6. Size Budget vs. Unity 6000.0 iOS IL2CPP Baseline

| Component | Unity 6000.0 IL2CPP iOS Baseline (compressed `.ipa`) | Unbound Target Budget (compressed `.ipa`) | Milestone 1 Measured (`aarch64-apple-ios` / `aarch64-apple-ios-sim`) |
|---|---|---|---|
| Native engine (`libiPhone-lib.a` / `libunbound_ios.a` linked) | ~10–14 MB | 1.5–4.0 MB | **1.52 MiB** compressed in `.ipa` (**4.87 MiB** dead-stripped Mach-O in `.app`; 64.3 MiB pre-link `libunbound_ios.a` archive before Xcode `-dead_strip`) |
| Managed AOT runtime + game (`libil2cpp` / NativeAOT) | ~6–9 MB | 6.0–9.0 MB (M006 AOT); <0.1 MB (M1 IL only) | **1.6 KB** compressed (3.5 KB raw `Assembly-CSharp.dll`, host-compiled IL; NativeAOT/Mono AOT in M006) |
| Optional PhysX / NvCloth | Included unless stripped | 0 MB (unused) / ~2.5 MB (opt-in) | **0 MB** (gated out when unused) |
| Packed scenes, shaders & assets | ~0.5–1.5 MB | ~0.2–1.0 MB | **2.5 KB** compressed (`manifest.json`, `scenes/0.unity`, `GoogleService-Info.plist`) |
| **Total Minimal `.ipa`** | **~18–25 MB** | **~10–16 MB (<= Unity)** | **1.54 MiB** compressed (4.87 MiB `.app` device / 4.89 MiB `.app` simulator; leaves ~16–23 MB headroom for M006 managed AOT runtime) |
