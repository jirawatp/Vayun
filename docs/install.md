[← Vayun](../README.md) · [All guides](README.md)

# Install, update and run from source

This is a source preview. Check [Download](../README.md#download) before relying on release instructions.

## If your system blocks the first launch

macOS and Windows warn about Vayun or block it because it is not signed yet. Before you allow it, check the download against `SHA256SUMS` as described under [Download](../README.md#download).

### macOS could not verify Vayun

macOS says it could not verify Vayun because the app is not signed with an Apple Developer ID or notarized by
Apple yet.

1. In the "Vayun" Not Opened message, click **Done**. The highlighted button, **Move to Trash**,
   removes the app from Applications.
2. Open **System Settings → Privacy & Security**, scroll down to **Security** and click **Open Anyway** next to
   "Vayun" was blocked to protect your Mac.
3. Click **Open Anyway** again (**Open** on some macOS versions), then confirm with your password or Touch ID if macOS
   asks.

<table>
  <tr>
    <th>1. Click Done</th>
    <th>2. Click Open Anyway in Settings</th>
    <th>3. Click Open Anyway again</th>
  </tr>
  <tr>
    <td valign="top"><img src="../assets/install/macos-1-not-opened.png" width="200" alt="The macOS message 'Vayun Not Opened', with the buttons Move to Trash and Done."></td>
    <td valign="top"><img src="../assets/install/macos-2-open-anyway.png" width="370" alt="The Security section of Privacy & Security in System Settings, with an Open Anyway button next to 'Vayun was blocked to protect your Mac'."></td>
    <td valign="top"><img src="../assets/install/macos-3-confirm.png" width="200" alt="The macOS message 'Open Vayun?', with the buttons Move to Trash, Open Anyway and Done."></td>
  </tr>
</table>

Settings shows **Open Anyway** for about an hour after macOS blocks the app. If the button is missing, open Vayun
again and return to that page. macOS may ask again after you install a new version.

### Windows SmartScreen

SmartScreen warns when you run the installer because it is unsigned. Choose **More info**, then **Run anyway**. If
Windows blocks Vayun and shows no **Run anyway**, see [Smart App Control](#smart-app-control-on-windows).

### Smart App Control on Windows

Smart App Control is a Windows 11 feature, separate from SmartScreen. It may block Vayun because the app is not
signed yet. It has no **Run anyway** button and no exception for a single app.

- **Keep it on** if you are unsure. Vayun may stay blocked on this PC until a signed release is available.
- **Turning it off** removes its protection for every app on the PC. The setting is in **Settings → Windows Security →
  App & browser control → Smart App Control**. First check the installer against `SHA256SUMS` as described under
  [Download](../README.md#download), and read [Microsoft's FAQ](https://support.microsoft.com/en-us/windows/smart-app-control-frequently-asked-questions-285ea03d-fa88-4d56-882e-6698afdb7003).
  Turning it on again may require resetting Windows.

## Updates

Only if you enable update checks, at launch and once a day after, Vayun asks GitHub for the latest
[release](https://github.com/jirawatp/Vayun/releases). When it is newer than the version you run, the
tray menu shows **Update available: vX.Y.Z** and Settings → Updates shows a Download button. Both open the
installer for your system in the browser, or the release page if that installer is missing. Vayun never
installs anything itself: download the new version and install it as you did the first one. Turn the check off
in Settings → Updates → *Check for updates*.

What stays on Windows after you uninstall Vayun: [Privacy](privacy.md#files-vayun-keeps-on-your-computer).

## Run from source

For all platforms, use a recent Node.js 22 release (22.12 or later in the 22.x line) to match CI.
Use the `vayun/preview` branch. **Demo** plays a scripted export without a model key or real desktop actions.
On macOS and Linux, `scripts/start.sh --demo` sets `VAYUN_FAKE=1` and skips the welcome window.
Choose **Open Vayun** from the menu bar or tray. The first run installs development dependencies.

The microphone and [cloud voice](live-voice.md) start off. Saving a Gemini key does not select a voice
or start listening. A cloud voice you explicitly enable and leave on may resume when you open the bar
for a real task. Review [Privacy](privacy.md) before leaving Demo.

### macOS

```bash
git clone --branch vayun/preview https://github.com/jirawatp/Vayun.git && cd Vayun
scripts/start.sh --demo
```

The default shortcut is **⌥Space**. Demo needs no Accessibility or Screen Recording permission.
To configure a real task later, quit Vayun, restart without `--demo` and choose a
[model](models.md) under **Settings → Models**. Review the permissions for **Jiuwen CUA** under
**Permissions and key…** in the menu bar. This helper reads the screen and controls your apps.

You need [uv](https://docs.astral.sh/uv/), [Rust](https://rustup.rs), [Node.js](https://nodejs.org) and the
Command Line Tools (`xcode-select --install`). `start.sh` says which one is missing.

### Windows

For a first run, use the [PowerShell quick start](../README.md#quick-start) or build a
[Windows Demo preview without the native driver](building.md#windows-demo-preview).
With `VAYUN_FAKE=1`, Vayun skips the welcome window. Click the Vayun icon in the Windows system tray
or right-click it and choose **Open Vayun**. Check the hidden icons beside the clock if needed.
**Alt+Space** and **Ctrl+Shift+Space** also open the panel with the default shortcuts.

For a full setup, quit Vayun and use a fresh PowerShell window without `VAYUN_FAKE`.
Open **Setup and keys…** from the tray if you decide to configure a [model](models.md).
An environment variable takes precedence over a key stored in the app.

You need Windows x64 with .NET Framework 4.8 (the agent's Windows driver is compiled with its C# compiler),
[uv](https://docs.astral.sh/uv/), [Rust](https://rustup.rs), [Node.js](https://nodejs.org), Git and the Visual
Studio C++ Build Tools. In PowerShell:

```powershell
git clone --branch vayun/preview https://github.com/jirawatp/Vayun.git
Set-Location Vayun
Set-ExecutionPolicy -Scope Process Bypass -Force
scripts\build-exe.ps1 -Install
```

`build-exe.ps1 -Install` builds the agent and the setup `.exe`, then installs it for the current user.
If you already run the bridge from a source checkout, run `scripts\setup-agent.ps1` again after this driver
upgrade to rebuild the Windows helper.
`Set-ExecutionPolicy -Scope Process Bypass -Force` lets this PowerShell window run the script. SmartScreen warns
on first run because the installer is unsigned. Choose More info → Run anyway. [Smart App Control](#smart-app-control-on-windows)
may also block an app you build yourself, because it is unsigned.

### Linux

Vayun needs an X11 session. On Wayland the agent can read apps, but it can't take screenshots, click or
type. `start.sh` warns when the session is Wayland. Pick an X11 session, such as "GNOME on Xorg" or
"Plasma (X11)", at the login screen.

You need [uv](https://docs.astral.sh/uv/), [Rust](https://rustup.rs), [Node.js](https://nodejs.org), Git and the
packages in `scripts/linux-packages.txt`. On Debian or Ubuntu:

```bash
git clone --branch vayun/preview https://github.com/jirawatp/Vayun.git && cd Vayun
sudo apt install $(cat scripts/linux-packages.txt)
scripts/start.sh --demo
```

Press **Ctrl+Shift+Space** to open the panel. For details on the overlay, voice and Guide mode, see
[Vayun on Linux](linux.md).
