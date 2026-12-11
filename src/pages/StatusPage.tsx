import {
  COMFY_LABELS,
  PHASE_LABELS,
  formatDuration,
  modelName,
  profileName,
  shortId,
} from "../format";
import type { RuntimeStatus } from "../types";

interface StatusPageProps {
  status: RuntimeStatus;
  configReady: boolean;
  busy: "" | "save" | "start" | "stop";
  statusError: string;
  onStart: () => void;
  onStop: () => void;
  onRetryStatus: () => void;
  onOpenConfig: () => void;
}

export default function StatusPage({
  status,
  configReady,
  busy,
  statusError,
  onStart,
  onStop,
  onRetryStatus,
  onOpenConfig,
}: StatusPageProps) {
  const running = status.running;
  const phaseText = PHASE_LABELS[status.phase] ?? status.phase;
  const comfyText = COMFY_LABELS[status.comfyState] ?? status.comfyState;
  const connectionLabel = !running
    ? "未启动"
    : status.bridgeConnected
      ? "已连接"
      : "未连接";
  const connectionTone = !running
    ? "muted"
    : status.bridgeConnected
      ? "good"
      : "warn";
  const progressPercent =
    status.progress && status.progress.max > 0
      ? Math.min(
          100,
          Math.max(
            0,
            Math.round((status.progress.value / status.progress.max) * 100),
          ),
        )
      : null;

  return (
    <>
      <section className="page-heading">
        <div>
          <p className="eyebrow">OVERVIEW</p>
          <h1>运行状态</h1>
          <p className="page-subtitle">
            本机工作器、AstrBot 桥接与 ComfyUI 的实时状态。关闭窗口后仍会留在系统托盘运行。
          </p>
        </div>
        <div className="page-actions">
          <button
            type="button"
            className="btn btn-primary"
            onClick={onStart}
            disabled={Boolean(busy) || running || !configReady}
            title={
              !configReady
                ? "配置尚未加载"
                : running
                  ? "工作器已在运行"
                  : undefined
            }
          >
            {busy === "start" ? "启动中…" : "启动工作器"}
          </button>
          <button
            type="button"
            className="btn btn-secondary"
            onClick={onStop}
            disabled={Boolean(busy) || !running}
          >
            {busy === "stop" ? "停止中…" : "停止"}
          </button>
        </div>
      </section>

      {!configReady && (
        <div className="inline-hint">
          <span>配置尚未加载，启动前请先确认配置。</span>
          <button
            type="button"
            className="btn btn-ghost btn-sm"
            onClick={onOpenConfig}
          >
            前往配置
          </button>
        </div>
      )}

      {statusError && (
        <div className="error-panel" role="alert">
          <div className="error-panel-head">
            <span className="error-title">状态读取失败</span>
            <button
              type="button"
              className="btn btn-secondary btn-sm"
              onClick={onRetryStatus}
            >
              重试
            </button>
          </div>
          <p className="error-text">{statusError}</p>
        </div>
      )}

      <section className="metrics-grid" aria-label="运行指标">
        <article className="metric-card">
          <span className="metric-label">工作器</span>
          <p className={`metric-value ${running ? "is-good" : "is-muted"}`}>
            {running ? "运行中" : "已停止"}
          </p>
          <p className="metric-sub">
            {phaseText}
            {status.workerId ? ` · worker ${shortId(status.workerId)}` : ""}
            {` · ${formatDuration(status.startedAtMs)}`}
          </p>
        </article>

        <article className="metric-card">
          <span className="metric-label">ComfyUI</span>
          <p
            className={`metric-value ${
              status.comfyState.startsWith("ready") ? "is-good" : "is-muted"
            }`}
          >
            {comfyText}
          </p>
          <p className="metric-sub">{status.comfyBaseUrl || "地址未显示"}</p>
        </article>

        <article className="metric-card">
          <span className="metric-label">已完成任务</span>
          <p className="metric-value">{status.completedTasks}</p>
          <p className="metric-sub">
            失败 {status.failedTasks} · 重连 {status.reconnectAttempts} 次
          </p>
        </article>

        <article className="metric-card">
          <span className="metric-label">当前任务</span>
          <p className={`metric-value ${status.currentTaskId ? "" : "is-muted"}`}>
            {status.currentTaskId ? shortId(status.currentTaskId) : "空闲"}
          </p>
          <p className="metric-sub">
            {status.taskModel
              ? `${modelName(status.taskModel)}${
                  status.taskProfile
                    ? ` · ${profileName(status.taskProfile)}`
                    : ""
                }`
              : "等待任务派发"}
          </p>
        </article>
      </section>

      <section className="card task-card">
        <div className="card-head">
          <div>
            <h2>当前任务</h2>
            <p className="card-sub">
              {status.currentTaskId
                ? `任务 ${shortId(status.currentTaskId)}`
                : "没有进行中的生成任务"}
            </p>
          </div>
          <span className={`chip chip-${running ? "good" : "muted"}`}>
            {running ? phaseText : "已停止"}
          </span>
        </div>

        {status.currentTaskId ? (
          <>
            <div className="task-meta-grid">
              <div className="task-meta">
                <span className="task-meta-label">任务 ID</span>
                <span className="task-meta-value mono" title={status.currentTaskId}>
                  {status.currentTaskId}
                </span>
              </div>
              <div className="task-meta">
                <span className="task-meta-label">模型</span>
                <span className="task-meta-value">
                  {modelName(status.taskModel)}
                </span>
              </div>
              <div className="task-meta">
                <span className="task-meta-label">档位</span>
                <span className="task-meta-value">
                  {profileName(status.taskProfile)}
                </span>
              </div>
            </div>

            {progressPercent !== null && status.progress ? (
              <div className="progress">
                <div
                  className="progress-track"
                  role="progressbar"
                  aria-label="ComfyUI 采样进度"
                  aria-valuemin={0}
                  aria-valuemax={100}
                  aria-valuenow={progressPercent}
                >
                  <span
                    className="progress-fill"
                    style={{ width: `${progressPercent}%` }}
                  />
                </div>
                <div className="progress-meta">
                  <span>
                    采样 {status.progress.value}/{status.progress.max} ·{" "}
                    {progressPercent}%
                  </span>
                  <span className="mono">节点 {status.progress.node}</span>
                </div>
              </div>
            ) : (
              <p className="muted task-waiting">等待 ComfyUI 采样进度事件…</p>
            )}
          </>
        ) : (
          <p className="empty-line">
            {running
              ? "工作器在线，正在等待 AstrBot 派发任务。"
              : "启动工作器后，这里会显示任务 ID、模型、档位与实时采样进度。"}
          </p>
        )}
      </section>

      <div className="status-details">
        <section className="card">
          <div className="card-head">
            <h2>桥接连接</h2>
            <span className={`chip chip-${connectionTone}`}>
              {connectionLabel}
            </span>
          </div>
          <dl className="detail-list">
            <div className="detail-row">
              <dt>工作器 ID</dt>
              <dd className="mono">{status.workerId || "—"}</dd>
            </div>
            <div className="detail-row">
              <dt>桥接服务</dt>
              <dd>{connectionLabel}</dd>
            </div>
            <div className="detail-row">
              <dt>配置路径</dt>
              <dd className="mono">{status.configPath || "加载后显示"}</dd>
            </div>
          </dl>
        </section>

        <section className="card">
          <div className="card-head">
            <h2>ComfyUI</h2>
            <span
              className={`chip chip-${
                status.comfyState.startsWith("ready") ? "good" : "muted"
              }`}
            >
              {comfyText}
            </span>
          </div>
          <dl className="detail-list">
            <div className="detail-row">
              <dt>地址</dt>
              <dd className="mono">{status.comfyBaseUrl || "—"}</dd>
            </div>
            <div className="detail-row">
              <dt>实例归属</dt>
              <dd>
                {status.comfyOwned
                  ? "由本程序启动并管理"
                  : running
                    ? "复用现有实例"
                    : "未启动"}
              </dd>
            </div>
            <div className="detail-row">
              <dt>累计统计</dt>
              <dd>
                完成 {status.completedTasks} · 失败 {status.failedTasks}
              </dd>
            </div>
          </dl>
        </section>
      </div>

      {status.lastError && (
        <div className="error-panel" role="alert">
          <span className="error-title">最近错误</span>
          <p className="error-text">{status.lastError}</p>
        </div>
      )}
    </>
  );
}
