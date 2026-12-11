import { useMemo } from "react";
import type {
  BridgeConfig,
  ComfyConfig,
  ConfigView,
  GenerationConfig,
} from "../types";
import { parseApiWorkflow } from "../workflow";

const KNOWN_MODELS = [
  "RealVisXL_V4.0.safetensors",
  "animagine-xl-4.0-opt.safetensors",
  "animagine-xl-3.1.safetensors",
];

interface ConfigPageProps {
  form: ConfigView | null;
  loading: boolean;
  error: string;
  token: string;
  reviewKey: string;
  clearReviewKey: boolean;
  importName: string;
  busy: "" | "save" | "start" | "stop";
  onRetry: () => void;
  onSave: () => void;
  onTokenChange: (value: string) => void;
  onReviewKeyChange: (value: string) => void;
  onClearReviewKey: () => void;
  onUpdateBridge: (patch: Partial<BridgeConfig>) => void;
  onUpdateComfy: (patch: Partial<ComfyConfig>) => void;
  onUpdateGeneration: (patch: Partial<GenerationConfig>) => void;
  onImport: (file: File | null) => void;
  onResetWorkflow: () => void;
}

function toInt(raw: string, apply: (value: number) => void) {
  const value = Number(raw);
  if (Number.isFinite(value)) apply(Math.trunc(value));
}

function toFloat(raw: string, apply: (value: number) => void) {
  const value = Number(raw);
  if (Number.isFinite(value)) apply(value);
}

export default function ConfigPage({
  form,
  loading,
  error,
  token,
  reviewKey,
  clearReviewKey,
  importName,
  busy,
  onRetry,
  onSave,
  onTokenChange,
  onReviewKeyChange,
  onClearReviewKey,
  onUpdateBridge,
  onUpdateComfy,
  onUpdateGeneration,
  onImport,
  onResetWorkflow,
}: ConfigPageProps) {
  const imported = useMemo(() => {
    const raw = form?.generation.workflowJson ?? "";
    if (!raw.trim()) return null;
    try {
      return parseApiWorkflow(raw);
    } catch {
      return null;
    }
  }, [form?.generation.workflowJson]);

  const importedCandidates = imported?.positiveCandidates ?? [];
  const importedBroken = Boolean(form?.generation.workflowJson.trim() && !imported);

  return (
    <>
      <section className="page-heading">
        <div>
          <p className="eyebrow">SETTINGS</p>
          <h1>配置</h1>
          <p className="page-subtitle">
            连接、本机 ComfyUI 与生成参数。修改只保存在本机配置文件，切换页面不会丢失未保存的编辑。
          </p>
        </div>
        <div className="page-actions">
          <button
            type="button"
            className="btn btn-primary"
            onClick={onSave}
            disabled={Boolean(busy) || !form}
          >
            {busy === "save" ? "保存中…" : "保存配置"}
          </button>
        </div>
      </section>

      {!form ? (
        loading ? (
          <section className="card" aria-busy="true">
            <p className="muted">正在加载配置…</p>
            <div className="config-skeleton" aria-hidden="true">
              <div className="skeleton skeleton-line" />
              <div className="skeleton skeleton-line short" />
              <div className="skeleton skeleton-block" />
              <div className="skeleton skeleton-block" />
            </div>
          </section>
        ) : (
          <section className="state-card" role="alert">
            <span className="state-icon" aria-hidden="true">
              !
            </span>
            <h2>配置读取失败</h2>
            <p>{error || "未能读取本机配置。"}</p>
            <button type="button" className="btn btn-secondary" onClick={onRetry}>
              重试
            </button>
          </section>
        )
      ) : (
        <>
          <section className="card">
            <div className="card-head">
              <div>
                <h2>AstrBot 桥接服务</h2>
                <p className="card-sub">工作器领取任务与回传结果所用的连接。</p>
              </div>
              <span className="chip chip-soft">BRIDGE</span>
            </div>

            <div className="form-grid">
              <label className="field span-2">
                <span>服务器 Base URL（HTTPS，可带前缀路径）</span>
                <input
                  value={form.bridge.baseUrl}
                  onChange={(event) =>
                    onUpdateBridge({ baseUrl: event.target.value })
                  }
                  placeholder="https://astrbot.example.com/comfy-bridge"
                  spellCheck={false}
                />
                <small>
                  只允许 HTTPS；纯 HTTP 仅接受 localhost / 127.0.0.1 / ::1。路径前缀会保留。
                </small>
              </label>

              <label className="field span-2">
                <span>Bearer Token</span>
                <input
                  type="password"
                  value={token}
                  onChange={(event) => onTokenChange(event.target.value)}
                  placeholder={
                    form.bridge.bearerTokenSet
                      ? "已保存令牌；留空保持不变"
                      : "至少 24 个字符，与 AstrBot 插件一致"
                  }
                  autoComplete="new-password"
                  spellCheck={false}
                />
                <small>
                  令牌只写入本机配置文件，不写入日志、不显示在配置读取结果中。
                </small>
              </label>

              <label className="field span-2">
                <span>自签信任 CA（可选，PEM/DER 绝对路径）</span>
                <input
                  value={form.bridge.caCertPath}
                  onChange={(event) =>
                    onUpdateBridge({ caCertPath: event.target.value })
                  }
                  placeholder="C:\certs\comfy-bridge-ca.pem"
                  spellCheck={false}
                />
                <small>
                  保留正常证书校验；此项只是追加信任根，不会关闭主机名校验，也不接受无效证书。
                </small>
              </label>

              <label className="check span-2">
                <input
                  type="checkbox"
                  checked={form.bridge.autoConnect}
                  onChange={(event) =>
                    onUpdateBridge({ autoConnect: event.target.checked })
                  }
                />
                <span>保存并在下次打开程序时自动启动工作器</span>
              </label>
            </div>
          </section>

          <section className="card">
            <div className="card-head">
              <div>
                <h2>桌面审核</h2>
                <p className="card-sub">
                  独立于工作器 Bearer Token；只用于「审核」页读取待审图与通过/驳回。
                </p>
              </div>
              <span
                className={`chip ${
                  form.bridge.desktopReviewKeySet ? "chip-good" : "chip-muted"
                }`}
              >
                {form.bridge.desktopReviewKeySet ? "已设置" : "未设置"}
              </span>
            </div>

            <div className="form-grid">
              <label className="field span-2">
                <span>独立审核密钥</span>
                <input
                  type="password"
                  value={reviewKey}
                  onChange={(event) => onReviewKeyChange(event.target.value)}
                  placeholder={
                    form.bridge.desktopReviewKeySet
                      ? "已保存审核密钥；留空保持不变"
                      : "至少 24 个字符，与 AstrBot 插件 desktop_review_key 一致"
                  }
                  autoComplete="new-password"
                  spellCheck={false}
                />
                <small>
                  与 Bearer Token 分开保存，读取配置、页面状态和日志都不回显完整密钥。
                  只修改其它设置并保存不会覆盖已保存的审核密钥。
                </small>
              </label>

              <div className="span-2 import-row">
                <button
                  type="button"
                  className="btn btn-secondary"
                  onClick={onClearReviewKey}
                  disabled={
                    Boolean(busy) ||
                    (!form.bridge.desktopReviewKeySet && !reviewKey)
                  }
                >
                  清除已保存审核密钥
                </button>
                <span className="muted">
                  {clearReviewKey
                    ? "保存后将清除审核密钥；桌面审核 API 会停用。"
                    : "留空保存保留现有密钥；只有点击清除并保存才会删除。"}
                </span>
              </div>
            </div>
          </section>

          <section className="card">
            <div className="card-head">
              <div>
                <h2>本机 ComfyUI</h2>
                <p className="card-sub">只连接本机回环地址，复用或启动本地实例。</p>
              </div>
              <span className="chip chip-soft">LOCAL</span>
            </div>

            <div className="form-grid">
              <label className="field span-2">
                <span>ComfyUI 地址（仅回环）</span>
                <input
                  value={form.comfy.baseUrl}
                  onChange={(event) =>
                    onUpdateComfy({ baseUrl: event.target.value })
                  }
                  placeholder="http://127.0.0.1:8188"
                  spellCheck={false}
                />
                <small>只允许本机回环地址；禁用重定向与代理。</small>
              </label>

              <label className="field span-2">
                <span>启动脚本（.bat，绝对路径）</span>
                <input
                  value={form.comfy.launchScript}
                  onChange={(event) =>
                    onUpdateComfy({ launchScript: event.target.value })
                  }
                  placeholder="D:\Software\ComfyUI\启动ComfyUI.bat"
                  spellCheck={false}
                />
                <small>
                  程序只把该路径交给 cmd.exe 执行，不读取、不修改脚本内容。已有
                  ComfyUI 在线时不会启动脚本，也不会结束外部实例。
                </small>
              </label>

              <label className="field span-2">
                <span>模型 checkpoint</span>
                <input
                  list="model-options"
                  value={form.comfy.model}
                  onChange={(event) =>
                    onUpdateComfy({ model: event.target.value })
                  }
                  placeholder="RealVisXL_V4.0.safetensors"
                  spellCheck={false}
                />
                <datalist id="model-options">
                  {KNOWN_MODELS.map((model) => (
                    <option value={model} key={model} />
                  ))}
                </datalist>
                <small>
                  本机 ComfyUI 0.42.0 可用的 SDXL 模型：RealVisXL_V4.0、animagine-xl-4.0-opt、animagine-xl-3.1。
                </small>
              </label>

              <label className="field">
                <span>启动等待上限（秒）</span>
                <input
                  type="number"
                  min={30}
                  max={600}
                  step={10}
                  value={form.comfy.startupTimeoutSeconds}
                  onChange={(event) =>
                    toInt(event.target.value, (value) =>
                      onUpdateComfy({ startupTimeoutSeconds: value }),
                    )
                  }
                />
              </label>

              <label className="field">
                <span>单任务生成上限（秒）</span>
                <input
                  type="number"
                  min={30}
                  max={280}
                  step={10}
                  value={form.comfy.generationTimeoutSeconds}
                  onChange={(event) =>
                    toInt(event.target.value, (value) =>
                      onUpdateComfy({ generationTimeoutSeconds: value }),
                    )
                  }
                />
                <small>必须小于服务端 300 秒任务超时。</small>
              </label>

              <label className="check span-2">
                <input
                  type="checkbox"
                  checked={form.comfy.autoStart}
                  onChange={(event) =>
                    onUpdateComfy({ autoStart: event.target.checked })
                  }
                />
                <span>ComfyUI 不在线时自动运行启动脚本</span>
              </label>
            </div>
          </section>

          <section className="card">
            <div className="card-head">
              <div>
                <h2>生成参数与工作流</h2>
                <p className="card-sub">
                  自定义 API JSON 可选；未导入时使用内置 SDXL 文生图。
                </p>
              </div>
              <span className="muted">
                {form.generation.workflowJson.trim()
                  ? `导入工作流 · ${imported?.nodes.length ?? "?"} 节点`
                  : "内置 SDXL 文生图"}
              </span>
            </div>

            <div className="form-grid">
              <label className="field">
                <span>宽度</span>
                <input
                  type="number"
                  min={512}
                  max={2048}
                  step={64}
                  value={form.generation.width}
                  onChange={(event) =>
                    toInt(event.target.value, (value) =>
                      onUpdateGeneration({ width: value }),
                    )
                  }
                />
              </label>
              <label className="field">
                <span>高度</span>
                <input
                  type="number"
                  min={512}
                  max={2048}
                  step={64}
                  value={form.generation.height}
                  onChange={(event) =>
                    toInt(event.target.value, (value) =>
                      onUpdateGeneration({ height: value }),
                    )
                  }
                />
              </label>
              <label className="field">
                <span>步数</span>
                <input
                  type="number"
                  min={1}
                  max={80}
                  value={form.generation.steps}
                  onChange={(event) =>
                    toInt(event.target.value, (value) =>
                      onUpdateGeneration({ steps: value }),
                    )
                  }
                />
              </label>
              <label className="field">
                <span>CFG</span>
                <input
                  type="number"
                  min={1}
                  max={20}
                  step={0.1}
                  value={form.generation.cfg}
                  onChange={(event) =>
                    toFloat(event.target.value, (value) =>
                      onUpdateGeneration({ cfg: value }),
                    )
                  }
                />
              </label>
              <label className="field">
                <span>采样器</span>
                <input
                  value={form.generation.samplerName}
                  onChange={(event) =>
                    onUpdateGeneration({ samplerName: event.target.value })
                  }
                  spellCheck={false}
                />
              </label>
              <label className="field">
                <span>调度器</span>
                <input
                  value={form.generation.scheduler}
                  onChange={(event) =>
                    onUpdateGeneration({ scheduler: event.target.value })
                  }
                  spellCheck={false}
                />
              </label>

              <label className="check">
                <input
                  type="checkbox"
                  checked={form.generation.randomSeed}
                  onChange={(event) =>
                    onUpdateGeneration({ randomSeed: event.target.checked })
                  }
                />
                <span>每个任务随机种子</span>
              </label>
              <label className="field">
                <span>固定种子</span>
                <input
                  type="number"
                  min={0}
                  max={4294967295}
                  value={form.generation.seed}
                  disabled={form.generation.randomSeed}
                  onChange={(event) =>
                    toInt(event.target.value, (value) =>
                      onUpdateGeneration({ seed: value }),
                    )
                  }
                />
              </label>

              <label className="field span-2">
                <span>负面提示词</span>
                <textarea
                  rows={3}
                  value={form.generation.negativePrompt}
                  onChange={(event) =>
                    onUpdateGeneration({ negativePrompt: event.target.value })
                  }
                />
              </label>

              <div className="field span-2 workflow-import">
                <span>导入 ComfyUI API JSON（可选）</span>
                <div className="import-row">
                  <label className="btn btn-secondary file-button">
                    选择 API JSON
                    <input
                      type="file"
                      accept="application/json,.json"
                      onChange={(event) => {
                        onImport(event.target.files?.[0] ?? null);
                        event.target.value = "";
                      }}
                    />
                  </label>
                  {form.generation.workflowJson.trim() ? (
                    <button
                      type="button"
                      className="btn btn-ghost"
                      onClick={onResetWorkflow}
                    >
                      恢复内置工作流
                    </button>
                  ) : (
                    <span className="muted">
                      未导入时使用内置 SDXL 文生图（无自定义节点依赖）。
                    </span>
                  )}
                </div>
                {importName && <small>已选择：{importName}</small>}
                {importedBroken && (
                  <small className="danger">
                    已保存的 workflowJson 无法解析或缺少文本节点，请恢复内置工作流。
                  </small>
                )}
                {imported && (
                  <label className="field nested">
                    <span>正向提示词节点</span>
                    <select
                      value={form.generation.positiveNodeId}
                      onChange={(event) =>
                        onUpdateGeneration({
                          positiveNodeId: event.target.value,
                        })
                      }
                    >
                      {importedCandidates.map((node) => (
                        <option value={node.id} key={node.id}>
                          {node.id} · {node.classType}
                        </option>
                      ))}
                    </select>
                    <small>
                      默认从 KSampler.positive 连线识别；模型、尺寸、步数、CFG 和种子会尽力写入标准节点。
                    </small>
                  </label>
                )}
              </div>
            </div>

            <div className="section-footer">
              <button
                type="button"
                className="btn btn-primary"
                onClick={onSave}
                disabled={Boolean(busy)}
              >
                {busy === "save" ? "保存中…" : "保存配置"}
              </button>
              <span className="muted">
                保存后，下次打开且已启用自动连接时会自动工作；修改连接配置需停止后重新启动。
              </span>
            </div>
          </section>
        </>
      )}
    </>
  );
}
