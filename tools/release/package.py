#!/usr/bin/env python3
"""Pack Unbound, its standalone Hub or a PlaybackEngine template.

Default mode expects a finished engine build, including managed output, plus the Hub
build or a verified --hub-archive. Use --hub for an independent Hub build.

    <out>/unbound-<platform>.tar.gz          unbound/{bin/{unbound,unbound-hub}, managed/, LICENSE,
    <out>/unbound-<platform>.tar.gz.sha256            THIRD_PARTY_NOTICES.md, README.md, VERSION}

With `--playback-engine`, packs a self-contained cross-platform PlaybackEngine template from
`unbound-player`, `<target>/managed`, and the .NET 10 CoreCLR runtime:

    <out>/unbound-player-<platform>.tar.gz   unbound-player-<platform>/{bin/unbound-player[.exe],
    <out>/unbound-player-<platform>.*.sha256   managed/, dotnet/, VERSION, manifest.json, LICENSE}

The binary finds `managed/` next to its own directory (`crates/unbound-host`), so the unpacked
directory works from any location. Debug info is stripped from the binary (symbols stay, so
panics keep function names); macOS gets an ad-hoc signature again afterwards.

    python3 tools/release/package.py --hub --platform linux-x86_64 --out dist
    python3 tools/release/package.py --platform linux-x86_64 --out dist [--tag v0.2.0]
    python3 tools/release/package.py --playback-engine --platform linux-x86_64 --out dist
"""
import argparse
import hashlib
import json
import os
import platform as host
import re
import shutil
import subprocess
import sys
import tarfile
import zipfile
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]

PLAYBACK_ENGINE_FORMAT = 'unbound-playback-engine-v1'
ANDROID_PLAYBACK_FORMAT = 'unbound-android-playback-v1'
IOS_PLAYBACK_FORMAT = 'unbound-ios-playback-v1'
DOTNET_MAJOR = 10

PLATFORM_DOTNET_RIDS = {
    'linux-x86_64': 'linux-x64',
    'windows-x86_64': 'win-x64',
    'macos-arm64': 'osx-arm64',
}

MOBILE_PLAYBACK_PLATFORMS = ('android', 'ios')
ALL_PLAYBACK_MODULES = (*PLATFORM_DOTNET_RIDS.keys(), *MOBILE_PLAYBACK_PLATFORMS)

ANDROID_ABI_RUST_TRIPLES = {
    'arm64-v8a': 'aarch64-linux-android',
    'x86_64': 'x86_64-linux-android',
    'armeabi-v7a': 'armv7-linux-androideabi',
}

REQUIRED_ANDROID_DOTNET_FILES = (
    'libcoreclr.so',
    'Unbound.AndroidHost.dll',
    'UnityEngine.CoreModule.dll',
)

SKIPPED_ANDROID_DOTNET_NATIVE_LIBS = frozenset({
    'libhostfxr.so',
    'libhostpolicy.so',
    'libmscordaccore.so',
    'libmscordbi.so',
})

IOS_SDK_SPECS = {
    'iphoneos': ('device', 'aarch64-apple-ios'),
    'iphonesimulator': ('simulator', 'aarch64-apple-ios-sim'),
}

PLAYBACK_ABI_MARKER_RE = re.compile(rb'UNBOUND_PLAYBACK_ABI_V1:([a-z0-9_=;]+);END')
REQUIRED_IOS_ABI_KEYS = (
    'jobs',
    'world',
    'render_world',
    'particle',
    'particle_mesh',
    'skinning',
)

IOS_TEMPLATE_DIRECTORY_BUILD_PROPS = """<Project>
  <PropertyGroup>
    <BaseIntermediateOutputPath Condition="'$(UnboundIosIntermediateDir)' != ''">$(UnboundIosIntermediateDir)/</BaseIntermediateOutputPath>
    <BaseOutputPath Condition="'$(UnboundIosOutputDir)' != ''">$(UnboundIosOutputDir)/</BaseOutputPath>
    <TargetFramework>net10.0</TargetFramework>
    <LangVersion>latest</LangVersion>
    <AllowUnsafeBlocks>true</AllowUnsafeBlocks>
    <ImplicitUsings>disable</ImplicitUsings>
    <Deterministic>true</Deterministic>
    <GenerateDocumentationFile>false</GenerateDocumentationFile>
    <SatelliteResourceLanguages>en</SatelliteResourceLanguages>
    <NuGetAudit>false</NuGetAudit>
  </PropertyGroup>
</Project>
"""


def is_windows_platform(platform_name):
    return platform_name.startswith('windows-')


def binary_filename(platform_name):
    return 'unbound.exe' if is_windows_platform(platform_name) else 'unbound'


def player_binary_filename(platform_name):
    return 'unbound-player.exe' if is_windows_platform(platform_name) else 'unbound-player'


def dotnet_exe_filename(platform_name):
    return 'dotnet.exe' if is_windows_platform(platform_name) else 'dotnet'


def hostfxr_filename(platform_name):
    if is_windows_platform(platform_name):
        return 'hostfxr.dll'
    if platform_name.startswith('macos-'):
        return 'libhostfxr.dylib'
    return 'libhostfxr.so'


def dotnet_rid_for_platform(platform_name):
    if platform_name not in PLATFORM_DOTNET_RIDS:
        supported = ', '.join(sorted(PLATFORM_DOTNET_RIDS))
        raise ValueError(
            f'unsupported playback engine platform "{platform_name}" (expected one of: {supported})'
        )
    return PLATFORM_DOTNET_RIDS[platform_name]


def native_library_glob(platform_name):
    return 'unbound_physx.dll' if is_windows_platform(platform_name) else 'libunbound_physx.*'


def archive_filename(platform_name):
    ext = 'zip' if is_windows_platform(platform_name) else 'tar.gz'
    return f'unbound-{platform_name}.{ext}'


def playback_archive_filename(platform_name):
    ext = 'zip' if is_windows_platform(platform_name) else 'tar.gz'
    return f'unbound-player-{platform_name}.{ext}'


REQUIRED_MANAGED_FILES = (
    'Unbound.Host.dll',
    'Unbound.Host.runtimeconfig.json',
    'UnityEngine.CoreModule.dll',
    'UnityEditor.CoreModule.dll',
    'Unbound.Mcp.dll',
    'Unbound.Compiler.dll',
    'Unbound.ApiTools.dll',
)

REQUIRED_PLAYBACK_MANAGED_FILES = (
    'Unbound.Host.dll',
    'Unbound.Host.runtimeconfig.json',
    'UnityEngine.CoreModule.dll',
)

REQUIRED_PLAYER_HOST_MANAGED_FILES = (
    'Unbound.PlayerHost.dll',
    'Unbound.PlayerHost.runtimeconfig.json',
    'UnityEngine.CoreModule.dll',
)


def validate_managed_dir(managed, platform_name):
    """Return missing required files/libraries under `managed` for `platform_name`."""
    missing = [
        str(managed / name)
        for name in REQUIRED_MANAGED_FILES
        if not (managed / name).exists()
    ]
    native_glob = native_library_glob(platform_name)
    if not any(managed.glob(native_glob)):
        missing.append(f'{managed / native_glob} (native library)')
    return missing


def validate_playback_managed_dir(managed, platform_name):
    """Return missing required player runtime files/libraries under `managed`."""
    required = (
        REQUIRED_PLAYER_HOST_MANAGED_FILES
        if (managed / 'Unbound.PlayerHost.dll').exists()
        else REQUIRED_PLAYBACK_MANAGED_FILES
    )
    missing = [
        str(managed / name)
        for name in required
        if not (managed / name).exists()
    ]
    native_glob = native_library_glob(platform_name)
    if not any(managed.glob(native_glob)):
        missing.append(f'{managed / native_glob} (native library)')
    return missing


def _parse_version_tuple(name):
    parts = []
    for token in re.split(r'[.-]', name):
        if token.isdigit():
            parts.append(int(token))
        else:
            break
    return tuple(parts)


def latest_dotnet_version_dir(parent_dir, major=DOTNET_MAJOR):
    """Return `(version_name, Path)` for the newest `<major>.*` subdir under `parent_dir`."""
    if not parent_dir.is_dir():
        return None
    prefix = f'{major}.'
    matches = [
        entry
        for entry in parent_dir.iterdir()
        if entry.is_dir() and entry.name.startswith(prefix)
    ]
    if not matches:
        return None
    matches.sort(key=lambda p: (_parse_version_tuple(p.name), '-' not in p.name, p.name))
    best = matches[-1]
    return best.name, best


def find_dotnet_runtime_root(platform_name, explicit_root=None, major=DOTNET_MAJOR):
    """Locate a .NET `<major>` runtime root containing target hostfxr and Microsoft.NETCore.App."""
    fxr_lib = hostfxr_filename(platform_name)

    def has_target_runtime(candidate):
        if not candidate or not candidate.is_dir():
            return False
        fxr = latest_dotnet_version_dir(candidate / 'host' / 'fxr', major=major)
        app = latest_dotnet_version_dir(
            candidate / 'shared' / 'Microsoft.NETCore.App', major=major
        )
        return bool(fxr and app and (fxr[1] / fxr_lib).is_file())

    if explicit_root is not None:
        resolved = Path(explicit_root).resolve()
        if not has_target_runtime(resolved):
            raise FileNotFoundError(
                f'dotnet root "{resolved}" lacks a .NET {major} runtime with {fxr_lib}'
            )
        return resolved

    candidates = []
    env_root = os.environ.get('DOTNET_ROOT')
    if env_root:
        candidates.append(Path(env_root))
    home = Path.home()
    candidates.append(home / '.dotnet')
    if is_windows_platform(platform_name):
        for var in ('ProgramFiles', 'ProgramW6432'):
            val = os.environ.get(var)
            if val:
                candidates.append(Path(val) / 'dotnet')
    else:
        candidates.extend([
            Path('/usr/local/share/dotnet'),
            Path('/usr/share/dotnet'),
            Path('/usr/lib/dotnet'),
        ])
    which = shutil.which(dotnet_exe_filename(platform_name)) or shutil.which('dotnet')
    if which:
        exe = Path(which)
        candidates.append(exe.resolve().parent)
        candidates.append(exe.parent)

    seen = set()
    for candidate in candidates:
        key = str(candidate)
        if key in seen:
            continue
        seen.add(key)
        if has_target_runtime(candidate):
            return candidate.resolve()

    raise FileNotFoundError(
        f'no .NET {major} runtime with {fxr_lib} found; install .NET {major} or pass --dotnet-root'
    )


SKIPPED_DEBUG_FILE_EXTENSIONS = ('.pdb', '.dbg')


def _ignore_debug_files(directory, entries):
    """`shutil.copytree` ignore callback skipping managed/native debug info files (.pdb/.dbg)."""
    base = Path(directory)
    ignored = set()
    for name in entries:
        if name.lower().endswith(SKIPPED_DEBUG_FILE_EXTENSIONS) and not (base / name).is_dir():
            ignored.add(name)
    return ignored


def runtime_rid_matches_platform(rid, platform_name):
    """Return True if a NuGet `runtimes/<rid>` subtree belongs to `platform_name`."""
    lower = rid.lower()
    if lower == 'win' or lower.startswith('win-'):
        return is_windows_platform(platform_name)
    if lower == 'osx' or lower.startswith('osx-'):
        return platform_name.startswith('macos-')
    if lower == 'linux' or lower.startswith('linux-'):
        return platform_name.startswith('linux-')
    if lower == 'unix' or lower.startswith('unix-'):
        return not is_windows_platform(platform_name)
    return True


def _prune_mismatched_managed_runtimes(managed_dir, platform_name):
    """Remove NuGet `runtimes/<rid>` subtrees for other operating systems."""
    runtimes_dir = managed_dir / 'runtimes'
    if not runtimes_dir.is_dir():
        return
    for entry in sorted(runtimes_dir.iterdir()):
        if not runtime_rid_matches_platform(entry.name, platform_name):
            if entry.is_dir() and not entry.is_symlink():
                shutil.rmtree(entry)
            else:
                entry.unlink()
    if not any(runtimes_dir.iterdir()):
        runtimes_dir.rmdir()


def stage_managed_dir(src, dest, platform_name):
    """Copy `src` into `dest` without debug info files or cross-OS runtimes, stripping native libs."""
    # Dereference symlinks so release and PlaybackEngine archives unpack cleanly on every host OS.
    shutil.copytree(src, dest, symlinks=False, ignore=_ignore_debug_files)
    _prune_mismatched_managed_runtimes(dest, platform_name)
    if platform_name.startswith('linux-'):
        for lib in sorted(dest.glob('libunbound_*.so')):
            if lib.is_file():
                _strip_binary_for_host(lib, platform_name, shared=True)
    elif platform_name.startswith('macos-'):
        for lib in sorted(dest.glob('libunbound_*.dylib')):
            if lib.is_file():
                _strip_binary_for_host(lib, platform_name, shared=True)


def stage_dotnet_runtime(dotnet_root, dest_dir, platform_name, major=DOTNET_MAJOR):
    """Copy a minimal self-contained .NET `<major>` runtime into `dest_dir` and return its version."""
    fxr_info = latest_dotnet_version_dir(dotnet_root / 'host' / 'fxr', major=major)
    app_info = latest_dotnet_version_dir(
        dotnet_root / 'shared' / 'Microsoft.NETCore.App', major=major
    )
    if not fxr_info or not app_info:
        raise FileNotFoundError(
            f'dotnet root "{dotnet_root}" is missing host/fxr/{major}.* or '
            f'shared/Microsoft.NETCore.App/{major}.*'
        )
    fxr_ver, fxr_src = fxr_info
    app_ver, app_src = app_info
    fxr_lib = hostfxr_filename(platform_name)
    if not (fxr_src / fxr_lib).is_file():
        raise FileNotFoundError(f'missing target hostfxr library: {fxr_src / fxr_lib}')

    dest_dir.mkdir(parents=True, exist_ok=True)
    dotnet_exe = dotnet_root / dotnet_exe_filename(platform_name)
    if dotnet_exe.is_file():
        shutil.copy2(dotnet_exe, dest_dir / dotnet_exe.name)
    for notice in ('LICENSE.txt', 'ThirdPartyNotices.txt'):
        src_notice = dotnet_root / notice
        if src_notice.is_file():
            shutil.copy2(src_notice, dest_dir / notice)

    # Dereference symlinks so PlaybackEngine archives remain portable when unpacked on Windows.
    shutil.copytree(
        fxr_src,
        dest_dir / 'host' / 'fxr' / fxr_ver,
        symlinks=False,
        ignore=_ignore_debug_files,
    )
    shutil.copytree(
        app_src,
        dest_dir / 'shared' / 'Microsoft.NETCore.App' / app_ver,
        symlinks=False,
        ignore=_ignore_debug_files,
    )
    return app_ver


def build_playback_manifest(platform_name, version, dotnet_runtime_version):
    """Build the `manifest.json` dictionary for a PlaybackEngine template archive."""
    return {
        'platform': platform_name,
        'version': version,
        'format': PLAYBACK_ENGINE_FORMAT,
        'dotnetRid': dotnet_rid_for_platform(platform_name),
        'dotnetRuntimeVersion': dotnet_runtime_version,
    }


def parse_otool_dylib_id(stdout):
    """Extract the LC_ID_DYLIB install name from `otool -D <dylib>` output."""
    lines = [line.strip() for line in stdout.splitlines() if line.strip()]
    return lines[1] if len(lines) >= 2 else ''


def verify_macos_dylib_install_names(managed, run_cmd=subprocess.run):
    """Return errors for any packaged `libunbound_*.dylib` whose LC_ID_DYLIB is not `@rpath/<name>`."""
    errors = []
    for dylib in sorted(managed.glob('libunbound_*.dylib')):
        result = run_cmd(
            ['otool', '-D', str(dylib)],
            check=True,
            capture_output=True,
            text=True,
            encoding='utf-8',
        )
        install_name = parse_otool_dylib_id(result.stdout)
        expected = f'@rpath/{dylib.name}'
        if install_name != expected:
            errors.append(
                f'{dylib.name}: LC_ID_DYLIB is "{install_name}", expected "{expected}"'
            )
    return errors


def write_zip_archive(package_dir, archive_path, root_name='unbound'):
    with zipfile.ZipFile(
        archive_path,
        'w',
        compression=zipfile.ZIP_DEFLATED,
        compresslevel=9,
    ) as zf:
        for path in sorted(package_dir.rglob('*')):
            arcname = (Path(root_name) / path.relative_to(package_dir)).as_posix()
            if path.is_dir():
                zf.writestr(arcname + '/', b'')
            else:
                zf.write(path, arcname=arcname)


def workspace_version():
    # The [workspace.package] table's version (no tomllib: Python 3.10 has none).
    text = (ROOT / 'Cargo.toml').read_text(encoding='utf-8')
    table = text.split('[workspace.package]', 1)[1].split('\n[', 1)[0]
    return re.search(r'^version\s*=\s*"([^"]+)"', table, re.M).group(1)


def hub_version():
    manifest = (ROOT / 'crates/unbound-hub/Cargo.toml').read_text(encoding='utf-8')
    table = manifest.split('[package]', 1)[1].split('\n[', 1)[0]
    return re.search(r'^version\s*=\s*"([^"]+)"', table, re.M).group(1)


def hub_filename(platform_name):
    return 'unbound-hub.exe' if is_windows_platform(platform_name) else 'unbound-hub'


def hub_archive_filename(platform_name, version):
    ext = 'zip' if is_windows_platform(platform_name) else 'tar.gz'
    return f'unbound-hub-{version}-{platform_name}.{ext}'


def _strip_binary_for_host(packed_binary, platform_name, shared=False):
    if is_windows_platform(platform_name):
        return
    if host.system() == 'Darwin' and platform_name.startswith('macos-'):
        subprocess.run(['strip', '-S', packed_binary], check=True)
        subprocess.run(['codesign', '--force', '--sign', '-', packed_binary], check=True)
        subprocess.run(['codesign', '--verify', '--strict', packed_binary], check=True)
    elif host.system() == 'Linux' and platform_name.startswith('linux-'):
        flag = '--strip-unneeded' if shared else '--strip-debug'
        subprocess.run(['strip', flag, packed_binary], check=True)


def _write_archive(package, archive, platform_name):
    if is_windows_platform(platform_name):
        write_zip_archive(package, archive, root_name=package.name)
    else:
        with tarfile.open(archive, 'w:gz', compresslevel=9, dereference=True) as tar:
            tar.add(package, arcname=package.name)
    digest = hashlib.sha256()
    with archive.open('rb') as stream:
        for chunk in iter(lambda: stream.read(1024 * 1024), b''):
            digest.update(chunk)
    checksum = digest.hexdigest()
    (archive.parent / f'{archive.name}.sha256').write_text(
        f'{checksum}  {archive.name}\n', encoding='utf-8')
    print(f'package: {archive} ({archive.stat().st_size / 1e6:.1f} MB), sha256 {checksum}')
    return archive


def _verify_version(binary, name, version):
    reported = subprocess.run([binary, '--version'], check=True, capture_output=True, text=True,
                              encoding='utf-8', timeout=30).stdout.strip()
    if reported != f'{name} {version}':
        sys.exit(f'package: the packed binary reports "{reported}", expected {name} {version}')


def package_hub(platform_name, out, target):
    """Build an archive with no dependency on managed output, the engine or Unity files."""
    version = hub_version()
    binary = target / 'release' / hub_filename(platform_name)
    if not binary.is_file():
        sys.exit(f'package: missing {binary}, build unbound-hub first')
    stage = out / 'stage-hub'
    shutil.rmtree(stage, ignore_errors=True)
    package = stage / 'unbound-hub'
    (package / 'bin').mkdir(parents=True)
    packed = package / 'bin' / binary.name
    shutil.copy2(binary, packed)
    if not is_windows_platform(platform_name):
        packed.chmod(0o755)
    _strip_binary_for_host(packed, platform_name)
    _verify_version(packed, 'unbound-hub', version)
    shutil.copy2(ROOT / 'LICENSE', package / 'LICENSE')
    (package / 'VERSION').write_text(version + '\n', encoding='utf-8')
    subprocess.run([sys.executable, ROOT / 'tools/release/notices.py',
                    '--out', package / 'THIRD_PARTY_NOTICES.md', '--hub'], check=True)
    archive = _write_archive(package, out / hub_archive_filename(platform_name, version), platform_name)
    shutil.rmtree(stage)
    return archive


def include_hub(platform_name, package, archive):
    """Take the exact Hub executable and notices from its standalone archive."""
    binary = hub_filename(platform_name)
    windows = is_windows_platform(platform_name)
    with (zipfile.ZipFile(archive) if windows else tarfile.open(archive, 'r:gz')) as source:
        read = source.open if windows else source.extractfile
        for name, dest in [(f'bin/{binary}', f'bin/{binary}'), ('VERSION', 'HUB_VERSION'),
                           ('THIRD_PARTY_NOTICES.md', 'HUB_THIRD_PARTY_NOTICES.md')]:
            with read(f'unbound-hub/{name}') as stream, (package / dest).open('wb') as output:
                shutil.copyfileobj(stream, output)
    version = (package / 'HUB_VERSION').read_text(encoding='utf-8').strip()
    if archive.name != hub_archive_filename(platform_name, version):
        sys.exit('package: Hub archive version or platform does not match its filename')
    packed = package / 'bin' / binary
    if not windows:
        packed.chmod(0o755)
    _verify_version(packed, 'unbound-hub', version)


def package_playback_engine(
    platform_name,
    out,
    target,
    version,
    dotnet_root_override=None,
    dry_run=False,
):
    """Stage and archive a self-contained PlaybackEngine template for `platform_name`."""
    # Validate platform -> RID early.
    rid = dotnet_rid_for_platform(platform_name)
    bin_name = player_binary_filename(platform_name)
    player_release_binary = target / 'player-release' / bin_name
    binary = player_release_binary if player_release_binary.is_file() else target / 'release' / bin_name
    managed_player = target / 'managed-player'
    managed = (
        managed_player
        if (managed_player / 'Unbound.PlayerHost.dll').is_file()
        else target / 'managed'
    )
    if not binary.exists():
        sys.exit(
            f'package: {binary} is missing; run `cargo build --profile player-release --locked -p unbound-player` first'
        )
    missing_managed = validate_playback_managed_dir(managed, platform_name)
    if missing_managed:
        sys.exit(
            'package: required managed runtime output is missing '
            f'({", ".join(missing_managed)}); run a release build first'
        )
    try:
        dotnet_root = find_dotnet_runtime_root(
            platform_name, explicit_root=dotnet_root_override
        )
    except FileNotFoundError as exc:
        sys.exit(f'package: {exc}')

    archive = out / playback_archive_filename(platform_name)
    root_name = f'unbound-player-{platform_name}'
    if dry_run:
        app_info = latest_dotnet_version_dir(
            dotnet_root / 'shared' / 'Microsoft.NETCore.App', major=DOTNET_MAJOR
        )
        dotnet_ver = app_info[0] if app_info else 'unknown'
        manifest = build_playback_manifest(platform_name, version, dotnet_ver)
        print(
            json.dumps(
                {
                    'archive': str(archive),
                    'rootName': root_name,
                    'binary': str(binary),
                    'managed': str(managed),
                    'dotnetRoot': str(dotnet_root),
                    'dotnetRid': rid,
                    'manifest': manifest,
                },
                indent=2,
            )
        )
        return archive

    out.mkdir(parents=True, exist_ok=True)
    stage = out / f'stage-player-{platform_name}'
    shutil.rmtree(stage, ignore_errors=True)
    package = stage / root_name
    (package / 'bin').mkdir(parents=True)
    packed_binary = package / 'bin' / bin_name
    shutil.copy2(binary, packed_binary)
    if not is_windows_platform(platform_name):
        packed_binary.chmod(0o755)
    _strip_binary_for_host(packed_binary, platform_name)
    stage_managed_dir(managed, package / 'managed', platform_name)
    if host.system() == 'Darwin' and platform_name.startswith('macos-'):
        dylib_errors = verify_macos_dylib_install_names(package / 'managed')
        if dylib_errors:
            sys.exit(
                'package: macOS dylib install name check failed: '
                + '; '.join(dylib_errors)
            )
    dotnet_ver = stage_dotnet_runtime(dotnet_root, package / 'dotnet', platform_name)
    shutil.copy2(ROOT / 'LICENSE', package / 'LICENSE')
    (package / 'VERSION').write_text(version + '\n', encoding='utf-8')
    manifest = build_playback_manifest(platform_name, version, dotnet_ver)
    (package / 'manifest.json').write_text(
        json.dumps(manifest, indent=2) + '\n', encoding='utf-8'
    )
    subprocess.run(
        [sys.executable, ROOT / 'tools/release/notices.py',
         '--out', package / 'THIRD_PARTY_NOTICES.md'],
        check=True,
    )

    _write_archive(package, archive, platform_name)
    shutil.rmtree(stage)
    return archive


def build_android_playback_manifest(version, abis):
    """Build the `manifest.json` dictionary for an Android PlaybackEngine archive."""
    return {
        'platform': 'android',
        'version': version,
        'format': ANDROID_PLAYBACK_FORMAT,
        'abis': list(abis),
    }


def build_ios_playback_manifest(version, sdks):
    """Build the `manifest.json` dictionary for an iOS PlaybackEngine archive."""
    return {
        'platform': 'ios',
        'version': version,
        'format': IOS_PLAYBACK_FORMAT,
        'sdks': list(sdks),
    }


def rewrite_ios_host_csproj_for_template(csproj_text):
    """Convert `Unbound.IosHost.csproj` from source-tree ProjectReferences to a standalone template."""
    project_ref = '<ProjectReference Include="../UnityEngine/UnityEngine.csproj" />'
    standalone_ref = (
        '<Reference Include="UnityEngine.CoreModule">\n'
        '      <HintPath>../UnityEngine.CoreModule.dll</HintPath>\n'
        '    </Reference>'
    )
    if project_ref not in csproj_text:
        raise ValueError(
            'Unbound.IosHost.csproj does not contain the expected UnityEngine ProjectReference'
        )
    rewritten = csproj_text.replace(project_ref, standalone_ref, 1)
    # `Unbound.StandaloneHost/*.cs` are copied into `Unbound.IosHost/StandaloneHost/` in the
    # packaged template, so strip the source-tree ProjectReference cleanly.
    rewritten = re.sub(
        r'\s*<ProjectReference Include="\.\./Unbound\.StandaloneHost/Unbound\.StandaloneHost\.csproj"\s*/>\s*',
        '\n    ',
        rewritten,
    )
    return rewritten


def _resolve_android_so(target, abi, android_libs_dir=None):
    if android_libs_dir is not None:
        candidate = Path(android_libs_dir) / abi / 'libunbound.so'
        if candidate.is_file():
            return candidate
        raise FileNotFoundError(f'missing {candidate}')
    triple = ANDROID_ABI_RUST_TRIPLES[abi]
    for profile in ('android-release', 'release'):
        candidate = target / triple / profile / 'libunbound.so'
        if candidate.is_file():
            return candidate
    raise FileNotFoundError(
        f'missing libunbound.so for {abi} under {target / triple / "android-release"} '
        f'(or release); build `cargo build --profile android-release -p unbound-android --target {triple}` first'
    )


def _find_optional_android_extra(abi, filename, search_dirs):
    for base in search_dirs:
        if base is None:
            continue
        candidate = Path(base) / abi / filename
        if candidate.is_file():
            return candidate
    return None


def package_android_playback_engine(
    out,
    target,
    version,
    abis=('arm64-v8a', 'x86_64'),
    android_libs_dir=None,
    android_dotnet_dir=None,
    android_physx_dir=None,
    ndk_strip=None,
    dry_run=False,
):
    """Stage and archive `unbound-player-android.tar.gz` + `.sha256`."""
    abi_list = [a.strip() for a in abis if a.strip()]
    if not abi_list:
        sys.exit('package: --android-abis must specify at least one ABI')
    for abi in abi_list:
        if abi not in ANDROID_ABI_RUST_TRIPLES:
            supported = ', '.join(sorted(ANDROID_ABI_RUST_TRIPLES))
            sys.exit(f'package: unsupported Android ABI "{abi}" (expected one of: {supported})')

    dotnet_base = (
        Path(android_dotnet_dir).resolve()
        if android_dotnet_dir is not None
        else (target / 'android-runtime')
    )
    resolved_abis = {}
    for abi in abi_list:
        try:
            lib_so = _resolve_android_so(target, abi, android_libs_dir=android_libs_dir)
        except FileNotFoundError as exc:
            sys.exit(f'package: {exc}')
        abi_dotnet = dotnet_base / abi
        if not abi_dotnet.is_dir():
            sys.exit(
                f'package: missing pre-published .NET 10 Android runtime directory {abi_dotnet}; '
                f'publish managed/Unbound.AndroidHost for {abi} first'
            )
        missing_dotnet = [
            f for f in REQUIRED_ANDROID_DOTNET_FILES if not (abi_dotnet / f).is_file()
        ]
        if missing_dotnet:
            sys.exit(
                f'package: {abi_dotnet} is missing required runtime file(s): {", ".join(missing_dotnet)}'
            )
        physx_so = _find_optional_android_extra(
            abi, 'libunbound_physx.so', (android_physx_dir, android_libs_dir)
        )
        cpp_shared = _find_optional_android_extra(
            abi, 'libc++_shared.so', (android_physx_dir, android_libs_dir)
        )
        resolved_abis[abi] = {
            'libunbound': lib_so,
            'dotnet': abi_dotnet,
            'physx': physx_so,
            'cpp_shared': cpp_shared,
        }

    archive = out / playback_archive_filename('android')
    root_name = 'unbound-player-android'
    manifest = build_android_playback_manifest(version, abi_list)
    if dry_run:
        print(
            json.dumps(
                {
                    'archive': str(archive),
                    'rootName': root_name,
                    'manifest': manifest,
                    'abis': {
                        abi: {
                            'libunbound': str(info['libunbound']),
                            'dotnet': str(info['dotnet']),
                            'physx': str(info['physx']) if info['physx'] else None,
                            'cppShared': str(info['cpp_shared']) if info['cpp_shared'] else None,
                        }
                        for abi, info in resolved_abis.items()
                    },
                },
                indent=2,
            )
        )
        return archive

    out.mkdir(parents=True, exist_ok=True)
    stage = out / 'stage-player-android'
    shutil.rmtree(stage, ignore_errors=True)
    package = stage / root_name
    package.mkdir(parents=True)

    for abi, info in resolved_abis.items():
        lib_dest = package / 'lib' / abi
        lib_dest.mkdir(parents=True, exist_ok=True)
        packed_so = lib_dest / 'libunbound.so'
        shutil.copy2(info['libunbound'], packed_so)
        if ndk_strip is not None:
            subprocess.run([str(ndk_strip), '--strip-debug', str(packed_so)], check=True)
        if info['physx'] is not None:
            packed_px = lib_dest / 'libunbound_physx.so'
            shutil.copy2(info['physx'], packed_px)
            if ndk_strip is not None:
                subprocess.run([str(ndk_strip), '--strip-unneeded', str(packed_px)], check=True)
        if info['cpp_shared'] is not None:
            shutil.copy2(info['cpp_shared'], lib_dest / 'libc++_shared.so')

        dotnet_dest = package / 'dotnet' / abi
        dotnet_dest.mkdir(parents=True, exist_ok=True)
        for src in sorted(info['dotnet'].iterdir()):
            if not src.is_file():
                continue
            name = src.name
            if name in SKIPPED_ANDROID_DOTNET_NATIVE_LIBS:
                continue
            if name.lower().endswith(SKIPPED_DEBUG_FILE_EXTENSIONS):
                continue
            if name.endswith(('.so', '.dll', '.jar')):
                shutil.copy2(src, dotnet_dest / name)

    shutil.copy2(ROOT / 'LICENSE', package / 'LICENSE')
    (package / 'VERSION').write_text(version + '\n', encoding='utf-8')
    (package / 'manifest.json').write_text(
        json.dumps(manifest, indent=2) + '\n', encoding='utf-8'
    )
    subprocess.run(
        [sys.executable, ROOT / 'tools/release/notices.py',
         '--out', package / 'THIRD_PARTY_NOTICES.md'],
        check=True,
    )

    _write_archive(package, archive, 'android')
    shutil.rmtree(stage)
    return archive


def _resolve_ios_staticlib(target, sdk_name, ios_libs_dir=None):
    sdk_dir, rust_target = IOS_SDK_SPECS[sdk_name]
    if ios_libs_dir is not None:
        candidate = Path(ios_libs_dir) / sdk_dir / 'libunbound_ios.a'
        if candidate.is_file():
            return candidate
        raise FileNotFoundError(f'missing {candidate}')
    for profile in ('ios-release', 'release'):
        candidate = target / rust_target / profile / 'libunbound_ios.a'
        if candidate.is_file():
            return candidate
    raise FileNotFoundError(
        f'missing libunbound_ios.a for {sdk_name} under {target / rust_target / "ios-release"} '
        f'(or release); build `cargo build --profile ios-release -p unbound-ios --target {rust_target}` first'
    )


def _find_optional_ios_physx(sdk_name, search_dirs):
    sdk_dir, _ = IOS_SDK_SPECS[sdk_name]
    for base in search_dirs:
        if base is None:
            continue
        candidate = Path(base) / sdk_dir / 'libunbound_physx.a'
        if candidate.is_file():
            return candidate
    return None


def read_playback_abi_marker(path):
    """Extract and validate the embedded `UNBOUND_PLAYBACK_ABI_V1:...;END` marker from a binary."""
    data = Path(path).read_bytes()
    matches = PLAYBACK_ABI_MARKER_RE.findall(data)
    if not matches:
        raise ValueError(
            f'{path} is missing a UNBOUND_PLAYBACK_ABI_V1 marker; rebuild native and managed '
            'iOS playback binaries from the same revision'
        )
    parsed_first = None
    for raw_payload in matches:
        payload = raw_payload.decode('ascii')
        parsed = {}
        for entry in payload.split(';'):
            if '=' not in entry:
                raise ValueError(
                    f'{path} has a malformed UNBOUND_PLAYBACK_ABI_V1 entry "{entry}"'
                )
            key, raw_val = entry.split('=', 1)
            if not key or not raw_val.isdigit():
                raise ValueError(
                    f'{path} has a malformed UNBOUND_PLAYBACK_ABI_V1 entry "{entry}"'
                )
            if key in parsed:
                raise ValueError(
                    f'{path} has duplicate UNBOUND_PLAYBACK_ABI_V1 key "{key}"'
                )
            parsed[key] = int(raw_val)
        missing = [k for k in REQUIRED_IOS_ABI_KEYS if k not in parsed]
        if missing:
            raise ValueError(
                f'{path} UNBOUND_PLAYBACK_ABI_V1 marker is missing required key(s): '
                + ', '.join(missing)
            )
        if parsed_first is None:
            parsed_first = parsed
        elif parsed != parsed_first:
            raise ValueError(
                f'{path} contains conflicting UNBOUND_PLAYBACK_ABI_V1 markers: '
                f'{parsed_first} vs {parsed}'
            )
    return parsed_first


def verify_ios_playback_abi(resolved_sdks, managed_src):
    """Verify staged `UnityEngine.CoreModule.dll` and every `libunbound_ios.a` share identical ABI versions."""
    core_dll = Path(managed_src) / 'UnityEngine.CoreModule.dll'
    managed_abi = read_playback_abi_marker(core_dll)
    errors = []
    for sdk_name, info in resolved_sdks.items():
        native_lib = Path(info['libunbound_ios'])
        native_abi = read_playback_abi_marker(native_lib)
        diffs = []
        for key in sorted(set(managed_abi) | set(native_abi)):
            m_val = managed_abi.get(key)
            n_val = native_abi.get(key)
            if m_val != n_val:
                diffs.append(f'{key}: native={n_val} vs managed={m_val}')
        if diffs:
            errors.append(
                f'{sdk_name} ({native_lib}) ABI mismatch against {core_dll}: '
                + ', '.join(diffs)
            )
    if errors:
        raise ValueError(
            'iOS PlaybackEngine native/managed ABI mismatch — rebuild libunbound_ios.a and '
            'managed assemblies from the same commit before packaging: '
            + '; '.join(errors)
        )
    return managed_abi


def package_ios_playback_engine(
    out,
    target,
    version,
    sdks=('iphoneos', 'iphonesimulator'),
    ios_libs_dir=None,
    ios_physx_dir=None,
    ios_managed_dir=None,
    dry_run=False,
):
    """Stage and archive `unbound-player-ios.tar.gz` + `.sha256`."""
    sdk_list = [s.strip() for s in sdks if s.strip()]
    if not sdk_list:
        sys.exit('package: --ios-sdks must specify at least one iOS SDK')
    for sdk_name in sdk_list:
        if sdk_name not in IOS_SDK_SPECS:
            supported = ', '.join(sorted(IOS_SDK_SPECS))
            sys.exit(f'package: unsupported iOS SDK "{sdk_name}" (expected one of: {supported})')

    resolved_sdks = {}
    for sdk_name in sdk_list:
        try:
            lib_ios = _resolve_ios_staticlib(target, sdk_name, ios_libs_dir=ios_libs_dir)
        except FileNotFoundError as exc:
            sys.exit(f'package: {exc}')
        lib_physx = _find_optional_ios_physx(sdk_name, (ios_physx_dir, ios_libs_dir))
        resolved_sdks[sdk_name] = {
            'subdir': IOS_SDK_SPECS[sdk_name][0],
            'libunbound_ios': lib_ios,
            'libunbound_physx': lib_physx,
        }

    if ios_managed_dir is not None:
        managed_src = Path(ios_managed_dir).resolve()
    elif (target / 'managed-player' / 'UnityEngine.CoreModule.dll').is_file():
        managed_src = target / 'managed-player'
    else:
        managed_src = target / 'managed'
    if not (managed_src / 'UnityEngine.CoreModule.dll').is_file():
        sys.exit(
            f'package: {managed_src / "UnityEngine.CoreModule.dll"} is missing; '
            'build managed/UnityEngine or pass --ios-managed-dir'
        )

    try:
        verified_abi = verify_ios_playback_abi(resolved_sdks, managed_src)
    except ValueError as exc:
        sys.exit(f'package: {exc}')

    ios_host_src = ROOT / 'managed' / 'Unbound.IosHost'
    standalone_host_src = ROOT / 'managed' / 'Unbound.StandaloneHost'
    csproj_src = ios_host_src / 'Unbound.IosHost.csproj'
    trim_roots_src = ROOT / 'managed' / 'TrimRoots.xml'
    bf_rd_src = ROOT / 'managed' / 'BinaryFormatterRd.xml'
    for req in (csproj_src, trim_roots_src, bf_rd_src):
        if not req.is_file():
            sys.exit(f'package: missing required iOS managed host input {req}')
    standalone_cs_files = sorted(standalone_host_src.glob('*.cs'))
    if not standalone_cs_files:
        sys.exit(f'package: missing required shared host sources under {standalone_host_src}')

    archive = out / playback_archive_filename('ios')
    root_name = 'unbound-player-ios'
    manifest = build_ios_playback_manifest(version, sdk_list)
    if dry_run:
        print(
            json.dumps(
                {
                    'archive': str(archive),
                    'rootName': root_name,
                    'manifest': manifest,
                    'managedSrc': str(managed_src),
                    'abi': verified_abi,
                    'sdks': {
                        sdk_name: {
                            'subdir': info['subdir'],
                            'libunboundIos': str(info['libunbound_ios']),
                            'libunboundPhysx': (
                                str(info['libunbound_physx']) if info['libunbound_physx'] else None
                            ),
                        }
                        for sdk_name, info in resolved_sdks.items()
                    },
                },
                indent=2,
            )
        )
        return archive

    out.mkdir(parents=True, exist_ok=True)
    stage = out / 'stage-player-ios'
    shutil.rmtree(stage, ignore_errors=True)
    package = stage / root_name
    package.mkdir(parents=True)

    for info in resolved_sdks.values():
        sdk_dest = package / info['subdir']
        sdk_dest.mkdir(parents=True, exist_ok=True)
        shutil.copy2(info['libunbound_ios'], sdk_dest / 'libunbound_ios.a')
        if info['libunbound_physx'] is not None:
            shutil.copy2(info['libunbound_physx'], sdk_dest / 'libunbound_physx.a')

    managed_dest = package / 'managed'
    ios_host_dest = managed_dest / 'Unbound.IosHost'
    ios_host_dest.mkdir(parents=True, exist_ok=True)
    for cs in sorted(ios_host_src.glob('*.cs')):
        shutil.copy2(cs, ios_host_dest / cs.name)
    standalone_dest = ios_host_dest / 'StandaloneHost'
    standalone_dest.mkdir(parents=True, exist_ok=True)
    for cs in standalone_cs_files:
        shutil.copy2(cs, standalone_dest / cs.name)
    rewritten_csproj = rewrite_ios_host_csproj_for_template(
        csproj_src.read_text(encoding='utf-8')
    )
    (ios_host_dest / 'Unbound.IosHost.csproj').write_text(rewritten_csproj, encoding='utf-8')
    (managed_dest / 'Directory.Build.props').write_text(
        IOS_TEMPLATE_DIRECTORY_BUILD_PROPS, encoding='utf-8'
    )
    shutil.copy2(trim_roots_src, managed_dest / 'TrimRoots.xml')
    shutil.copy2(bf_rd_src, managed_dest / 'BinaryFormatterRd.xml')
    shutil.copy2(
        managed_src / 'UnityEngine.CoreModule.dll',
        managed_dest / 'UnityEngine.CoreModule.dll',
    )
    for facade in sorted(managed_src.glob('UnityEngine.*.dll')):
        if facade.name != 'UnityEngine.CoreModule.dll':
            shutil.copy2(facade, managed_dest / facade.name)

    shutil.copy2(ROOT / 'LICENSE', package / 'LICENSE')
    (package / 'VERSION').write_text(version + '\n', encoding='utf-8')
    (package / 'manifest.json').write_text(
        json.dumps(manifest, indent=2) + '\n', encoding='utf-8'
    )
    subprocess.run(
        [sys.executable, ROOT / 'tools/release/notices.py',
         '--out', package / 'THIRD_PARTY_NOTICES.md'],
        check=True,
    )

    _write_archive(package, archive, 'ios')
    shutil.rmtree(stage)
    return archive


def main():
    parser = argparse.ArgumentParser(description=__doc__,
                                     formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument('--platform', required=True, help='archive suffix, e.g. linux-x86_64')
    parser.add_argument('--out', type=Path, required=True)
    parser.add_argument('--target-dir', type=Path, default=Path(
        os.environ.get('CARGO_TARGET_DIR') or ROOT / 'target'))
    parser.add_argument('--tag', help='release tag, v<engine version> or hub-v<Hub version>')
    parser.add_argument('--hub-archive', type=Path, help='verified standalone Hub archive to bundle')
    product = parser.add_mutually_exclusive_group()
    product.add_argument('--hub', action='store_true', help='pack only the standalone Hub')
    product.add_argument(
        '--playback-engine',
        action='store_true',
        help='pack a self-contained PlaybackEngine template archive (`unbound-player-<platform>`)',
    )
    parser.add_argument(
        '--dotnet-root',
        type=Path,
        help='explicit .NET 10 runtime installation root for --playback-engine',
    )
    parser.add_argument(
        '--android-abis',
        default='arm64-v8a,x86_64',
        help='comma-separated Android ABIs to bundle for --playback-engine --platform android',
    )
    parser.add_argument(
        '--android-libs-dir',
        type=Path,
        help='optional directory containing <abi>/libunbound.so (and optional libunbound_physx.so)',
    )
    parser.add_argument(
        '--android-dotnet-dir',
        type=Path,
        help='directory containing <abi>/ pre-published Unbound.AndroidHost .NET 10 Android runtime',
    )
    parser.add_argument(
        '--android-physx-dir',
        type=Path,
        help='optional directory containing <abi>/libunbound_physx.so (and libc++_shared.so)',
    )
    parser.add_argument(
        '--ndk-strip',
        type=Path,
        help='optional path to NDK llvm-strip to strip debug info from Android .so files',
    )
    parser.add_argument(
        '--ios-sdks',
        default='iphoneos,iphonesimulator',
        help='comma-separated iOS SDKs to bundle for --playback-engine --platform ios',
    )
    parser.add_argument(
        '--ios-libs-dir',
        type=Path,
        help='optional directory containing device/ and simulator/ libunbound_ios.a archives',
    )
    parser.add_argument(
        '--ios-physx-dir',
        type=Path,
        help='optional directory containing device/ and simulator/ libunbound_physx.a archives',
    )
    parser.add_argument(
        '--ios-managed-dir',
        type=Path,
        help='optional directory containing UnityEngine.CoreModule.dll for iOS NativeAOT template',
    )
    parser.add_argument(
        '--dry-run',
        action='store_true',
        help='validate inputs and print planned layout JSON without writing archives (--playback-engine)',
    )
    args = parser.parse_args()

    version = hub_version() if args.hub else workspace_version()
    expected = f'hub-v{version}' if args.hub else f'v{version}'
    if args.tag is not None and args.tag != expected:
        sys.exit(f'package: tag {args.tag} does not match the expected tag {expected}')
    target = args.target_dir.resolve()
    out = args.out.resolve()

    if args.hub:
        package_hub(args.platform, out, target)
        return

    if args.playback_engine:
        if args.platform == 'android':
            package_android_playback_engine(
                out=out,
                target=target,
                version=version,
                abis=args.android_abis.split(','),
                android_libs_dir=args.android_libs_dir,
                android_dotnet_dir=args.android_dotnet_dir,
                android_physx_dir=args.android_physx_dir,
                ndk_strip=args.ndk_strip,
                dry_run=args.dry_run,
            )
            return
        if args.platform == 'ios':
            package_ios_playback_engine(
                out=out,
                target=target,
                version=version,
                sdks=args.ios_sdks.split(','),
                ios_libs_dir=args.ios_libs_dir,
                ios_physx_dir=args.ios_physx_dir,
                ios_managed_dir=args.ios_managed_dir,
                dry_run=args.dry_run,
            )
            return
        package_playback_engine(
            platform_name=args.platform,
            out=out,
            target=target,
            version=version,
            dotnet_root_override=args.dotnet_root,
            dry_run=args.dry_run,
        )
        return

    bin_name = binary_filename(args.platform)
    binary = target / 'release' / bin_name
    managed = target / 'managed'
    if not binary.exists():
        sys.exit(f'package: {binary} is missing; run a release build first')
    missing_managed = validate_managed_dir(managed, args.platform)
    if missing_managed:
        sys.exit(
            'package: required managed runtime output is missing '
            f'({", ".join(missing_managed)}); run a release build first'
        )

    stage = out / 'stage'
    shutil.rmtree(stage, ignore_errors=True)
    package = stage / 'unbound'
    (package / 'bin').mkdir(parents=True)
    packed_binary = package / 'bin' / bin_name
    shutil.copy2(binary, packed_binary)
    if not is_windows_platform(args.platform):
        packed_binary.chmod(0o755)
    _strip_binary_for_host(packed_binary, args.platform)
    include_hub(args.platform, package, args.hub_archive or package_hub(args.platform, out, target))
    stage_managed_dir(managed, package / 'managed', args.platform)
    if host.system() == 'Darwin':
        dylib_errors = verify_macos_dylib_install_names(package / 'managed')
        if dylib_errors:
            sys.exit(
                'package: macOS dylib install name check failed: '
                + '; '.join(dylib_errors)
            )
    shutil.copy2(ROOT / 'LICENSE', package / 'LICENSE')
    shutil.copy2(ROOT / 'README.md', package / 'README.md')
    (package / 'VERSION').write_text(version + '\n', encoding='utf-8')
    subprocess.run([sys.executable, ROOT / 'tools/release/notices.py',
                    '--out', package / 'THIRD_PARTY_NOTICES.md'], check=True)

    _verify_version(packed_binary, 'unbound', version)
    _write_archive(package, out / archive_filename(args.platform), args.platform)
    shutil.rmtree(stage)


if __name__ == '__main__':
    main()
