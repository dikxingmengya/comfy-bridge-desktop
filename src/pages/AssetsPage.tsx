import { useEffect, useRef, useState } from "react";
import { errorText, listAssets } from "../api";
import AssetDialog from "../components/AssetDialog";
import AssetPreview from "../components/AssetPreview";
import type { AssetListResponse, AssetSummary } from "../types";

const PAGE_SIZE = 12;

function pageNumbers(current: number, totalPages: number): Array<number | "gap"> {
  if (totalPages <= 7) {
    return Array.from({ length: totalPages }, (_, index) => index + 1);
  }

  const pages = new Set<number>([
    1,
    totalPages,
    current,
    current - 1,
    current + 1,
  ]);
  if (current <= 3) {
    pages.add(2);
    pages.add(3);
    pages.add(4);
  }
  if (current >= totalPages - 2) {
    pages.add(totalPages - 1);
    pages.add(totalPages - 2);
    pages.add(totalPages - 3);
  }

  const sorted = [...pages]
    .filter((value) => value >= 1 && value <= totalPages)
    .sort((a, b) => a - b);
  const result: Array<number | "gap"> = [];
  sorted.forEach((value, index) => {
    if (index > 0 && value - sorted[index - 1] > 1) result.push("gap");
    result.push(value);
  });
  return result;
}

export default function AssetsPage() {
  const [page, setPage] = useState(1);
  const [reload, setReload] = useState(0);
  const [result, setResult] = useState<AssetListResponse | null>(null);
  const [loading, setLoading] = useState(true);
  const [error, setError] = useState("");
  const [selected, setSelected] = useState<AssetSummary | null>(null);
  const firstPageRef = useRef(true);

  useEffect(() => {
    if (firstPageRef.current) {
      firstPageRef.current = false;
      return;
    }
    window.scrollTo({ top: 0, left: 0 });
  }, [page]);

  useEffect(() => {
    let active = true;
    setLoading(true);
    setError("");

    listAssets(page, PAGE_SIZE)
      .then((data) => {
        if (!active) return;
        setResult(data);
        const pages = Math.max(1, Math.ceil(data.total / PAGE_SIZE));
        if (page > pages) {
          setPage(pages);
          return;
        }
        setLoading(false);
      })
      .catch((reason) => {
        if (!active) return;
        setError(errorText(reason));
        setLoading(false);
      });

    return () => {
      active = false;
    };
  }, [page, reload]);

  const total = result?.total ?? 0;
  const totalPages = Math.max(1, Math.ceil(total / PAGE_SIZE));
  const items = result?.items ?? [];
  const pages = pageNumbers(page, totalPages);

  return (
    <>
      <section className="page-heading">
        <div>
          <h1>资产库</h1>
          <p className="page-subtitle">
            缩略图按需加载，点击卡片查看图片、工作流与生成人信息。
          </p>
        </div>
        <div className="page-actions">
          {result && <span className="chip chip-soft">共 {result.total} 张</span>}
          <button
            type="button"
            className="btn btn-secondary"
            onClick={() => setReload((value) => value + 1)}
            disabled={loading}
          >
            刷新
          </button>
        </div>
      </section>

      {loading ? (
        <div className="assets-grid" aria-hidden="true">
          {Array.from({ length: 8 }, (_, index) => (
            <div className="asset-skeleton" key={index}>
              <div className="thumb skeleton" />
              <div className="asset-skeleton-lines">
                <div className="skeleton skeleton-line" />
                <div className="skeleton skeleton-line short" />
              </div>
            </div>
          ))}
        </div>
      ) : error ? (
        <section className="state-card" role="alert">
          <span className="state-icon" aria-hidden="true">
            !
          </span>
          <h2>无法读取资产库</h2>
          <p>{error}</p>
          <p className="state-hint">
            请重试；若持续失败，请确认桌面端与桥接服务的版本一致。
          </p>
          <button
            type="button"
            className="btn btn-secondary"
            onClick={() => setReload((value) => value + 1)}
          >
            重新加载
          </button>
        </section>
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
          <h2>还没有生成记录</h2>
          <p>工作器完成生成后，图片、模型档位与工作流快照会出现在这里。</p>
        </section>
      ) : (
        <div className="assets-grid" aria-busy={loading}>
          {items.map((asset) => (
            <AssetPreview
              key={asset.id}
              asset={asset}
              onOpen={() => setSelected(asset)}
            />
          ))}
        </div>
      )}

      {!error && total > 0 && (
        <nav className="pager" aria-label="资产分页">
          <p className="pager-summary">
            共 {total} 张 · 第 {page} / {totalPages} 页
          </p>
          <div className="pager-controls">
            <button
              type="button"
              className="page-btn"
              onClick={() => setPage((value) => Math.max(1, value - 1))}
              disabled={loading || page <= 1}
              aria-label="上一页"
            >
              ‹
            </button>
            {pages.map((value, index) =>
              value === "gap" ? (
                <span className="pager-gap" key={`gap-${index}`} aria-hidden="true">
                  …
                </span>
              ) : (
                <button
                  type="button"
                  key={value}
                  className={`page-btn ${value === page ? "is-current" : ""}`}
                  aria-current={value === page ? "page" : undefined}
                  onClick={() => setPage(value)}
                  disabled={loading}
                >
                  {value}
                </button>
              ),
            )}
            <button
              type="button"
              className="page-btn"
              onClick={() =>
                setPage((value) => Math.min(totalPages, value + 1))
              }
              disabled={loading || page >= totalPages}
              aria-label="下一页"
            >
              ›
            </button>
          </div>
        </nav>
      )}

      {selected && (
        <AssetDialog asset={selected} onClose={() => setSelected(null)} />
      )}
    </>
  );
}
