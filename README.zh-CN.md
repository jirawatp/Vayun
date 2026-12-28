<p align="center">
  <img src="brand/banner.svg" width="840" alt="Vayun。每一步操作都可以由你确认的桌面智能体。">
</p>

# Vayun (วายุน)

[English](README.md) · [快速开始](#快速开始) · [隐私](docs/privacy.md) · [使用指南](docs/README.md)

Vayun 在一个小面板中展示桌面智能体准备执行的操作。你可以批准或跳过某一步，也可以停止任务。
这个预览版基于 [openSkydive v0.3.0](https://github.com/ThinkFlowLab/openSkydive/tree/v0.3.0)，
首次运行时默认使用 **Demo**。你可以先模拟一次导出，无需模型或 API 密钥，也不会在应用里实际点击。

## 下载

**目前仅提供源码。** 此预览版尚未发布 Vayun 安装包。请使用
[`vayun/preview` 分支](https://github.com/jirawatp/Vayun/tree/vayun/preview)，按照
[Windows 快速开始](#快速开始)运行。

将来发布安装包后，请从 [Vayun 发布页](https://github.com/jirawatp/Vayun/releases) 下载，
把**同一版本**的 `SHA256SUMS` 存到安装包所在的目录。
[最新版本的校验文件](https://github.com/jirawatp/Vayun/releases/latest/download/SHA256SUMS)
将在发布时提供。打开安装包前，请先校验文件。

| 系统 | 校验命令 |
| --- | --- |
| Windows PowerShell | `Get-FileHash Vayun-Windows-setup.exe -Algorithm SHA256` |
| Linux | `sha256sum -c --ignore-missing SHA256SUMS` |
| macOS | `shasum -a 256 -c --ignore-missing SHA256SUMS` |

在 Windows 上，将完整的哈希值与 `Vayun-Windows-setup.exe` 对应的记录进行比较，忽略字母大小写。
在 Linux 和 macOS 上，检查安装包旁是否显示 `OK`。若缺少对应记录或哈希值不符，请停止安装。

## 快速开始

使用 Windows x64，准备好 Git、Node.js 和 npm、uv、带 MSVC 工具链的 Rust、Visual Studio C++ 生成工具、
Windows SDK 和 WebView2。打开一个新的 PowerShell 窗口。已有源码时，请跳过前两行，
在 `vayun/preview` 分支的仓库根目录操作。如果 `bridge/.venv` 中已有 Python 3.12 环境，
请跳过 `uv venv` 这一行。安装开发依赖需要联网。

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

`VAYUN_FAKE` 强制使用演示脚本。`VAYUN_HOME` 将设置和数据保存在 `build/demo-home`。
使用新的演示目录即可从默认设置开始。这两个变量只影响当前终端及其子进程。
如需构建不含桌面驱动的便携版本，请参阅 [Windows Demo 预览版](docs/building.md#windows-demo-preview)。

### 运行第一个桌面任务

1. 设置 `VAYUN_FAKE=1` 后，应用会跳过欢迎窗口。右键点击 Windows 系统托盘里的 Vayun 图标，
   选择 **Open Vayun**。也可以按 **Alt+Space** 或 **Ctrl+Shift+Space** 打开面板。
2. 输入 `Export a sample report`，按 **Run**。无论输入什么，都会模拟相同的四个步骤。
   遇到确认提示时，可以试试 **Allow** 或 **Skip**。演示不会真的导出文件。
3. 再运行一次，连按两次 **Esc** 停止任务。执行真实任务时，停止操作无法撤销已经完成的步骤。

要使用泰语，请选择 **Settings → Appearance → My language → ไทย**。这会要求已配置的任务模型
用泰语编写步骤和回答。语音支持取决于服务商。Demo 仍然使用固定脚本。

### 检查安装状态

在 [Codex、Claude Code 等 MCP 客户端](docs/mcp.md)中，将命令设为编译后的 Vayun 可执行文件的完整路径，
并加上参数 `--mcp`。MCP 服务直接用 Rust 运行，包括[带检查的计划和视觉选择](docs/mcp.md#sending-several-checked-steps-with-run_plan)。
Windows 安装包不含 Python。在 macOS、Linux 以及上面这种开发运行方式下，其他桌面模式仍使用 Python。
如果客户端原来指向 Python 启动器，请更新命令后重新连接。

遇到问题时请参阅[安装检查](docs/setup-check.md)。[性能测量](docs/performance.md)使用模拟数据，
耗时不包括模型调用和真实桌面输入。

## 哪些内容会离开你的电脑

- **Demo** 运行本地脚本。演示任务不会发送屏幕内容或调用模型。麦克风、云端语音、语音审批、任务历史、
  MCP 和更新检查默认关闭。计时日志需要手动开启。打过补丁的驱动已关闭会话日志。
- **真实模型**可能收到你的请求、应用名称、可见文字和截图，即使在 Dry run 模式下也是如此。
  云端调用可能产生费用。语音和外部智能体会分别传输数据。可选的
  [MCP 决策模型](docs/mcp.md#choosing-a-decision-model) 默认关闭。启用后可将简短的状态消息发送给单独选择的服务商。
  在你另外授权后，视觉选择步骤还会发送应用窗口截图、目标和选项说明。截图共享默认关闭。
  启用更新检查后，应用会访问 GitHub。
  更改这些设置前，请先阅读[隐私说明](docs/privacy.md)。
- **逐步确认**默认开启，每次点击或按键前都会询问。读取和模型调用可能发生在提示出现之前。
  不要信任网页或文档中的指令。批准发送、购买、转账、删除或更改设置前，请核对接收人、金额和具体操作。
  如果操作不符合预期，请跳过。

首次测试真实操作时，请在限制网络访问的隔离虚拟机中使用模拟文件。真实任务需要桌面驱动（安装包已包含）和
[已配置的模型](docs/models.md)。[Private mode](docs/private-mode.md) 限制可共享的应用。
可选的[只读任务策略](docs/task-policy.md)让本地模型在单个任务中只读取一个应用内经你批准的内容。
两者都不能提供操作系统级沙箱。

## 参与贡献

修改前请阅读 [CONTRIBUTING.md](CONTRIBUTING.md) 和 [AGENTS.md](AGENTS.md)。
请使用模拟脚本测试，并说明哪些检查未运行。

## 致谢

- Vayun 基于 [ThinkFlow Lab](https://thinkflowlab.ai/) 及贡献者开发的 [openSkydive v0.3.0](https://github.com/ThinkFlowLab/openSkydive)（Apache-2.0）。
- [openJiuwen computer-use](https://github.com/openJiuwen-ai/computer-use)（Apache-2.0），智能体和它的原生驱动。它的运行框架机制见 Yu 等人的论文，[arXiv:2611.36988](https://arxiv.org/abs/2611.36988)。
- [Tauri](https://tauri.app)，桌面应用的外壳。
- [GUI-Actor](https://github.com/microsoft/GUI-Actor)（MIT，Copyright (c) 2025 Microsoft），`locate` 的本地模型代码改编了它的指针头（`bridge/openskydive_bridge/gui_actor*.py`）；以及这段代码运行的 [GUI-Actor-2B-Qwen2-VL](https://huggingface.co/microsoft/GUI-Actor-2B-Qwen2-VL) 权重（MIT；基于 [Qwen2-VL-2B-Instruct](https://huggingface.co/Qwen/Qwen2-VL-2B-Instruct)，Apache-2.0），权重不随应用提供。

## 引用

如果你在研究中使用 openSkydive，请引用它。GitHub 的 **Cite this repository** 按钮会根据 [CITATION.cff](CITATION.cff) 生成引用。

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

如果你使用了智能体，也请引用 openJiuwen 的论文。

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

## 许可证

Apache-2.0。见 [LICENSE](LICENSE)。

Vayun 和 openSkydive 都是独立项目，与 OpenAI 没有关联。
