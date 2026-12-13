# Comfy Bridge Desktop

Windows 桌面工作器，配合 AstrBot 插件 [astrbot_plugin_comfy_bridge](https://github.com/dikxingmengya/astrbot_plugin_comfy_bridge) 使用：插件在 AstrBot 进程里跑任务队列与 TLS 服务，本程序在**你自己的 Windows 电脑**上复用（或启动）本机 ComfyUI，领取任务、执行工作流，并把 PNG/JPEG 结果回传给插件。

当前版本：`0.2.4`。界面为中文，浅色/深色双主题，关窗后留在系统托盘继续工作。

![审核页（浅色）](docs/review-ui/review-0.2.2-light.png)

## 功能

- **运行状态**：本机工作器、桥接连接与 ComfyUI 状态一屏可见；一键启动/停止（停止时会清理由本程序启动的 ComfyUI）。
- **审核**：当插件开启 `enable_image_review` 时，非管理员任务会进入待审。页面列出待审图片（任务短 ID、等待时长、生成人昵称与 QQ 号/OpenID、群名/群号），右侧预览原图并用 **通过（绿）/ 驳回（红）** 两个按钮决定；驳回需要二次确认，图片会立即释放并通知原会话。
- **资产库**：已生成图片的分页列表，显示生成时的模型/档位与生成人；可查看原图与当次工作流快照。
- **配置**：桥接地址与 Bearer Token、独立的桌面审核密钥、ComfyUI 地址与启动脚本，以及生成参数（尺寸、步数、CFG、采样器、调度器、随机种子、负向词）与 ComfyUI API 工作流 JSON 导入（自动识别正向提示词节点）。
- **安全**：Token / 审核密钥只在 Rust 侧持有，页面读取只返回“是否已设置”；渲染进程受 CSP 限制；桥接地址可用自签 CA（`caCertPath`）；待审图预览走受控二进制接口，不加载公网图片链接。

## 环境要求

| 依赖 | 说明 |
| :-- | :-- |
| Windows 10/11 x64 | 需要 WebView2 运行时（Win11 自带，Win10 通常已随 Edge 安装） |
| ComfyUI | 本机已装好，或让本程序按「启动脚本」自行拉起 |
| Rust 1.77+ | 编译用（`rustup`，可选用 `x86_64-pc-windows-gnu` 或默认 MSVC 目标） |
| Node.js 20+ / npm | 编译前端与 Tauri CLI |

## 构建

```powershell
npm install
npm run build                                  # tsc --noEmit + vite build
npm run tauri -- build --bundles nsis          # 生成 NSIS 安装包
# 或在没有 MSVC 链接器的机器上用 gnu 目标：
npm run tauri -- build --target x86_64-pc-windows-gnu --bundles nsis
```

产物：`src-tauri/target/<target>/release/comfy-bridge-desktop.exe` 与 `.../release/bundle/nsis/*-setup.exe`。便携版只需把 exe 与同目录的 `WebView2Loader.dll` 一起拷走。

仓库自带的 `scripts/verify-windows-exe.ps1` 可校验 PE 子系统（必须是 Windows GUI，避免双击弹控制台）并检查 `WebView2Loader.dll` 是否跟随：

```powershell
powershell -File scripts/verify-windows-exe.ps1 -ExePath <exe> -RequireWebView2Loader
```

`scripts/generate-icons.mjs` 用于按调色板重新生成 `src-tauri/icons/*`。

## 与插件的对接

| 用途 | 接口 | 凭证 |
| :-- | :-- | :-- |
| 领取任务 | `POST /v1/claim` | 工作器 `bearer_token` |
| 心跳/进度 | `POST /v1/heartbeat`（含可选采样进度） | 工作器 `bearer_token` |
| 上传结果 | `POST /v1/complete`（multipart，仅 PNG/JPEG） | 工作器 `bearer_token` |
| 桌面审核 | `GET /v1/review/pending`、`GET /v1/review/pending/{id}/image`、`POST /v1/review/pending/{id}/decision` | **独立** `desktop_review_key` |

- 审核接口的密钥与工作器 Token 完全分开，不能互相冒用；留空则不启用桌面审核。
- 待审列表只返回任务 ID、等待时长、图片是否可用，以及展示用的 `platform`、`requester_id`、`requester_name`、`chat_type`、`group_id`、`group_name`；不含提示词、原始消息、凭证或磁盘路径。字段缺失时旧版本插件也能工作（前端按空值降级）。
- 领取任务的 `capabilities` 会声明 `anime_presets_v1` / `asset_history_v1` / `sizes_v1` / `prompt_options_v1` 等能力，插件据此决定是否下发结构化生成参数、生成人信息与出图尺寸。
- `generation.width` / `height`（`sizes_v1`，0.2.4 起支持）：插件在 `/文生图 --size` 或 AI 工具指定尺寸时下发，本程序把它当作**基础出图尺寸**（EmptyLatentImage），`hd-hands` 档在此基础上按约 1.5 倍做高清二采；宽高必须成对、64 的倍数、在 `128..4096` 内，否则任务直接失败并回传原因，不会静默换成别的尺寸。未指定时沿用本机「配置」页里的尺寸（自定义工作流）或 1024×1024（动漫预设）。

## 配置示例

```json
{
  "schemaVersion": 1,
  "bridge": {
    "baseUrl": "https://bot.example.com/comfy-bridge",
    "bearerToken": "<与插件 bearer_token 相同>",
    "desktopReviewKey": "<与插件 desktop_review_key 相同>",
    "caCertPath": "",
    "autoConnect": true
  },
  "comfy": {
    "baseUrl": "http://127.0.0.1:8188",
    "launchScript": "D:/ComfyUI/main.py",
    "autoStart": true,
    "startupTimeoutSeconds": 120,
    "generationTimeoutSeconds": 300,
    "model": "sdxl"
  },
  "generation": {
    "positiveNodeId": "4",
    "workflowJson": "<ComfyUI API 格式工作流>",
    "negativePrompt": "低质量, 模糊",
    "width": 1024,
    "height": 1024,
    "steps": 28,
    "cfg": 7,
    "samplerName": "dpmpp_2m",
    "scheduler": "karras",
    "randomSeed": true,
    "seed": 0
  }
}
```

配置默认保存在 `%APPDATA%/com.astrbot.comfy-bridge-desktop/config.json`（页脚会显示实际路径）。

## 技术栈

Tauri 2 + React 19 + TypeScript + Vite；Rust 侧负责托盘、单实例、ComfyUI 进程管理与 HTTP（`/v1/*`）通信、图片解码与结果上传；前端只通过 Tauri 命令读取受限数据。

## 已知限制

- 仅 Windows；单实例、单任务并发（与插件的“单并发”一致）。
- 只接受 PNG/JPEG 结果；超出插件 `max_upload_mb` 的图片会拒收。
- ComfyUI 必须本机可达；跨机部署请自行处理网络与 TLS 校验（`caCertPath`）。

## 相关仓库

- AstrBot 插件：[astrbot_plugin_comfy_bridge](https://github.com/dikxingmengya/astrbot_plugin_comfy_bridge)

## 提示词对照与续画（0.2.3）

配套插件 0.4.15 支持本人私聊查看实际提示词和种子、保留招牌文字，以及沿用上一张图的参数重绘。普通新任务继续使用桌面端配置的随机或固定种子。

真实出图对照使用标准库 Python 3。启动本机 ComfyUI，默认对照使用附带的 Animagine v4 fast 工作流，种子固定为 184207，已为招牌用例移除内置 text 负面词。运行：

```powershell
python scripts/compare-prompts.py prompt-comparison
```

默认在本机 8188 端口生成 10 对图片。每对只替换节点 2 的正面文本，保留工作流的负面词、采样器和所有种子。可用 `--workflow` 指定自己的 API 工作流，`--prefix` 为两组指定相同质量词。默认英文由人工撰写；要测当前聊天模型，请传 `--cases cases.json`，每行用数组记录原文、私聊详情中的整理结果及核对项，例如 `[["红杯在蓝书左边","a red cup left of a blue book","颜色对应；杯在左边"]]`。逐项检查两张图，在输出目录的 scores.csv 记录结果。
