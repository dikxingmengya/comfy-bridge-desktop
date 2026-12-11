import { useRef } from "react";
import type { KeyboardEvent } from "react";
import { PHASE_LABELS } from "../format";
import type { Theme } from "../theme";
import type { RuntimeStatus } from "../types";

export type PageId = "status" | "review" | "config" | "assets";

export const NAV_ITEMS: Array<{ id: PageId; label: string }> = [
  { id: "status", label: "运行状态" },
  { id: "review", label: "审核" },
  { id: "config", label: "配置" },
  { id: "assets", label: "资产库" },
];

interface AppHeaderProps {
  page: PageId;
  onNavigate: (page: PageId) => void;
  status: RuntimeStatus;
  theme: Theme;
  onToggleTheme: () => void;
}

function LogoMark() {
  return (
    <span className="brand-mark" aria-hidden="true">
      <svg viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="1.6">
        <circle cx="6" cy="7" r="2.1" />
        <circle cx="18" cy="7" r="2.1" />
        <circle cx="12" cy="17" r="2.1" />
        <path d="M7.9 7.9 10.4 15M16.1 7.9 13.6 15M8.1 7h7.8" strokeLinecap="round" />
      </svg>
    </span>
  );
}

function SunIcon() {
  return (
    <svg viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="1.7" aria-hidden="true">
      <circle cx="12" cy="12" r="3.6" />
      <path
        d="M12 2.8v2M12 19.2v2M2.8 12h2M19.2 12h2M5.5 5.5l1.4 1.4M17.1 17.1l1.4 1.4M18.5 5.5l-1.4 1.4M6.9 17.1l-1.4 1.4"
        strokeLinecap="round"
      />
    </svg>
  );
}

function MoonIcon() {
  return (
    <svg viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="1.7" aria-hidden="true">
      <path
        d="M20 14.2A8.2 8.2 0 0 1 9.8 4a8.4 8.4 0 1 0 10.2 10.2Z"
        strokeLinejoin="round"
      />
    </svg>
  );
}

export default function AppHeader({
  page,
  onNavigate,
  status,
  theme,
  onToggleTheme,
}: AppHeaderProps) {
  const tabRefs = useRef<Record<PageId, HTMLButtonElement | null>>({
    status: null,
    review: null,
    config: null,
    assets: null,
  });

  const connection = !status.running
    ? { tone: "idle", label: "未启动" }
    : status.bridgeConnected
      ? { tone: "good", label: "已连接" }
      : { tone: "warn", label: "未连接" };
  const phaseLabel = PHASE_LABELS[status.phase] ?? status.phase;

  function handleTabsKeyDown(event: KeyboardEvent<HTMLElement>) {
    const order = NAV_ITEMS.map((item) => item.id);
    const currentIndex = order.indexOf(page);
    let next: PageId | null = null;

    if (event.key === "ArrowRight") {
      next = order[(currentIndex + 1) % order.length];
    } else if (event.key === "ArrowLeft") {
      next = order[(currentIndex - 1 + order.length) % order.length];
    } else if (event.key === "Home") {
      next = order[0];
    } else if (event.key === "End") {
      next = order[order.length - 1];
    }

    if (!next) return;
    event.preventDefault();
    tabRefs.current[next]?.focus();
  }

  return (
    <header className="app-header">
      <div className="header-inner">
        <div className="brand" aria-label="Comfy Bridge Desktop">
          <LogoMark />
          <span className="brand-text">
            <span className="brand-title">Comfy Bridge</span>
            <span className="brand-sub">Desktop</span>
          </span>
        </div>

        <nav className="tabs" aria-label="主导航" onKeyDown={handleTabsKeyDown}>
          {NAV_ITEMS.map((item) => (
            <button
              key={item.id}
              type="button"
              ref={(node) => {
                tabRefs.current[item.id] = node;
              }}
              className="tab"
              aria-current={page === item.id ? "page" : undefined}
              onClick={() => onNavigate(item.id)}
            >
              {item.label}
            </button>
          ))}
        </nav>

        <div className="header-tools">
          <span
            className={`conn conn-${connection.tone}`}
            title={`工作器状态：${phaseLabel}`}
          >
            <span className="dot" aria-hidden="true" />
            {connection.label}
          </span>
          <button
            type="button"
            className="icon-btn theme-btn"
            aria-label="深色主题"
            aria-pressed={theme === "dark"}
            title={theme === "dark" ? "切换到浅色主题" : "切换到深色主题"}
            onClick={onToggleTheme}
          >
            {theme === "dark" ? <MoonIcon /> : <SunIcon />}
          </button>
        </div>
      </div>
    </header>
  );
}
