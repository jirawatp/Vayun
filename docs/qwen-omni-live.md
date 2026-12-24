# Qwen Omni Live feasibility · 2026-12-20

## 目标与完成条件

在 #236 上验证中英文开口切音、停手、改令与完成，并为任务 A 提供无语音也能以文字和画面启动的唯一大脑。第 0 步发现后一个条件有缺口，当前语音入口不送屏幕，后端实现了语音回合内的 frame 方法。

## 当前待验收版本与绑定

分支 `codex/qwen-omni-live`，共同起点 `33b2afb56627944d5b8da4828ff6a25f08bbdc9a`。当前 C 产品 71c8e6e 的 Qwen 中英文 Python、Native 各一次通过。前版 9bd9353 为同版本双模型对照。Qwen 与 Gemini 均已付费运行中文和英文原生合成回放，各语言各一次通过。Gemini 对照时 HEAD bf77a26 与 9bd9353 仅文档不同。Python、原生、离线脚本及修复前样本分列。未使用麦克风、扬声器、真实桌面或截图。

## 有效证据与失效条件

2026-12-20 查阅 [百炼型号卡](https://help.aliyun.com/zh/model-studio/qwen3-8-omni-flash-realtime)、[接入指南](https://help.aliyun.com/zh/model-studio/realtime)、[国际站接入限制](https://www.alibabacloud.com/help/en/model-studio/omni-realtime-api)、[客户端事件](https://help.aliyun.com/zh/model-studio/client-events)、[服务端事件](https://help.aliyun.com/zh/model-studio/server-events)和[音色表](https://help.aliyun.com/zh/model-studio/omni-voice-list)。协议或价格更新后应复核。

| 项目 | 官方规格与接入影响 |
| --- | --- |
| 型号 | `qwen3.8-omni-flash-realtime`。未见另列的日期快照。北京和新加坡各用当地业务空间与相应 API Key。 |
| 双工 | WebSocket 可关服务端 VAD，客户端提交音频并请求回复。支持 response.cancel。本地立即切音、停手仍由 #236 控制。 |
| 音频 | 输入 16 kHz 单声道 PCM16 小端，输出 24 kHz PCM。支持普通话与英语，默认 Tina。输入转写配置指定 qwen3-asr-flash-realtime，工具由 Omni 自身决定。 |
| 工具 | 支持自定义函数。接收 response.function_call_arguments.done，以 function_call_output 回传。另发 response.create 才请求续答。无需远程 MCP。 |
| 图像 | JPEG 经 Base64 后至多 256 KB，建议 1 fps、480p 或 720p，最大 1080p。必须先追加音频，图像随音频 commit。 |
| 会话 | 最长 120 分钟。音频历史 100 轮且累计至多 600 秒，视频历史 50 轮且累计至多 240 秒。输入上限 196608 tokens。 |

**关键缺口**：任务 A 第 3 节要求无语音文字任务加画面。WebSocket 的第一张图片要求先发音频。客户端事件表没有独立提交图片或普通文本消息的文档路径。WebRTC 视频轨支持画面，但仅 VAD 模式，未证实能手动启动静默文字任务。不能靠发送静音、将用户输入拼入系统指令或另一个云模型绕过。现有 LiveBackend 约定只送用户实际说话时的音频。

按型号卡人民币每百万 token 的价格，北京音频入/出 6/12，文本与图像入 1.5，文本出 4.5。新加坡分别为 6.781/13.636、1.677、5.104。首轮两段纯语音回放若每段累计输入音频 30 秒、输出 10 秒、文本入 10000、文本出 1000 tokens，按音频每秒入 7、出 12.5 tokens，合计约北京 0.045 元或新加坡 0.050 元。历史按请求重复计价。此估算不含图片、额外转写费用或重试，不能作为硬上限。Ledger 采用[国际站美元价](https://www.alibabacloud.com/help/en/model-studio/qwen3-8-omni-flash-realtime)，北京文本入、音频入、文本出、音频出每百万分别为 $0.212、$0.848、$0.636、$1.696。上述输入每段约 $0.0032，实际以账户账单为准。

[官方发布](https://qwen.ai/blog?id=qwen3.8-omni-flash)与[官方模型目录](https://huggingface.co/Qwen/models?search=Qwen3.8-Omni)未查到同版实时模型可下载权重和推理配置。无法给出可信最低显存或认定 GB10 可部署。未运行 GPU。

复用 #236 dca41f6 的 duplex-mac-verify 历史记录，Gemini 六次流回放三次出声，一次完成，中文成功轮切掉 402 ms 排队音频，花费 0.010 美元。该数字不是切音延迟。新版本实测另列如下。

| 版本与输入 | 出声与打断 | 停手、改令与完成 | 费用 |
| --- | --- | --- | --- |
| Gemini dca41f6 历史真实流 | 3/6 出声，中文成功轮切掉 402 ms | 1/6 完成 | $0.010 |
| Qwen c38cdac 中文脚本 | 首帧到启动 966 ms，第二段开始到切音 198 ms，切掉 801 ms | held=1，961 ms 接纳，changed、done | $0 |
| Qwen c38cdac 英文脚本 | 首帧到启动 963 ms，第二段开始到切音 197 ms，切掉 802 ms | held=1，963 ms 接纳，changed、done | $0 |

脚本经原生回放、控制器、桥接和模拟服务端事件，使用固定 PCM 块和预置转写，第二段含 160 ms 前导静音。计时包含静音。两种测试不能直接比较模型速度或成功率。脚本未测真实识别、网络、模型调用、扬声器或真实桌面执行。

### 同批音频对照

f589f14 干净源码，Python 3.12.13，sherpa-onnx 2.0.4，NumPy 2.5.5，websockets 17.4，Pillow 13.0.0。macOS say 输出 16 kHz 单声道 PCM16。Tingting「现在读到第几行了？请说给我听。」「改成读第二行。」以及 Samantha “Which row are you reading now? Please tell me out loud.” “Read the second row instead.”。按此顺序的 SHA-256 如下。

```
d9571f4761af32a2443041d1f4e1ea2e02c4ff09a1c82d847b6b6c636040d107
bc9b7d8d80ecb4c68e74ea7b6437c3975cc7809081567ebf42bbf204e7cbdea1
1f48885f40eed795f81b6a76451cdaecfd6722a04923b5ddc4670b982c709545
b8588af8caaf643f88d35eb80f9ba345924b2e35e10546ab74f78993d69df460
```

以本地 build/compare.py 包装 `qa/replay/duplex_stream.py build/{lang}-first.wav build/{lang}-second.wav --backend gemini --cap .04`，仅记录事件类型、时间、用量和结果。Redactor 脱敏后检查无密钥。build/comparison-{zh,en}.log 记录 gemini-4-live 两次真实 Python 回放。模拟行读取，未用真实设备。两次退出码 0，held、interrupted、taken 和 changed 均为真。

| 输入 | 首次音频距包装器开始 | 被切队列 | 进程总耗时 | 收到用量折算 |
| --- | --- | --- | --- | --- |
| zh | 6.438 s | 353 ms | 10.503 s | $0.01224825 |
| en | 4.900 s | 561 ms | 8.851 s | $0.00827250 |

两轮末次续答在关闭前仍有音频，未收到对应最终用量。已报合计 $0.02052075 不代表最终费用。该 Python 对照未重复，后续 Native 为单独授权。

隔离 Rust 探针通过实际 backend.rs 的 Invocation::command 启动 Python，使用占位变量和 -B -s -E，只有 Qwen 配置时 _live_voice 返回工厂，Demo 返回 None。app.rs 仅对主模型额外查登录 shell 和钥匙串。Qwen 三个变量必须在应用启动环境中，未测试图形界面启动。

### Qwen 真实 Python 对照

93796df，沿用上表四个 WAV（逐个核对哈希）、Python 依赖、合成行读取与 --cap .04。北京 qwen3.8-omni-flash-realtime，build/qcompare.py 只在回放子进程配置凭据，监听事件类型与 usage 字段。Redactor 清理后检查不含密钥、业务空间标识或地址，按白名单保留事件时间和结果。无真实桌面、麦克风和扬声器。两次退出码均为 1，均未完成改令。

| 输入 | 首个转写 / 首音频 | 打断和停手 | 工具与改令 | 进程总耗时 | 用量折算 |
| --- | --- | --- | --- | --- | --- |
| zh | 6.044 s / 未出声 | 无法触发第二段 | 6.321 s 请求 start_task，被拒 | 35.448 s | $0.00036888 |
| en | 7.086 / 7.520 s | 切掉 507 ms，held | 12.162 s 收到第二次转写，随后语音回答，未调 steer | 35.467 s | $0.001058516 |

build/qwen-zh.log 和 build/qwen-en.log 分别有 1、2 次 response.done，均带输入输出用量，合计 $0.001427396，未核对账户账单。两次都没走到 0.9 判断，不能归因于相似度。模型未收到已有任务的上下文可能影响选择，尚无因果证据。英文切掉的是本机排队音频，不能证明远端取消生效。

原生测试另准备 Tingting「读一下表格的第一行。」和 Samantha “Read the first row of the table.”。本地 build/native_prepare.py 已离线检查三段 WAV 并映射为 start.wav、first.wav 和 change.wav。实际运行需设置 VAYUN_LIVE_BACKEND=qwen 并取消 VAYUN_QA_QWEN_SCRIPT。该版本只运行 Python 路径。

### 逐轮状态版本 a4f5569

北京真实 Qwen，沿用上表音频与依赖。每个组合仅运行一次，未改变 0.9 判断。Python 预先通过文字启动任务，Native 增加模型亲自接收启动指令的语音回合。两条路径的对话历史不同，不能把差异归因于 Rust、状态提示或任一单一因素。

| 路径 | 首帧至启动 | 改令开始至切音 / 被切队列 | 改令至接纳 | 结果 | 总耗时 | 美元估算 |
| --- | --- | --- | --- | --- | --- | --- |
| Python zh | 文字启动 | 无出声 | 无 | start_task 被拒，失败 | 35.334 s | 0.000365488 |
| Python en | 文字启动 | 未测 / 184 ms | 无 | 已停手，两次状态回执，未调 steer，失败 | 35.310 s | 0.00087768 |
| Native zh | 5922 ms | 123 / 196 ms | 5979 ms | 停手一次，steer 接纳，22.90 s 完成 | 24.296 s | 约 0.0013 |
| Native en | 5616 ms | 122 / 197 ms | 5948 ms | 停手一次，steer 接纳，23.11 s 完成 | 24.479 s | 约 0.0012 |

本段约 $0.00374。Python 各 1、2 次用量，Native 每项均有 3 次状态回执和 3 次用量，金额取桥接四位小数显示。两次 Native 都走过 start_task、暂停、切音、voice_steer、follow_up、taken、恢复、连续五次只读第二行、done 和关闭，退出码 0。一次通过无法证明稳定性。没有实体麦克风、扬声器、截图或真实桌面操作。

本地 build/state.py 和 build/nrun.py 分别生成 build/state-{zh,en}.log、build/nstate-{zh,en}.log。后者运行 duplex_native_replay --ignored --nocapture，复用 c38cdac 未改变的 Rust 测试二进制，SHA-256 为 `7b594a36f1a038965c80779884ed1d79b2b8207834005fb790a26fe0d190e45e`，桥接运行 a4f5569。仅 Python 回放进程注入凭据，Rust 和 Node 不带密钥。输出经 Redactor、敏感值校验及字段白名单后保留。额外启动 WAV 的 SHA-256 如下。

- 中文 `b5635a1d37ae4934d00e80743d10a624f93fc21575eea431bca9ef83438d4cda`
- 英文 `2fd317b2879487e52185f19d49e33d62688245f89bdf2186e997eb2b95844a3a`

### 工具筛选与关闭时限

a4f5569 首次连接时一律暴露五个工具，音频 commit 后才更新指令。回执只确认状态文字，不能证明工具列表生效。[官方客户端事件表](https://help.aliyun.com/zh/model-studio/client-events)将工具定义列在 tools[].function 下。旧版平铺定义能触发部分真实调用，但新增结构测试在旧版报 KeyError。

候选在打开会话时读取任务状态，语音开始前及请求回复前重新检查，状态变化才重发完整指令与嵌套工具定义。运行中只提供 stop、pause、resume、steer，空闲只提供 start_task。实际执行仍受本地权限、转写、任务代次和 0.9 判断约束。离线运行中 → 空闲 → 运行中测试核对了音频前的出站内容。144 项相关测试和中英文脚本回放通过。下表是后续实测，各行只适用于所列版本。

北京 Qwen，同批 WAV、依赖、Rust 二进制和权限。build/scoped.py、build/nscope.py 记录至 build/scoped-{zh,en}.log、build/nscope-{zh,en}.log。两次 Python 的 session.updated 均回显 running 及四个嵌套函数。两次 Native 都核对空闲时仅 start_task，运行时四个工具。保留工具集合是否匹配的布尔值，未记录原始回执。每次均有两份（Python）或三份（Native）用量。本段合计约 $0.00408。

| 源码与测试 | 切音延迟 / 被切队列 | 改令与完成 | 进程结果 | 美元估算 |
| --- | --- | --- | --- | --- |
| 7ff3b02 Python zh | 未测 / 200 ms | held、taken、changed、done | 0，16.000 s | 0.000822136 |
| 7ff3b02 Python en | 未测 / 2060 ms | held、taken、changed、done | 0，11.887 s | 0.000855208 |
| 7ff3b02 Native zh | 99 / 220 ms | 5791 ms 接纳，22.38 s done | **101，25.405 s，失败** | 约 0.0012 |
| 9bd9353 Native en | 160 / 159 ms | 7614 ms 接纳，31.08 s done | 0，31.469 s | 约 0.0012 |

所有改令均走原 LiveVoice._apply 的 same_words 0.9 判断（2026-12-21 起已移除：语音路径直接执行用户原话）。中文 Native 在 done 后 2.88 秒才收到关闭事件。脱敏记录没有保留异常堆栈，无法确证原始退出原因。离线让脚本服务端关闭延迟 2.88 秒，复现 Rust 25 帧队列溢出和 ENDED 断言失败（build/delay-test.log）。9bd9353 将关闭等待限制在 250 ms，超时中止连接，同一离线反例通过且观察到 transport aborted（build/delay-confirm.log）。145 项 Python 相关测试通过。9bd9353 只改关闭和测试，复用 7ff3b02 的 Python 任务行为证据，未重验 Python 退出。中文真实 Native 另见下表。a4f5569 的原生双通过仍为独立历史结果。

### 交付样本与计数

本次实际进行了付费云模型回放。交付代码 9bd9353，中文复验时 HEAD d02bb9c 仅增加文档，Rust 二进制和中文三段 WAV 哈希与修复前一致。英文先收到三份正常用量，随后只追加一次中文，桥接上限 $0.05。build/nfinal.py 在 Python 子进程按响应统计出声次数，build/nfinal-zh.log 经脱敏及白名单检查。中文复验收到三份用量，约 $0.0011，连同前一段约 $0.00518。未核对最终账单。

| 样本 | 输入语音段 / 工具调用 / 出声回合 | 首帧至启动 | 切音延迟 / 被切音频 | 改令至接纳 | 完成与退出 |
| --- | --- | --- | --- | --- | --- |
| Gemini f589f14 Python 中文 | 2 / 2 / 2 | 文字启动 | 未测 / 353 ms | 未测 | 改行，退出 0 |
| Gemini f589f14 Python 英文 | 2 / 1 / 2 | 文字启动 | 未测 / 561 ms | 未测 | 改行，退出 0 |
| Gemini 9bd9353 Native 中文 | 3 / 3 / 2 | 3062 ms | 101 / 298 ms | 2897 ms | 13.13 s done，13.305 s 退出 0 |
| Gemini 9bd9353 Native 英文 | 3 / 3 / 2 | 2389 ms | 119 / 400 ms | 2776 ms | 11.97 s done，12.143 s 退出 0 |
| Qwen 7ff3b02 Python 中文，复用 | 2 / 1 / 1 | 文字启动 | 未测 / 200 ms | 未测 | done，原版本退出 0 |
| Qwen 7ff3b02 Python 英文，复用 | 2 / 1 / 2 | 文字启动 | 未测 / 2060 ms | 未测 | done，原版本退出 0 |
| Qwen 7ff3b02 Native 中文，修复前 | 3 / 至少 2 / 至少 1 | 6287 ms | 99 / 220 ms | 5791 ms | 22.38 s done，退出 101 |
| Qwen 9bd9353 Native 中文，复验 | 3 / 2 / 1 | 6931 ms | 101 / 218 ms | 8474 ms | 25.12 s done，25.521 s 退出 0 |
| Qwen 9bd9353 Native 英文 | 3 / 至少 2 / 至少 1 | 10139 ms | 160 / 159 ms | 7614 ms | 31.08 s done，31.469 s 退出 0 |

Python 按 turn_done 分隔音频事件，计入关闭前未结束的出声回合，调用次数包括未执行的请求。旧原生日志只能从两次成功意图和切音确认下限。新中文日志直接统计调用事件及含音频的响应。原生两种语言均暂停一次、接纳改令、完成第二行读取并关闭。中文复验无溢出或断言失败。Python 与 Native 启动方式、计时起点和语音段数不同，不能直接比较延迟。

同口径原生对照使用同一 Rust 二进制、每种语言相同三段 WAV、模拟 Rows、同一桥接及控制器。build/gemnative.py 选择 VAYUN_LIVE_BACKEND=gemini，直接连接 gemini-4-live，未接任务 A 大脑。仅 Mac 本地 Python 进程读取凭据，输出经 Redactor 和字段白名单检查。build/gemnative-zh.log 和 build/gemnative-en.log 均记录一次暂停、三次模型工具调用，其中一次被桥接丢弃，start_task 和 steer 各成功执行一次。按 turn_done 分隔出声回合。中英文分别收到五份用量，对应五次回复结束，估算 $0.01926450 和 $0.02102625，合计 $0.04029075。每次启用 $0.05 停机线，另各留 $0.05 末次费用余量，预留不计入已报用量。未补跑。

这组样本中 Gemini 首帧至启动和改令接纳耗时均较短。中文两者切音均为 101 ms，英文 Gemini 119 ms、Qwen 160 ms。切音延迟从输入改令首帧开始计时，被切队列长度取决于当时排队的音频。每项仅一次，不能估计稳定性或归纳常规速度。

### 71c8e6e 跨轮修复后付费复验

代码 71c8e6eb1ca9151a9a8347d7baeaa05e6fa3214e，运行 HEAD 665eae3 仅多文档。复用并核验上述六个 WAV 和 Rust 二进制 SHA-256。北京 Qwen、模拟 Rows，原生由语音启动，Python 由文字启动。整合版 578564e 的 live_voice.py、duplex_native.rs 和控制器等另有改动，本表不作为其验收。四项按表中顺序各一次，均停手、切音、接纳改令、完成第二行并退出 0。原生各暂停一次，无溢出或断言失败。

| 路径 | 输入段 / 工具调用 / 出声回合 | 首帧至启动 | 切音延迟 / 被切队列 | 改令接纳耗时 | 进程总耗时 | 用量份数 / 美元估算 |
| --- | --- | --- | --- | --- | --- | --- |
| Python 中文 | 2 / 1 / 1 | 文字启动 | 未测 / 204 ms | 未测 | 10.217 s | 2 / 0.000765320 |
| Python 英文 | 2 / 1 / 1 | 文字启动 | 未测 / 207 ms | 未测 | 14.927 s | 2 / 0.000772104 |
| Native 中文 | 3 / 2 / 1 | 4323 ms | 99 / 220 ms | 3519 ms | 16.558 s | 3 / 0.001203948 |
| Native 英文 | 3 / 2 / 1 | 2874 ms | 143 / 816 ms | 2713 ms | 13.222 s | 3 / 0.001167060 |

本地 build/p71.py 与 build/n71.py 各执行 zh、en。凭据只进入本地 Python 进程，按白名单保留脱敏指标。每轮核查用量后才开下一轮，十份用量合计 $0.003908432，低于 $0.01 停开线。两次 Python 均确认 running 工具集合，原生均确认 idle 和 running 工具集合，实际调用均成功。原生 done 分别在 16.17 s、12.85 s。这里只验证正常场景，迟到转写的特定时序由离线反例覆盖。

本地记录 SHA-256 按上表顺序列出。

```
c4dbcc22a4c9387c9ee7418c1dba7e6b599b179384ed3b2551f475ac0496f07f  build/p71-zh.log
3f50aa5bb96e02e7964b409cdb0cde2054eff810574ef08ad17b30a3d3334f2e  build/p71-en.log
d5c6b264b88e7b4bfab7bd3217e4101483a0230cd8c736d3b85d5a4960e8fc8d  build/n71-zh.log
136723d29004ca4bf96b0d8806a90500b4d146639afefcc99c8cd694e26cd32d  build/n71-en.log
```

## 下一动作

付费对照和复验已结束。旧版本在用户再次开口、暂停词仍在本地检测、远端取消尚未发出时，可能把上一轮转写拼入新轮。反例在 e630229 收到 old speech，修复后只接受属于当前已提交轮次的 Qwen 转写。Gemini 仍允许边说边转写。该变更影响交叠转写，旧模型实测不能证明新版本在该时序下的表现。

C 的文字预启动由 Session 处理，不是 Qwen 静默文字输入。生产语音入口没有调用 LiveVoice.frame 的调度器，未向 Qwen 发送真实屏幕。只读检查 A 的 dfe083d，画面由 realtime_brain.py 的 send_picture 发送，调用方可能把被后端丢弃的图片视为已发送。整合时须在面板和后端启流前拒绝 Qwen 与静默大脑组合，不能隐式改用 Gemini。A 和 C 共同修改 README.md、__main__.py、live_voice.py、session.py、qa/replay/duplex_native.rs。C 的新修复仅在共用 live_voice.py 的 heard 分支增加检查，合并时保留 A 的其他事件分支。

a4f5569 在每次 response.create 前通过 session.update 完整替换指令，附加本地任务状态 idle 或 running。客户端事件表仅列出 response.create 的类型与事件标识，逐轮指令不放在该事件。转写、任务文字、状态备注和历史均不拼入系统指令。当前共同起点没有大脑开关。

## 授权与待决

本地进程设置 `DASHSCOPE_API_KEY`、`DASHSCOPE_WORKSPACE_ID` 和 `DASHSCOPE_REGION`，本次指定 cn-beijing。另支持 ap-southeast-1。连接模板为
`wss://{WorkspaceId}.{region}.maas.aliyuncs.com/api-ws/v1/realtime?model=qwen3.8-omni-flash-realtime`。
密钥只进 Authorization 请求头。面板默认关闭，默认提供商 Gemini，缺配置时拒绝启动。独立入口 realtime_backend.create_backend(env) 读取 VAYUN_LIVE_BACKEND。tool_result 静默，respond 请求续答。task 拒绝无声启动，context 和 note 不发送。只在已发语音且仍获准时立即发一帧，不排队。取消后忽略旧回复，晚于 response.done 的转写丢弃，可能导致该轮改令失败。

## 本次执行检查

- 71c8e6e 在 bridge 下执行 python -m pytest -q tests/test_live_qwen.py tests/test_live_voice*.py tests/test_local_words.py，214 项通过。新增反例覆盖旧转写、新轮正常转写、Private 停流和迟到调用。双语 duplex_stream.py --fake 均通过。未使用设备、凭据或云模型。

- 实际付费共 19 次合成回放。Qwen 15 次，含首次 Python 两次、逐轮状态版本四次、工具筛选与关闭修复四次、中文复验一次及跨轮修复后四次。Gemini 四次，Python、Native 各两次。Qwen 已报约 $0.01426，Gemini 已报约 $0.06081，合计约 $0.07507。包含失败样本，部分 Native 金额按四位小数显示。Gemini Python 两次末段缺账，未核账户账单，不作为最终扣费。
- 9bd9353 的原生交付样本为两模型各两种语言，共四次通过。Python 仅复用此前适用路径。后续 71c8e6e 只复测 Qwen，四项通过。

- a4f5569 执行 python -m pytest -q tests/test_live_qwen.py tests/test_live_voice*.py，143 通过，含 idle → running → idle 与取消、晚到调用和转写反例。以下复用 c38cdac 离线记录。
- tsc --noEmit 通过，vitest run --no-cache 22 文件 753 项通过。
- bridge 下 Python 3.12 执行 `python -m pytest -q -rs tests/test_live_qwen.py tests/test_live_voice*.py tests/test_protocol.py tests/test_model_config.py`，254 通过，13 项因缺 openjiuwen 跳过。
- `python qa/replay/duplex_stream.py --fake --language zh` 和 en 均 interrupted、held、taken、changed。
- src-tauri 下分别设 LANG_CODE 为 zh 和 en，执行 `env -i HOME="$HOME" PATH="$PATH" VAYUN_QA_QWEN_SCRIPT="$LANG_CODE" cargo test --offline --lib duplex_native_replay -- --ignored --nocapture`。两轮各 1 通过，319 项过滤。记录见本地 build/native-zh.log 和 build/native-en.log。
- 未跑 scripts/test.sh 全套、完整 Rust 套件与真实设备验收。真实模型费用见各次回放，未部署。无依据重跑、重复索要授权、错绑构建与无信息重复实验未统计。
