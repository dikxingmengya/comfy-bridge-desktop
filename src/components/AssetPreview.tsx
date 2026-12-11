import { useEffect, useRef, useState } from "react";
import { getCachedAssetDetail, requestAssetDetail } from "../assetStore";
import {
  formatDateTime,
  modelName,
  profileName,
  requesterId,
  requesterInitial,
  requesterName,
} from "../format";
import type { AssetDetail, AssetSummary } from "../types";

type ThumbPhase = "idle" | "loading" | "ready" | "error";

interface AssetPreviewProps {
  asset: AssetSummary;
  onOpen: () => void;
}

export default function AssetPreview({ asset, onOpen }: AssetPreviewProps) {
  const [detail, setDetail] = useState<AssetDetail | null>(() =>
    getCachedAssetDetail(asset.id),
  );
  const [phase, setPhase] = useState<ThumbPhase>(() =>
    getCachedAssetDetail(asset.id) ? "ready" : "idle",
  );
  const [imageBroken, setImageBroken] = useState(false);
  const thumbRef = useRef<HTMLDivElement>(null);
  const startedRef = useRef(false);

  useEffect(() => {
    if (startedRef.current) return;
    const cached = getCachedAssetDetail(asset.id);
    if (cached) {
      startedRef.current = true;
      setDetail(cached);
      setPhase("ready");
      return;
    }

    const node = thumbRef.current;
    if (!node) return;
    let cancelled = false;

    const start = () => {
      if (cancelled || startedRef.current) return;
      startedRef.current = true;
      setPhase("loading");
      requestAssetDetail(asset.id)
        .then((value) => {
          if (cancelled) return;
          setDetail(value);
          setPhase("ready");
        })
        .catch(() => {
          if (!cancelled) setPhase("error");
        });
    };

    if (typeof IntersectionObserver === "undefined") {
      start();
      return () => {
        cancelled = true;
      };
    }

    const observer = new IntersectionObserver(
      (entries) => {
        if (entries.some((entry) => entry.isIntersecting)) {
          observer.disconnect();
          start();
        }
      },
      { rootMargin: "240px 0px" },
    );
    observer.observe(node);
    return () => {
      cancelled = true;
      observer.disconnect();
    };
  }, [asset.id]);

  const name = requesterName(asset.requester);
  const requester = requesterId(asset.requester);
  const hasImage = Boolean(detail?.imageDataUrl);
  const imageMissing = phase === "ready" && !hasImage;
  const photoFailed = phase === "error" || imageBroken || imageMissing;

  return (
    <button
      type="button"
      className="asset-card"
      onClick={onOpen}
      aria-label={`查看资产详情：${formatDateTime(asset.createdAt)}，生成人 ${name}`}
    >
      <div className="asset-thumb" ref={thumbRef}>
        {detail && hasImage && !imageBroken ? (
          <img
            src={detail.imageDataUrl}
            alt=""
            loading="lazy"
            decoding="async"
            onError={() => setImageBroken(true)}
          />
        ) : photoFailed ? (
          <div className="thumb-fallback">
            <svg
              viewBox="0 0 24 24"
              fill="none"
              stroke="currentColor"
              strokeWidth="1.6"
              aria-hidden="true"
            >
              <rect x="3.5" y="4.5" width="17" height="15" rx="2.5" />
              <path d="m4 16 4.8-4.6 3.4 3.2 2.9-2.6L20 16.5" />
              <circle cx="9" cy="9" r="1.2" />
            </svg>
            <span>
              {imageBroken || imageMissing ? "图片无法显示" : "缩略图加载失败"}
            </span>
            <span className="thumb-hint">点击查看详情</span>
          </div>
        ) : (
          <div className="thumb-skeleton skeleton" aria-hidden="true" />
        )}
      </div>

      <div className="asset-body">
        <div className="asset-topline">
          <span className="asset-date" title={asset.createdAt}>
            {formatDateTime(asset.createdAt)}
          </span>
          <span className="asset-id" title={asset.id}>
            #{asset.id ? asset.id.slice(0, 8) : "未知"}
          </span>
        </div>
        <div className="asset-badges">
          <span className="badge" title={asset.model ?? "未知"}>
            模型 · {modelName(asset.model)}
          </span>
          <span className="badge" title={asset.profile ?? "未知"}>
            档位 · {profileName(asset.profile)}
          </span>
        </div>
        <div className="asset-person">
          <span className="avatar" aria-hidden="true">
            {requesterInitial(asset.requester)}
          </span>
          <span className="asset-person-name" title={name}>
            {name}
          </span>
          {requester !== "未知" && (
            <span className="asset-person-id" title={requester}>
              {requester}
            </span>
          )}
        </div>
      </div>
    </button>
  );
}
