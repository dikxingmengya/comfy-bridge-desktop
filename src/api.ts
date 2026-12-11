import { invoke } from "@tauri-apps/api/core";
import type {
  AssetDetail,
  AssetListResponse,
  Config,
  ConfigView,
  PendingReviewItem,
  ReviewDecisionResult,
  ReviewImage,
  RuntimeStatus,
} from "./types";

export function getConfig(): Promise<ConfigView> {
  return invoke<ConfigView>("get_config");
}

export function saveConfig(config: Config): Promise<ConfigView> {
  return invoke<ConfigView>("save_config", { config });
}

export function getStatus(): Promise<RuntimeStatus> {
  return invoke<RuntimeStatus>("get_status");
}

export function startWorker(): Promise<RuntimeStatus> {
  return invoke<RuntimeStatus>("start_worker");
}

export function stopWorker(): Promise<RuntimeStatus> {
  return invoke<RuntimeStatus>("stop_worker");
}

/** 服务端分页：page 从 1 开始；列表接口只返回元数据，不包含原图。 */
export function listAssets(
  page: number,
  pageSize: number,
): Promise<AssetListResponse> {
  return invoke<AssetListResponse>("list_assets", { page, pageSize });
}

/** 按需读取单张原图与当次工作流快照。 */
export function getAsset(id: string): Promise<AssetDetail> {
  return invoke<AssetDetail>("get_asset", { id });
}

/** 桌面审核：列表/单图/决定均走 Rust 侧独立审核密钥，不暴露给页面。 */
export function listReviewPending(): Promise<PendingReviewItem[]> {
  return invoke<PendingReviewItem[]>("list_review_pending");
}

export function getReviewImage(taskId: string): Promise<ReviewImage> {
  return invoke<ReviewImage>("get_review_image", { taskId });
}

export function decideReview(
  taskId: string,
  decision: "approve" | "reject",
): Promise<ReviewDecisionResult> {
  return invoke<ReviewDecisionResult>("decide_review", { taskId, decision });
}

export function errorText(error: unknown): string {
  if (typeof error === "string") return error;
  if (error instanceof Error) return error.message;
  try {
    return JSON.stringify(error);
  } catch {
    return String(error);
  }
}
