import type { AssetRequester } from "./types";

export const PHASE_LABELS: Record<string, string> = {
  stopped: "已停止",
  starting_comfy: "正在启动 ComfyUI",
  connecting: "正在连接桥接服务",
  idle: "在线，等待任务",
  generating: "正在生成",
  uploading: "正在上传结果",
  reconnecting: "自动重连中",
  error: "错误",
};

export const COMFY_LABELS: Record<string, string> = {
  stopped: "未启动",
  checking: "检查中",
  starting: "启动中",
  ready_external: "已复用现有实例",
  ready_managed: "已启动（由本程序管理）",
  error: "异常",
};

const TASK_MODEL_LABELS: Record<string, string> = {
  animagine_v4: "Animagine XL 4.0",
  animagine_v31: "Animagine XL 3.1",
  realvisxl: "RealVisXL",
};

const TASK_PROFILE_LABELS: Record<string, string> = {
  fast: "快速",
  fast_hands: "快速修手",
  hd_hands: "高清修手",
  local: "本地工作流",
};

const DATE_TIME_FORMAT = new Intl.DateTimeFormat("zh-CN", {
  year: "numeric",
  month: "2-digit",
  day: "2-digit",
  hour: "2-digit",
  minute: "2-digit",
  hour12: false,
});

export function shortId(value: string): string {
  return value ? value.slice(0, 8) : "—";
}

export function formatDuration(startedAtMs: number | null): string {
  if (!startedAtMs) return "—";
  const seconds = Math.max(0, Math.floor((Date.now() - startedAtMs) / 1000));
  const h = Math.floor(seconds / 3600);
  const m = Math.floor((seconds % 3600) / 60);
  const s = seconds % 60;
  if (h > 0) return `${h}h ${m}m`;
  if (m > 0) return `${m}m ${s}s`;
  return `${s}s`;
}

export function formatDateTime(value: string | null | undefined): string {
  if (!value) return "未知";
  const date = new Date(value);
  if (Number.isNaN(date.getTime())) return "未知";
  return DATE_TIME_FORMAT.format(date);
}

export function modelName(value: string | null | undefined): string {
  const raw = value?.trim();
  if (!raw) return "未知";
  return TASK_MODEL_LABELS[raw] ?? raw;
}

export function profileName(value: string | null | undefined): string {
  const raw = value?.trim();
  if (!raw) return "未知";
  return TASK_PROFILE_LABELS[raw] ?? raw;
}

export function requesterName(
  requester: AssetRequester | null | undefined,
): string {
  return requester?.name?.trim() || "未知";
}

export function requesterId(
  requester: AssetRequester | null | undefined,
): string {
  return requester?.id?.trim() || "未知";
}

export function requesterInitial(
  requester: AssetRequester | null | undefined,
): string {
  const name = requester?.name?.trim();
  return name ? name.slice(0, 1).toUpperCase() : "?";
}
