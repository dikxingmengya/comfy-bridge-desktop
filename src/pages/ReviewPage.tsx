import { useCallback, useEffect, useRef, useState } from "react";
import {
  decideReview,
  errorText,
  getReviewImage,
  listReviewPending,
} from "../api";
import type { PendingReviewItem, ReviewImage } from "../types";

const POLL_MS = 7000;

type Submitting = "" | "approve" | "reject";

interface DecisionNotice {
  kind: "ok" | "info" | "error";
  text: string;
}

/**
 * 预览许可必须同时绑定 taskId、唯一加载实例和 img.onLoad 结果。
 * 只拿到 data URL 不代表浏览器已成功解码；格式合法但损坏的 PNG 仍然
 * 不能审批。
 */
interface PreviewState {
  taskId: string;
  instanceId: number;
  value: ReviewImage;
  ready: boolean;
}

interface PreviewError {
  taskId: string;
  title: string;
  message: string;
}

interface ReviewPageProps {
  reviewKeySet: boolean;
  onOpenConfig: () => void;
}

function formatWait(seconds: number): string {
  const total = Math.max(0, Math.floor(Number.isFinite(seconds) ? seconds : 0));
  if (total < 60) return `${total} 秒`;
  const minutes = Math.floor(total / 60);
  if (minutes < 60) return `${minutes} 分 ${total % 60} 秒`;
  const hours = Math.floor(minutes / 60);
  return `${hours} 小时 ${minutes % 60} 分`;
}

function shortId(taskId: string): string {
  return taskId ? taskId.slice(0, 8) : "—";
}

/** 审核展示口径与插件一致：QQ 官方的 id 是 OpenID，aiocqhttp 才是 QQ 号。 */
function idLabel(platform: string): string {
  return platform === "qq_official" ? "OpenID" : "QQ 号";
}

function requesterText(item: PendingReviewItem): string {
  const name = item.requesterName || "未知昵称";
  if (!item.requesterId) return name;
  return `${name}（${idLabel(item.platform)} ${item.requesterId}）`;
}

function isGroupChat(item: PendingReviewItem): boolean {
  return item.chatType === "group" || Boolean(item.groupId);
}

function sessionText(item: PendingReviewItem): string {
  if (!isGroupChat(item)) return "私聊";
  const idLabelText = item.platform === "qq_official" ? "群 OpenID" : "群号";
  if (item.groupName && item.groupId) {
    return `群聊 ${item.groupName}（${idLabelText} ${item.groupId}）`;
  }
  if (item.groupId) return `群聊（${idLabelText} ${item.groupId}）`;
  return "群聊";
}

export default function ReviewPage({
  reviewKeySet,
  onOpenConfig,
}: ReviewPageProps) {
  const [items, setItems] = useState<PendingReviewItem[]>([]);
  const [listLoading, setListLoading] = useState(true);
  const [listError, setListError] = useState("");
  const [lastUpdated, setLastUpdated] = useState<Date | null>(null);
  const [selectedId, setSelectedId] = useState("");
  const [preview, setPreview] = useState<PreviewState | null>(null);
  const [previewError, setPreviewError] = useState<PreviewError | null>(null);
  const [imageLoading, setImageLoading] = useState(false);
  const [submitting, setSubmitting] = useState<Submitting>("");
  const [decisionNotice, setDecisionNotice] = useState<DecisionNotice | null>(
    null,
  );

  const loadingRef = useRef(false);
  const hadSelectionRef = useRef(false);
  const submittingRef = useRef(false);
  const previewEpochRef = useRef(0);
  const selectedIdRef = useRef(selectedId);
  const previewRef = useRef<PreviewState | null>(preview);
  // 每次 render 同步更新；异步闭包只信 ref，避免旧 render 的许可复活。
  selectedIdRef.current = selectedId;
  previewRef.current = preview;

  const clearPreview = useCallback(() => {
    previewEpochRef.current += 1;
    // 同步撤销许可，别等 React 下一次 render；迟到的点击/onLoad 只能看到空。
    previewRef.current = null;
    selectedIdRef.current = "";
    setPreview(null);
    setPreviewError(null);
    setImageLoading(false);
  }, []);

  const refresh = useCallback(async () => {
    if (!reviewKeySet || loadingRef.current) return;
    loadingRef.current = true;
    try {
      const next = await listReviewPending();
      const current = selectedIdRef.current;
      let nextSelected = "";
      if (current && next.some((item) => item.taskId === current)) {
        hadSelectionRef.current = true;
        nextSelected = current;
      } else if (current) {
        // 当前任务已处理/过期：立即清掉预览许可，但不要自动抢占到另一条。
        hadSelectionRef.current = true;
        clearPreview();
      } else if (!hadSelectionRef.current && next.length > 0) {
        // 首次加载（或首次有数据）时选中第一条；之后尊重用户选择。
        nextSelected = next[0].taskId;
      }
      setItems(next);
      setListError("");
      setLastUpdated(new Date());
      selectedIdRef.current = nextSelected;
      setSelectedId(nextSelected);
    } catch (error) {
      setListError(errorText(error));
    } finally {
      loadingRef.current = false;
      setListLoading(false);
    }
  }, [clearPreview, reviewKeySet]);

  useEffect(() => {
    if (!reviewKeySet) {
      clearPreview();
      setItems([]);
      setSelectedId("");
      setLastUpdated(null);
      setListError("");
      setListLoading(false);
      return;
    }
    let disposed = false;
    let timer = 0;

    const schedule = () => {
      if (!disposed) timer = window.setTimeout(tick, POLL_MS);
    };
    const tick = async () => {
      if (disposed) return;
      if (document.visibilityState === "visible") {
        await refresh();
      }
      schedule();
    };

    void refresh();
    schedule();

    const onVisibility = () => {
      if (document.visibilityState === "visible") void refresh();
    };
    const onFocus = () => void refresh();
    document.addEventListener("visibilitychange", onVisibility);
    window.addEventListener("focus", onFocus);
    return () => {
      disposed = true;
      window.clearTimeout(timer);
      document.removeEventListener("visibilitychange", onVisibility);
      window.removeEventListener("focus", onFocus);
    };
  }, [clearPreview, refresh, reviewKeySet]);

  useEffect(() => {
    if (!selectedId) {
      clearPreview();
      return;
    }
    const taskId = selectedId;
    const epoch = previewEpochRef.current + 1;
    previewEpochRef.current = epoch;
    previewRef.current = null;
    setPreview(null);
    setPreviewError(null);
    setImageLoading(true);

    getReviewImage(taskId)
      .then((value) => {
        // 任务/请求实例已变化：迟到的响应不能成为当前预览。
        if (
          previewEpochRef.current !== epoch ||
          selectedIdRef.current !== taskId
        ) {
          return;
        }
        setPreview({
          taskId,
          instanceId: epoch,
          value,
          ready: false,
        });
      })
      .catch((error) => {
        if (
          previewEpochRef.current !== epoch ||
          selectedIdRef.current !== taskId
        ) {
          return;
        }
        setPreviewError({
          taskId,
          title: "图片读取失败",
          message: errorText(error),
        });
      })
      .finally(() => {
        if (previewEpochRef.current === epoch) setImageLoading(false);
      });

    return () => {
      if (previewEpochRef.current === epoch) {
        previewEpochRef.current += 1;
      }
    };
  }, [clearPreview, selectedId]);

  const selected = items.find((item) => item.taskId === selectedId) ?? null;
  const currentPreview =
    preview && preview.taskId === selectedId ? preview : null;
  const currentPreviewError =
    previewError && previewError.taskId === selectedId ? previewError : null;
  const canDecide = Boolean(
    selected &&
      currentPreview?.ready &&
      !imageLoading &&
      !submitting,
  );
  const listOffline =
    Boolean(listError) &&
    /连接|connect|network|dns|timed? ?out/i.test(listError);

  function selectItem(taskId: string) {
    hadSelectionRef.current = true;
    setDecisionNotice(null);
    if (taskId === selectedIdRef.current) return;
    // 切换任务立刻撤销当前预览许可，不等 effect / 下一张图返回。
    clearPreview();
    selectedIdRef.current = taskId;
    setSelectedId(taskId);
  }

  function markPreviewReady(taskId: string, instanceId: number) {
    setPreview((current) => {
      if (
        selectedIdRef.current !== taskId ||
        !current ||
        current.taskId !== taskId ||
        current.instanceId !== instanceId
      ) {
        return current;
      }
      return current.ready ? current : { ...current, ready: true };
    });
  }

  function markPreviewBroken(taskId: string, instanceId: number) {
    const current = previewRef.current;
    if (
      selectedIdRef.current !== taskId ||
      !current ||
      current.taskId !== taskId ||
      current.instanceId !== instanceId
    ) {
      return;
    }
    previewRef.current = null;
    setPreview(null);
    setImageLoading(false);
    setPreviewError({
      taskId,
      title: "图片无法显示",
      message:
        "图片数据无法解码为 PNG/JPEG，已禁止审批；请刷新列表或重新生成。",
    });
  }

  async function submit(decision: "approve" | "reject") {
    const taskId = selectedIdRef.current;
    const permitted = previewRef.current;
    if (
      submittingRef.current ||
      !taskId ||
      !permitted ||
      permitted.taskId !== taskId ||
      !permitted.ready
    ) {
      return;
    }
    const instanceId = permitted.instanceId;
    if (
      decision === "reject" &&
      !window.confirm(
        "确认驳回这张图片？图片会被释放，并向原生成会话发送驳回文本。",
      )
    ) {
      return;
    }
    // 确认框/事件之间可能发生切换、轮询移除或新的预览实例；提交前再次
    // 只接受“当前 selected + 同一个已 onLoad 的图片实例”。
    const latest = previewRef.current;
    if (
      selectedIdRef.current !== taskId ||
      !latest ||
      latest.taskId !== taskId ||
      latest.instanceId !== instanceId ||
      !latest.ready
    ) {
      return;
    }

    submittingRef.current = true;
    setSubmitting(decision);
    setDecisionNotice(null);
    try {
      const result = await decideReview(taskId, decision);
      const stateLabel =
        result.reviewState === "approved"
          ? "已通过"
          : result.reviewState === "rejected"
            ? "已驳回"
            : "待审";
      setDecisionNotice({
        kind: result.changed ? "ok" : "info",
        text:
          result.message ||
          (result.changed
            ? `任务 ${shortId(result.taskId)} ${stateLabel}。`
            : `任务 ${shortId(result.taskId)} 当前状态：${stateLabel}。`),
      });
      await refresh();
    } catch (error) {
      setDecisionNotice({ kind: "error", text: errorText(error) });
    } finally {
      submittingRef.current = false;
      setSubmitting("");
    }
  }

  return (
    <>
      <section className="page-heading">
        <div>
          <p className="eyebrow">REVIEW</p>
          <h1>审核</h1>
          <p className="page-subtitle">
            查看待审图片并通过或驳回。图片由桥接服务受控读取，不加载公网链接；
            页面每 7 秒刷新一次，窗口隐藏时暂停。
          </p>
        </div>
        <div className="page-actions">
          {lastUpdated && (
            <span className="chip chip-muted">
              更新于{" "}
              {lastUpdated.toLocaleTimeString("zh-CN", {
                hour12: false,
                hour: "2-digit",
                minute: "2-digit",
                second: "2-digit",
              })}
            </span>
          )}
          <button
            type="button"
            className="btn btn-secondary"
            onClick={() => void refresh()}
            disabled={!reviewKeySet || listLoading || Boolean(submitting)}
          >
            {listLoading ? "刷新中…" : "刷新"}
          </button>
        </div>
      </section>

      {decisionNotice && (
        <div
          className={`notice notice-${decisionNotice.kind}`}
          role={decisionNotice.kind === "error" ? "alert" : "status"}
        >
          <span className="notice-icon" aria-hidden="true">
            {decisionNotice.kind === "error"
              ? "!"
              : decisionNotice.kind === "ok"
                ? "✓"
                : "i"}
          </span>
          <span className="notice-text">{decisionNotice.text}</span>
        </div>
      )}

      {!reviewKeySet ? (
        <section className="state-card">
          <span className="state-icon" aria-hidden="true">
            <svg
              viewBox="0 0 24 24"
              fill="none"
              stroke="currentColor"
              strokeWidth="1.5"
            >
              <rect x="4" y="10" width="16" height="10" rx="2.5" />
              <path d="M8 10V7a4 4 0 0 1 8 0v3" />
              <circle cx="12" cy="15" r="1.3" />
            </svg>
          </span>
          <h2>未配置独立审核密钥</h2>
          <p>
            桌面审核使用与工作器 Bearer Token 分开的独立密钥。请先在配置页填写
            与 AstrBot 插件 desktop_review_key 相同的值。
          </p>
          <button type="button" className="btn btn-primary" onClick={onOpenConfig}>
            打开配置
          </button>
        </section>
      ) : listError && items.length === 0 ? (
        <section className="state-card" role="alert">
          <span className="state-icon" aria-hidden="true">
            !
          </span>
          <h2>{listOffline ? "未连接桥接服务" : "无法读取待审列表"}</h2>
          <p>{listError}</p>
          <p className="state-hint">
            请确认服务器可达、独立审核密钥正确，且插件已开启图片审核。
          </p>
          <button
            type="button"
            className="btn btn-secondary"
            onClick={() => void refresh()}
          >
            重试
          </button>
        </section>
      ) : listLoading && items.length === 0 ? (
        <div className="review-layout" aria-hidden="true">
          <div className="card review-list">
            {Array.from({ length: 4 }, (_, index) => (
              <div className="skeleton skeleton-line" key={index} />
            ))}
          </div>
          <div className="card review-panel">
            <div className="skeleton review-image-skeleton" />
          </div>
        </div>
      ) : items.length === 0 ? (
        <section className="state-card">
          <span className="state-icon" aria-hidden="true">
            <svg
              viewBox="0 0 24 24"
              fill="none"
              stroke="currentColor"
              strokeWidth="1.5"
            >
              <rect x="3.5" y="4.5" width="17" height="15" rx="2.5" />
              <path d="m4 16 4.8-4.6 3.4 3.2 2.9-2.6L20 16.5" />
              <circle cx="9" cy="9" r="1.2" />
            </svg>
          </span>
          <h2>暂无待审图片</h2>
          <p>
            新生成的非管理员图片会出现在这里。管理员任务仍按现有逻辑免审。
          </p>
        </section>
      ) : (
        <div className="review-layout">
          <aside className="card review-list" aria-label="待审列表">
            <div className="review-list-head">
              <div>
                <h2>待审</h2>
                <p className="muted">共 {items.length} 张</p>
              </div>
              <span className="chip chip-warn">等待决定</span>
            </div>
            <div className="review-items">
              {items.map((item) => (
                <button
                  type="button"
                  key={item.taskId}
                  className={`review-item ${
                    item.taskId === selectedId ? "is-selected" : ""
                  }`}
                  aria-current={
                    item.taskId === selectedId ? "true" : undefined
                  }
                  onClick={() => selectItem(item.taskId)}
                >
                  <span className="review-item-main">
                    <span className="review-item-id mono">
                      #{shortId(item.taskId)}
                    </span>
                    <span className="review-item-who">
                      {requesterText(item)}
                    </span>
                    <span className="review-item-wait">
                      {sessionText(item)} · 已等待 {formatWait(item.waitSeconds)}
                    </span>
                  </span>
                  {!item.imageAvailable && (
                    <span className="badge">图片暂不可用</span>
                  )}
                </button>
              ))}
            </div>
          </aside>

          <section
            className="card review-panel"
            aria-busy={
              imageLoading ||
              Boolean(currentPreview && !currentPreview.ready) ||
              Boolean(submitting)
            }
          >
            {selected ? (
              <>
                <div className="review-panel-head">
                  <div>
                    <p className="eyebrow">PENDING IMAGE</p>
                    <h2>任务 #{shortId(selected.taskId)}</h2>
                    <p className="muted">
                      {sessionText(selected)} · 已等待{" "}
                      {formatWait(selected.waitSeconds)}
                    </p>
                  </div>
                  <span className="chip chip-warn">待审</span>
                </div>

                <dl className="review-meta">
                  <div>
                    <dt>生成人</dt>
                    <dd>{requesterText(selected)}</dd>
                  </div>
                  <div>
                    <dt>{isGroupChat(selected) ? "群聊" : "会话"}</dt>
                    <dd>{sessionText(selected)}</dd>
                  </div>
                  <div>
                    <dt>平台</dt>
                    <dd>{selected.platform || "未知"}</dd>
                  </div>
                </dl>

                <div className="review-preview">
                  {currentPreviewError ? (
                    <div className="thumb-fallback">
                      <span>{currentPreviewError.title}</span>
                      <span className="thumb-hint">
                        {currentPreviewError.message}
                      </span>
                    </div>
                  ) : currentPreview ? (
                    <img
                      key={currentPreview.instanceId}
                      src={currentPreview.value.imageDataUrl}
                      alt={`待审图片 ${shortId(selected.taskId)}`}
                      decoding="async"
                      onLoad={() =>
                        markPreviewReady(
                          selected.taskId,
                          currentPreview.instanceId,
                        )
                      }
                      onError={() =>
                        markPreviewBroken(
                          selected.taskId,
                          currentPreview.instanceId,
                        )
                      }
                    />
                  ) : imageLoading ? (
                    <div className="skeleton review-image-skeleton" />
                  ) : (
                    <div className="thumb-fallback">
                      <span>图片暂不可用</span>
                      <span className="thumb-hint">
                        待审文件可能已过期或已被处理。
                      </span>
                    </div>
                  )}
                </div>

                <div className="review-actions">
                  <button
                    type="button"
                    className="btn btn-success"
                    onClick={() => void submit("approve")}
                    disabled={!canDecide}
                  >
                    {submitting === "approve" ? "正在通过…" : "✓ 通过并发送"}
                  </button>
                  <button
                    type="button"
                    className="btn btn-danger"
                    onClick={() => void submit("reject")}
                    disabled={!canDecide}
                  >
                    {submitting === "reject" ? "正在驳回…" : "✕ 驳回（删除图片）"}
                  </button>
                </div>
                <p className="muted review-hint">
                  通过后由服务端自动把图片发回原生成会话；自动投递失败时原用户仍可
                  使用 /生图领取。驳回是红色危险操作，确认一次后图片会立即释放，
                  并向原会话发送驳回文本。
                </p>
              </>
            ) : (
              <div className="review-empty">
                <span className="state-icon" aria-hidden="true">
                  <svg
                    viewBox="0 0 24 24"
                    fill="none"
                    stroke="currentColor"
                    strokeWidth="1.5"
                  >
                    <rect x="3.5" y="4.5" width="17" height="15" rx="2.5" />
                    <path d="m4 16 4.8-4.6 3.4 3.2 2.9-2.6L20 16.5" />
                    <circle cx="9" cy="9" r="1.2" />
                  </svg>
                </span>
                <h2>选择一张待审图片</h2>
                <p>
                  左侧列表显示任务短 ID、生成人（昵称 + QQ 号/OpenID）与群聊信息，
                  但不展示提示词或原始消息。
                </p>
              </div>
            )}
          </section>
        </div>
      )}

      {listError && items.length > 0 && (
        <div className="notice notice-error" role="alert">
          <span className="notice-icon" aria-hidden="true">
            !
          </span>
          <span className="notice-text">
            刷新失败，当前显示上次结果：{listError}
          </span>
        </div>
      )}
    </>
  );
}
