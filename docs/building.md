[← Vayun](../README.md) · [All guides](README.md)

# Build the installers

The macOS and Linux installers use the same computer-use commit as local setup on each platform. macOS uses
`ref` in `scripts/computer-use.ref`. Linux uses `linux_ref` until the five desktop demos are recorded again
with the new driver's prompts and tool descriptions. Both versions use the patches in
`scripts/computer-use-patches` applied; a patch that does not apply stops the build. How to add a patch, and what
to do when the pinned commit changes: [scripts/computer-use-patches/README.md](../scripts/computer-use-patches/README.md).

## macOS app and DMG

```bash
scripts/build-dmg.sh
```

This builds `Vayun.app` and a disk image you drag into Applications. The app includes the agent: a
portable Python 3.12 with computer-use and its helper, built by `scripts/bundle-runtime.sh` (about 4 minutes on an
Apple silicon Mac). On Apple silicon the runtime also has the local model's MLX backend (about 460 MB unpacked,
without the dataset, audio and video packages mlx-vlm asks for and GUI-Actor never loads); the model's weights are
not bundled ([docs/local-model.md](local-model.md)). The disk image (not with `--universal`) is compressed with LZMA
(`ULMO`) in a separate `hdiutil convert` step, because `hdiutil create` leaves unused space in a compressed image. The app
also includes the screen stream helper, `Contents/Helpers/VayunScreenStream.app`, built by
`scripts/build-screen-stream.sh` and signed on its own with the fixed identifier `com.jirawatp.vayun.capture`
(with `APPLE_SIGNING_IDENTITY`: that identity and the hardened runtime), so the user's Screen Recording permission
for it survives updates. On first use the app copies it to `~/Library/Application Support/Vayun/` and runs that
copy ([docs/local-model.md](local-model.md#the-screen-stream-macos)). Add `--install` to copy the app into `/Applications` straight away. Without `APPLE_SIGNING_IDENTITY`
the build is ad-hoc signed. The first time, open it, then choose Open Anyway in System Settings → Privacy &
Security.

`--universal` builds one app for Apple silicon and Intel. It has no bundled agent (and no screen stream helper or
MLX backend), because the agent is built for one architecture. Run `scripts/start.sh` in a checkout before opening it.

## Windows setup .exe

```powershell
scripts\build-exe.ps1
```

This builds a setup `.exe` in `src-tauri\target\release\bundle\nsis\`. Add `-Install` to run it silently for the
current user. It needs Windows x64, [Rust](https://rustup.rs), [Node.js](https://nodejs.org) and the Visual Studio
C++ Build Tools. The script is written for Windows PowerShell 5.1, which comes with Windows, and for PowerShell 7.
It needs no Python, uv or .NET SDK.

The installer holds eight files: `vayun.exe` (the app, its agent, its voice and its desktop driver), `vayun-mcp.exe`,
`LICENSE`, `NOTICE`, `THIRD_PARTY_LICENSES.txt`, the provider list `providers.json`, and the speech engine's two
libraries, `onnxruntime.dll` and `sherpa-onnx-c-api.dll`. The app's web pages are inside `vayun.exe`. There is one
Windows app: `cargo build`, `cargo test` and `cargo clippy` in `src-tauri` need no Cargo feature on Windows.

The two speech engine libraries come from one Python wheel, `sherpa-onnx-core` 2.0.4.
[`provision-windows-native-deps.ps1`](../scripts/provision-windows-native-deps.ps1) downloads it from
`files.pythonhosted.org` over https, checks its pinned size and SHA-256, and takes only those two files out of it
after checking their own pinned hashes. Later builds use the checked copies in `build\` and download nothing. For a
computer without that access, `-Wheel <file>` takes a wheel you copied there, with the same checks. Cargo and npm
fetch their packages the first time as well.

The build reads the finished programs without starting them. It fails when `vayun.exe` does not hold its own desktop
driver or is the offline Demo, when `vayun.exe` or `vayun-mcp.exe` still names a file of the Python worker or the C#
driver of earlier versions (such as `python.exe`), when the installer would hold any file other than these eight, and
when a program or library is not x64 machine code (a managed .NET image, for example). Files that an earlier version of
the build left in `src-tauri\target\release\bridge` are moved to `build\retired`. The installer removes the files of
earlier versions from an installation that it updates.
Once that has run, `scripts\build-windows-app.ps1 -Package` builds `vayun.exe` again with its files beside it, without
an installer. It uses the notices, `vayun-mcp.exe` and the speech libraries that are already in `build\`.

The Windows scripts pass [`native-release.toml`](../src-tauri/native-release.toml) to Cargo. It links each program in
one step (link-time optimization) that leaves out what the program never calls. A plain `cargo build --release` skips
this step and makes a larger program. In a cross build the largest compiler process needed about 3 GiB of memory with
and without it, for a library of Windows bindings. The rest of the build stayed at or below 2.1 GiB.

On Windows the app's pages may call the app's own commands and use Tauri's events, nothing else, and the build
leaves Tauri's other commands out. A page that needs one of them needs its permission in
[`capabilities/windows.json`](../src-tauri/capabilities/windows.json), and in `default.json` for macOS and Linux.

`scripts\build-exe.ps1 -NativeRuntime` builds a separate test installer for an empty virtual machine. It is
described in [Moving Vayun to Rust](rust-migration.md#isolated-native-windows-development-package).

## Windows Demo preview

The separate Windows x64 Demo uses the existing overlay and a Rust worker
that only simulates an export. It needs WebView2. Packaging uses PowerShell 7 and offline Cargo metadata.
Only the separate reference QA checker needs a checkout interpreter. Start
from an unused output directory and a reviewed checkout with the Windows
toolchain and frontend dependencies installed.

```powershell
scripts\build-windows-demo.ps1
scripts\package-windows-demo.ps1 -Destination build/Vayun-Demo-Rust

# Optional independent inspection, without running the application
$python = uv python find --managed-python 3.12
& $python -B -I qa/check_windows_demo.py build/Vayun-Demo-Rust
```

Build in your own window: the compiler takes more memory than the [limited Windows job](../native/guard/README.md)
allows. Run each test in that job. The offline packaging checks are the PowerShell files
`scripts/tests/test_*.ps1`. The CI job `package-windows` runs all of them on Windows. Run these separately from
Python test discovery. No executable from the package is launched by them.

The packager checks the executable's build marker, local source paths,
notices and six expected files. A marker cannot authenticate a binary.
After reviewing the local release build, add `--run` to the final command for
one offline `--check-demo` run. It requires byte equality with the local
build. A Windows job limits it to the checker and one Demo process. It checks
the synthetic confirmations, skipped steps, a stale answer and stop. It never
opens a window.

Keep the directory together. Open `vayun.exe` or `Start-Vayun-Demo.cmd`.
Use the tray or Ctrl+Shift+Space and enter a made-up request. If another app
owns both opening shortcuts, the Demo opens its panel when the view is ready. The **Offline
demo** badge identifies the simulation. Approving both questions plays
four simulated steps. Skipping both leaves the two simulated reads. Press
Esc twice to stop. See the [privacy limits](privacy.md#first-launch-and-boundaries).

## Linux .deb

```bash
scripts/build-linux.sh
```

This builds the agent (`scripts/bundle-runtime.sh`) and a `.deb` package in
`src-tauri/target/release/bundle/deb/` that includes it. `scripts/repack_deb.py` then rewrites the package with
xz and turns the runtime's links, which Tauri copies as files, back into links. Add `--install` to install the `.deb` with apt. The script
then checks the agent inside the package. That check needs a desktop session. On a server, run the script
under `xvfb-run -a`.

The agent's AT-SPI driver runs on the system Python, because it uses the system's `python3-gi`. The build prepares
the driver for the system `python3` versions 3.11 to 3.14 (`scripts/linux_driver_pythons.py`; only Pillow's
compiled modules differ between them, about 5.6 MB each), whatever Python the build machine has. The `.deb`
depends on `python3 (>= 3.11)`, `python3 (<< 3.15)` and on `python3-gi`, `gir1.2-atspi-2.0`, `at-spi2-core`,
`libx11-6`, `libxi6`, `libxss1` and `libxkbcommon0`. apt installs them with it. `libxss1` lets the agent see that
the mouse or keyboard was used on X11 and pause; without it, the agent does not pause for the user. `libxi6` tells
your keys, wheel and other buttons apart by kind for the area mode of `watch_and_click`.

To check a built `.deb` as a user gets it, run `scripts/check-linux-install.sh` on a machine where you have sudo and
an X display, and that you do not mind changing: it installs the package with apt, checks the installed app (the
screen stream helper, the runtime, a first frame from the stream, `vayun --doctor`, the app starting), and
removes it again. It asks for your password twice. It passes when it ends with "Installed, checked and removed".

```bash
DISPLAY=:0 scripts/check-linux-install.sh src-tauri/target/release/bundle/deb/Vayun_0.3.0_arm64.deb
```

The nightly build runs it on x86_64, on ubuntu-24.04 (the `linux-deb-install` job). No arm64 machine runs it in
CI. On arm64 it passed once by hand, on 2026-12-18: the `.deb` built with `xvfb-run -a scripts/build-linux.sh` from
main `7c8f066` in an Ubuntu 24.04.5 virtual machine (Apple silicon host; about 6 minutes, 198 MiB), and checked
there under `xvfb-run -a -s "-screen 0 1920x1080x24"`. Nothing was left in `/usr` after the removal.
The `linux-deb-pythons` job installs the same `.deb` in Debian 12 and 13 and Ubuntu 26.04 containers and loads the
driver on their python3 (`scripts/linux_driver_pythons.py check`), and checks that apt refuses it on Ubuntu 22.04.

`.github/workflows/build.yml` builds the installers for all three systems on GitHub
every night from `main`, and on demand with `gh workflow run build.yml --ref <branch>`. It attaches them to the
run as artifacts. Pushing a `v*` tag also creates a draft GitHub Release with them, named
`Vayun-macOS.dmg`, `Vayun-Windows-setup.exe` and `Vayun-Linux.deb`, and a `SHA256SUMS`
file. A maintainer publishes the draft from the Releases page after checking it.
The optional update check only reads the latest published release. A second run
of the release job for the same tag stops until the earlier draft is deleted. The released Linux package needs
a system python3 3.11 to 3.14; the build machine, Ubuntu 22.04, has python3 3.10, which it does not need.
