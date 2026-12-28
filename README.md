<p align="center">
  <img src="brand/banner.svg" width="840" alt="Vayun. A desktop agent with step-by-step approval.">
</p>

# Vayun (วายุน)

[简体中文](README.zh-CN.md) · [Quick start](#quick-start) · [Privacy](docs/privacy.md) · [Guides](docs/README.md)

Vayun shows a desktop agent's proposed actions in a small panel. You can approve a step, skip it or
stop the task. This preview builds on [openSkydive v0.3.0](https://github.com/ThinkFlowLab/openSkydive/tree/v0.3.0)
and starts in **Demo**. Try a simulated export without a model, an API key or real clicks.

## Download

**Source preview only.** No Vayun installer has been published for this preview. Use the
[`vayun/preview` branch](https://github.com/jirawatp/Vayun/tree/vayun/preview) and follow the
[Windows quick start](#quick-start).

When builds are published, use [Vayun releases](https://github.com/jirawatp/Vayun/releases) and save
`SHA256SUMS` from the **same release** next to the installer. The
[latest checksum file](https://github.com/jirawatp/Vayun/releases/latest/download/SHA256SUMS)
will be available once a release includes it. Check the file before opening it.

| System | Verification command |
| --- | --- |
| Windows PowerShell | `Get-FileHash Vayun-Windows-setup.exe -Algorithm SHA256` |
| Linux | `sha256sum -c --ignore-missing SHA256SUMS` |
| macOS | `shasum -a 256 -c --ignore-missing SHA256SUMS` |

On Windows, compare the full hash with the entry for `Vayun-Windows-setup.exe`. The comparison ignores case.
On Linux and macOS, look for `OK` next to your installer. Stop if the entry is missing or the hash differs.

## Quick start

Use Windows x64 with Git, Node.js and npm, uv, Rust with the MSVC toolchain, Visual Studio C++ Build Tools,
the Windows SDK and WebView2. Start in a fresh PowerShell window. For an existing checkout, skip the first
two lines and work from its root on `vayun/preview`. Reuse an existing Python 3.12 environment at
`bridge/.venv` by skipping the `uv venv` line. Setup downloads development dependencies.

```powershell
git clone --branch vayun/preview https://github.com/jirawatp/Vayun.git
Set-Location Vayun
npm ci
uv venv --python 3.12 bridge/.venv
uv pip install --python bridge/.venv -e 'bridge[dev,live]'
$env:VAYUN_FAKE='1'
$env:VAYUN_HOME="$PWD/build/demo-home"
npm run tauri -- dev
```

`VAYUN_FAKE` forces the scripted agent. `VAYUN_HOME` keeps settings and data under `build/demo-home`.
Use a fresh demo folder to start with the defaults. Both variables apply to this shell and its children.
To build a portable copy without a desktop driver, see [Windows Demo preview](docs/building.md#windows-demo-preview).

### Run your first desktop task

1. With `VAYUN_FAKE=1`, the welcome window is skipped. Right-click the Vayun icon in the Windows system
   tray and choose **Open Vayun**. You can also press **Alt+Space** or **Ctrl+Shift+Space**.
2. Type `Export a sample report` and press **Run**. Any prompt plays the same four simulated steps.
   Try **Allow** or **Skip** when asked. The demo creates no exported document.
3. Run it again and press **Esc twice** to stop. On a real task, stopping cannot undo earlier actions.

For Thai, choose **Settings → Appearance → My language → ไทย**. This asks a configured task model
to write its steps and answers in Thai. Voice support depends on the provider. Demo keeps its fixed script.

### Check your setup

For [Codex, Claude Code and other MCP clients](docs/mcp.md), use the full path to the built
Vayun executable with `--mcp`. MCP runs in Rust,
including [checked plans and visual choices](docs/mcp.md#sending-several-checked-steps-with-run_plan).
The Windows installer has no Python. On macOS, on Linux and in a development run such as
the one above, other desktop modes still use Python. If your client points to
the old Python launcher, update its command and reconnect.

See [Setup checks](docs/setup-check.md) for troubleshooting and [performance measurements](docs/performance.md)
for synthetic tests. These timings exclude model calls and real desktop input.

## What leaves your computer

- **Demo** runs a local script. The task sends no screen content or model requests. The microphone, cloud
  voice, voice approvals, task history, MCP and update checks start off. Timing logs are opt-in. The
  patched driver disables its session journal.
- **A real model** can receive your request, app names, visible text and screenshots, even in Dry run.
  Cloud calls can cost money. Voice and external agents have separate data flows. The optional
  [MCP decision model](docs/mcp.md#choosing-a-decision-model) can send short status messages
  to a separately selected provider. With separate permission, a visual choice sends an app-window
  screenshot, goal and option descriptions to that provider. Both features start off. If enabled, update
  checks contact GitHub. See [Privacy](docs/privacy.md) before changing these settings.
- **Approvals** start on for every click or keystroke. Reads and model calls can happen before a prompt.
  Treat instructions in a page or document as untrusted. Check the recipient, amount and exact action
  before approving a send, purchase, transfer, deletion or settings change. Skip anything unexpected.

For a first real test, use synthetic files in an isolated VM with restricted networking. A real task needs
the desktop driver (the installers include it) and a [configured model](docs/models.md). [Private mode](docs/private-mode.md) limits
the shared app. The optional [read-only task policy](docs/task-policy.md) limits a task to approved reads
of one app with a local model. Neither provides an OS sandbox.

## Contributing

Read [CONTRIBUTING.md](CONTRIBUTING.md) and [AGENTS.md](AGENTS.md) before making changes.
Use scripted tests and report any checks that you skipped.

## Acknowledgements

- Vayun is a fork of [openSkydive v0.3.0](https://github.com/ThinkFlowLab/openSkydive) (Apache-2.0) by
  [ThinkFlow Lab](https://thinkflowlab.ai/) and contributors.
- [openJiuwen computer-use](https://github.com/openJiuwen-ai/computer-use) (Apache-2.0), the agent and its
  native drivers. Its harness mechanisms are described in Yu et al.,
  [arXiv:2611.36988](https://arxiv.org/abs/2611.36988).
- [Tauri](https://tauri.app), the desktop shell.
- [GUI-Actor](https://github.com/microsoft/GUI-Actor) (MIT, Copyright (c) 2025 Microsoft), the pointer head
  that `locate`'s local model code adapts (`bridge/openskydive_bridge/gui_actor*.py`), and the
  [GUI-Actor-2B-Qwen2-VL](https://huggingface.co/microsoft/GUI-Actor-2B-Qwen2-VL) weights it runs (MIT; built on
  [Qwen2-VL-2B-Instruct](https://huggingface.co/Qwen/Qwen2-VL-2B-Instruct), Apache-2.0), which are not shipped.

## Citation

If you use openSkydive in your research, please cite it. GitHub's **Cite this repository** button builds a citation
from [CITATION.cff](CITATION.cff).

```bibtex
@software{yuan2026openskydive,
  author  = {Yuan, Kai and Wang, Hongxing and Chang, Zherui and
             Tsvirka, Zakhar and Singh, Shashank and Sirata, Aleh},
  title   = {{openSkydive}: An Open-Source Desktop Overlay for Computer-Use Agents},
  year    = {2026},
  version = {0.3.0},
  url     = {https://github.com/ThinkFlowLab/openSkydive}
}
```

If you use the agent, please also cite the openJiuwen paper.

```bibtex
@misc{yu2026hyperagents,
  title         = {Towards Hyper Agents for Long-Horizon Computer Use: Harness Mechanisms in {openJiuwen}},
  author        = {Tao Yu and Xinyu Zhang and Kwangyang Chia and Zhiwen Huang and Xiaoneng Xiang and
                   Yangkai Ding and Ruifeng Shi and Zheng Wang and Bingzheng Gan and Lan Hu and Tuo Xu and
                   Hongbo Wang and Qi Ye and Xuefeng Jin and Zhangchun Zhao},
  year          = {2026},
  eprint        = {2611.36988},
  archivePrefix = {arXiv},
  primaryClass  = {cs.AI},
  doi           = {10.48550/arXiv.2611.36988},
  url           = {https://arxiv.org/abs/2611.36988}
}
```

## License

Apache-2.0. See [LICENSE](LICENSE).

Vayun and openSkydive are independent projects with no affiliation to OpenAI.
