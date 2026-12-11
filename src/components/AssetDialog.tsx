import { useEffect, useMemo, useRef, useState } from "react";
import { errorText } from "../api";
import {
  getCachedAssetDetail,
  invalidateAssetDetail,
  requestAssetDetail,
} from "../assetStore";
import {
  formatDateTime,
  modelName,
  profileName,
  requesterId,
  requesterName,
} from "../format";
import type { AssetDetail, AssetSummary } from "../types";

interface AssetDialogProps {
  asset: AssetSummary;
  onClose: () => void;
}

function prettyWorkflow(workflow: string): string {
  try {
    return JSON.stringify(JSON.parse(workflow), null, 2);
  } catch {
    return workflow;
  }
}

export default function AssetDialog({ asset, onClose }: AssetDialogProps) {
  const dialogRef = useRef<HTMLDialogElement>(null);
  const returnFocusRef = useRef<HTMLElement | null>(null);
  const [detail, setDetail] = useState<AssetDetail | null>(() =>
    getCachedAssetDetail(asset.id),
  );
  const [loading, setLoading] = useState(
    () => getCachedAssetDetail(asset.id) === null,
  );
  const [error, setError] = useState("");
  const [imageBroken, setImageBroken] = useState(false);
  const [attempt, setAttempt] = useState(0);

  useEffect(() => {
    const dialog = dialogRef.current;
    if (!dialog) return;
    // 关闭后把键盘焦点还给触发卡片，避免焦点掉到 body。
    returnFocusRef.current =
      document.activeElement instanceof HTMLElement
        ? document.activeElement
        : null;
    if (!dialog.open) dialog.showModal();
    const previousOverflow = document.body.style.overflow;
    document.body.style.overflow = "hidden";
    return () => {
      document.body.style.overflow = previousOverflow;
      if (dialog.open) dialog.close();
      const previous = returnFocusRef.current;
      if (previous?.isConnected) previous.focus();
    };
  }, []);

  useEffect(() => {
    const cached = getCachedAssetDetail(asset.id);
    if (cached) {
      setDetail(cached);
      setLoading(false);
      setError("");
      return;
    }

    let cancelled = false;
    setLoading(true);
    setError("");
    requestAssetDetail(asset.id)
      .then((value) => {
        if (cancelled) return;
        setDetail(value);
        setLoading(false);
      })
      .catch((reason) => {
        if (cancelled) return;
        setError(errorText(reason));
        setLoading(false);
      });

    return () => {
      cancelled = true;
    };
  }, [asset.id, attempt]);

  const workflowText = useMemo(
    () => (detail?.workflow ? prettyWorkflow(detail.workflow) : ""),
    [detail?.workflow],
  );
  const hasImage = Boolean(detail?.imageDataUrl) && !imageBroken;

  function retry() {
    invalidateAssetDetail(asset.id);
    setDetail(null);
    setImageBroken(false);
    setAttempt((value) => value + 1);
  }

  return (
    <dialog
      ref={dialogRef}
      className="asset-dialog"
      aria-labelledby="asset-dialog-title"
      onCancel={(event) => {
        event.preventDefault();
        onClose();
      }}
      onClick={(event) => {
        if (event.target === event.currentTarget) onClose();
      }}
    >
      <div className="dialog-grid">
        <div className="dialog-visual">
          {detail && hasImage && !error ? (
            <img
              className="dialog-image"
              src={detail.imageDataUrl}
              alt={`资产 ${formatDateTime(asset.createdAt)} 的生成图片`}
              decoding="async"
              onError={() => setImageBroken(true)}
            />
          ) : loading ? (
            <div className="dialog-visual-skeleton skeleton" aria-hidden="true" />
          ) : (
            <div className="dialog-visual-state" role="alert">
              <span className="state-icon" aria-hidden="true">
                !
              </span>
              <p className="dialog-state-title">图片读取失败</p>
              <p className="muted">{error || "未能取得图片数据。"}</p>
              <button
                type="button"
                className="btn btn-secondary btn-sm"
                onClick={retry}
              >
                重试
              </button>
            </div>
          )}
        </div>

        <div className="dialog-side">
          <div className="dialog-head">
            <div>
              <p className="dialog-kicker">ASSET DETAIL</p>
              <h2 className="dialog-title" id="asset-dialog-title">
                生成详情
              </h2>
            </div>
            <button
              type="button"
              className="icon-btn dialog-close"
              aria-label="关闭详情"
              title="关闭"
              onClick={onClose}
            >
              <svg
                viewBox="0 0 24 24"
                fill="none"
                stroke="currentColor"
                strokeWidth="1.8"
                aria-hidden="true"
              >
                <path d="m6 6 12 12M18 6 6 18" strokeLinecap="round" />
              </svg>
            </button>
          </div>

          <div className="dialog-body">
            <dl className="meta-grid">
              <div className="meta-item">
                <dt>生成时间</dt>
                <dd>{formatDateTime(asset.createdAt)}</dd>
              </div>
              <div className="meta-item">
                <dt>模型</dt>
                <dd>{modelName(asset.model)}</dd>
              </div>
              <div className="meta-item">
                <dt>档位</dt>
                <dd>{profileName(asset.profile)}</dd>
              </div>
              <div className="meta-item">
                <dt>生成人</dt>
                <dd>{requesterName(asset.requester)}</dd>
              </div>
              <div className="meta-item">
                <dt>生成人 ID</dt>
                <dd className="mono">{requesterId(asset.requester)}</dd>
              </div>
              <div className="meta-item">
                <dt>资产 ID</dt>
                <dd className="mono">{asset.id || "未知"}</dd>
              </div>
            </dl>

            <section className="workflow-section" aria-labelledby="workflow-title">
              <div className="workflow-head">
                <h3 id="workflow-title">当次工作流</h3>
                {workflowText && (
                  <span className="chip chip-soft">
                    {detail?.workflow?.length ?? 0} 字符
                  </span>
                )}
              </div>
              {loading ? (
                <div className="code-skeleton skeleton" aria-hidden="true" />
              ) : error ? (
                <p className="muted">详情加载失败，重试后可查看工作流快照。</p>
              ) : workflowText ? (
                <pre className="workflow-pre">{workflowText}</pre>
              ) : (
                <p className="muted">本次生成没有保存工作流快照。</p>
              )}
            </section>
          </div>
        </div>
      </div>
    </dialog>
  );
}
