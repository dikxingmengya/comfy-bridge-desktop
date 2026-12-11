export interface Notice {
  kind: "ok" | "error" | "info";
  text: string;
}

interface NoticeBannerProps {
  notice: Notice;
  onClose: () => void;
}

const ICONS: Record<Notice["kind"], string> = {
  ok: "✓",
  error: "!",
  info: "i",
};

export default function NoticeBanner({ notice, onClose }: NoticeBannerProps) {
  return (
    <div
      className={`notice notice-${notice.kind}`}
      role={notice.kind === "error" ? "alert" : "status"}
    >
      <span className="notice-icon" aria-hidden="true">
        {ICONS[notice.kind]}
      </span>
      <span className="notice-text">{notice.text}</span>
      <button
        type="button"
        className="notice-close"
        aria-label="关闭提示"
        onClick={onClose}
      >
        ×
      </button>
    </div>
  );
}
