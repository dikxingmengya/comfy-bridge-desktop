export interface BridgeConfig {
  baseUrl: string;
  bearerToken: string;
  desktopReviewKey: string;
  caCertPath: string;
  autoConnect: boolean;
}

export interface BridgeConfigView extends BridgeConfig {
  bearerTokenSet: boolean;
  desktopReviewKeySet: boolean;
}

export interface ComfyConfig {
  baseUrl: string;
  launchScript: string;
  autoStart: boolean;
  startupTimeoutSeconds: number;
  generationTimeoutSeconds: number;
  model: string;
}

export interface GenerationConfig {
  positiveNodeId: string;
  workflowJson: string;
  negativePrompt: string;
  width: number;
  height: number;
  steps: number;
  cfg: number;
  samplerName: string;
  scheduler: string;
  randomSeed: boolean;
  seed: number;
}

export interface Config {
  schemaVersion: number;
  bridge: BridgeConfig;
  comfy: ComfyConfig;
  generation: GenerationConfig;
  /** 仅本次保存动作使用；后端合并后不会持久化。 */
  clearDesktopReviewKey: boolean;
}

export interface ConfigView {
  schemaVersion: number;
  bridge: BridgeConfigView;
  comfy: ComfyConfig;
  generation: GenerationConfig;
}

export type Phase =
  | "stopped"
  | "starting_comfy"
  | "connecting"
  | "idle"
  | "generating"
  | "uploading"
  | "reconnecting"
  | "error";

export interface SamplingProgress {
  value: number;
  max: number;
  node: string;
}

export interface RuntimeStatus {
  configPath: string;
  running: boolean;
  phase: Phase | string;
  bridgeConnected: boolean;
  workerId: string;
  comfyState: string;
  comfyOwned: boolean;
  comfyBaseUrl: string;
  currentTaskId: string;
  taskModel: string;
  taskProfile: string;
  progress: SamplingProgress | null;
  completedTasks: number;
  failedTasks: number;
  reconnectAttempts: number;
  lastError: string;
  startedAtMs: number | null;
}

export interface AssetRequester {
  id: string;
  /** 后端允许缺失姓名；UI 统一显示“未知”。 */
  name: string | null;
}

export interface AssetSummary {
  id: string;
  createdAt: string;
  model: string | null;
  profile: string | null;
  requester: AssetRequester | null;
}

export interface AssetListResponse {
  items: AssetSummary[];
  total: number;
}

export interface AssetDetail {
  imageDataUrl: string;
  workflow: string | null;
}

/**
 * 待审列表只含审核所需元数据：任务 ID、等待时间、图片是否可用，以及
 * “生成人昵称/ID + 会话类型 + 群号/群名”。不含提示词、原始消息或文件路径。
 */
export interface PendingReviewItem {
  taskId: string;
  waitSeconds: number;
  imageAvailable: boolean;
  platform: string;
  requesterId: string;
  requesterName: string;
  chatType: string;
  groupId: string;
  groupName: string;
}

export interface ReviewImage {
  imageDataUrl: string;
}

export interface ReviewDecisionResult {
  taskId: string;
  changed: boolean;
  reviewState: "pending" | "approved" | "rejected" | string;
  message: string;
}
