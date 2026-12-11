import { getAsset } from "./api";
import type { AssetDetail } from "./types";

/**
 * 资产列表只带元数据。缩略图与详情共用 get_asset，但必须受控：
 * - 同时最多 2 个在途请求，避免一次拉取整页原图；
 * - 卡片进入视口附近才发起请求；
 * - 成功后做受内存预算约束的 LRU 缓存，翻页回来不必重复读取。
 *
 * get_asset 的单项上限是 15 MiB 图片（Base64 后还会膨胀）加 8 MiB 工作流，
 * 只按条数缓存会让翻页后的占用达到数百 MiB。这里按 UTF-16 每字符 2 字节
 * 保守估算字符串占用，预算约 32 MiB；单项超过预算时仍返回给调用方显示，
 * 但不写入缓存。
 */
const MAX_CONCURRENT = 2;
const MAX_CACHE_ENTRIES = 24;
const CACHE_BUDGET_BYTES = 32 * 1024 * 1024;
const CACHE_ENTRY_OVERHEAD_BYTES = 256;

const cache = new Map<string, AssetDetail>();
const cacheSizes = new Map<string, number>();
const inflight = new Map<string, Promise<AssetDetail>>();
const queue: Array<() => void> = [];
let active = 0;
let cacheBytes = 0;

function estimateDetailBytes(detail: AssetDetail): number {
  const imageChars =
    typeof detail.imageDataUrl === "string" ? detail.imageDataUrl.length : 0;
  const workflowChars =
    typeof detail.workflow === "string" ? detail.workflow.length : 0;
  // 不复制字符串，只用长度做保守上界估算。
  return (imageChars + workflowChars) * 2 + CACHE_ENTRY_OVERHEAD_BYTES;
}

function dropCached(id: string): void {
  const bytes = cacheSizes.get(id);
  if (bytes === undefined) {
    cache.delete(id);
    return;
  }
  cache.delete(id);
  cacheSizes.delete(id);
  cacheBytes -= bytes;
}

function rememberAssetDetail(id: string, detail: AssetDetail): void {
  const bytes = estimateDetailBytes(detail);
  // 先丢掉同 id 的旧副本；单项超预算时仍照常显示，但不写入缓存，
  // 也不要为了它驱逐其他可用缓存。
  dropCached(id);
  if (bytes > CACHE_BUDGET_BYTES) return;

  cache.set(id, detail);
  cacheSizes.set(id, bytes);
  cacheBytes += bytes;

  while (
    cache.size > 0 &&
    (cacheBytes > CACHE_BUDGET_BYTES || cache.size > MAX_CACHE_ENTRIES)
  ) {
    const oldest = cache.keys().next().value;
    if (oldest === undefined || oldest === id) break;
    dropCached(oldest);
  }
}

function pump(): void {
  while (active < MAX_CONCURRENT && queue.length > 0) {
    const run = queue.shift();
    if (run) run();
  }
}

function enqueue(task: () => Promise<AssetDetail>): Promise<AssetDetail> {
  return new Promise<AssetDetail>((resolve, reject) => {
    queue.push(() => {
      active += 1;
      task()
        .then(resolve, reject)
        .finally(() => {
          active -= 1;
          pump();
        });
    });
    pump();
  });
}

export function invalidateAssetDetail(id: string): void {
  dropCached(id);
}

export function getCachedAssetDetail(id: string): AssetDetail | null {
  const cached = cache.get(id);
  if (!cached) return null;
  // 刷新 LRU 顺序。
  cache.delete(id);
  cache.set(id, cached);
  return cached;
}

export function requestAssetDetail(id: string): Promise<AssetDetail> {
  const cached = getCachedAssetDetail(id);
  if (cached) return Promise.resolve(cached);

  const pending = inflight.get(id);
  if (pending) return pending;

  const request = enqueue(() => getAsset(id))
    .then((detail) => {
      rememberAssetDetail(id, detail);
      return detail;
    })
    .finally(() => {
      inflight.delete(id);
    });

  inflight.set(id, request);
  return request;
}
