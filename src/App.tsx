import { useCallback, useEffect, useState } from "react";
import {
  errorText,
  getConfig,
  getStatus,
  saveConfig,
  startWorker,
  stopWorker,
} from "./api";
import AppHeader, { type PageId } from "./components/AppHeader";
import NoticeBanner, { type Notice } from "./components/NoticeBanner";
import AssetsPage from "./pages/AssetsPage";
import ConfigPage from "./pages/ConfigPage";
import ReviewPage from "./pages/ReviewPage";
import StatusPage from "./pages/StatusPage";
import {
  applyTheme,
  persistTheme,
  readStoredTheme,
  type Theme,
} from "./theme";
import type {
  BridgeConfig,
  ComfyConfig,
  Config,
  ConfigView,
  GenerationConfig,
  RuntimeStatus,
} from "./types";
import { parseApiWorkflow } from "./workflow";

const EMPTY_STATUS: RuntimeStatus = {
  configPath: "",
  running: false,
  phase: "stopped",
  bridgeConnected: false,
  workerId: "",
  comfyState: "stopped",
  comfyOwned: false,
  comfyBaseUrl: "",
  currentTaskId: "",
  taskModel: "",
  taskProfile: "",
  progress: null,
  completedTasks: 0,
  failedTasks: 0,
  reconnectAttempts: 0,
  lastError: "",
  startedAtMs: null,
};

function toPayload(
  form: ConfigView,
  bearerToken: string,
  desktopReviewKey: string,
  clearDesktopReviewKey: boolean,
): Config {
  return {
    schemaVersion: form.schemaVersion,
    bridge: {
      baseUrl: form.bridge.baseUrl,
      bearerToken,
      desktopReviewKey,
      caCertPath: form.bridge.caCertPath,
      autoConnect: form.bridge.autoConnect,
    },
    comfy: { ...form.comfy },
    generation: { ...form.generation },
    clearDesktopReviewKey,
  };
}

export default function App() {
  const [page, setPage] = useState<PageId>("status");
  const [theme, setTheme] = useState<Theme>(() => readStoredTheme());
  const [form, setForm] = useState<ConfigView | null>(null);
  const [configLoading, setConfigLoading] = useState(true);
  const [configError, setConfigError] = useState("");
  const [token, setToken] = useState("");
  const [reviewKey, setReviewKey] = useState("");
  const [clearReviewKey, setClearReviewKey] = useState(false);
  const [status, setStatus] = useState<RuntimeStatus>(EMPTY_STATUS);
  const [statusError, setStatusError] = useState("");
  const [busy, setBusy] = useState<"" | "save" | "start" | "stop">("");
  const [notice, setNotice] = useState<Notice | null>(null);
  const [importName, setImportName] = useState("");

  useEffect(() => {
    applyTheme(theme);
    persistTheme(theme);
  }, [theme]);

  useEffect(() => {
    const labels: Record<PageId, string> = {
      status: "运行状态",
      review: "审核",
      config: "配置",
      assets: "资产库",
    };
    document.title = `Comfy Bridge Desktop · ${labels[page]}`;
  }, [page]);

  const loadConfig = useCallback(async () => {
    setConfigLoading(true);
    setConfigError("");
    try {
      const config = await getConfig();
      setForm(config);
      setToken("");
      setReviewKey("");
      setClearReviewKey(false);
    } catch (error) {
      setConfigError(errorText(error));
    } finally {
      setConfigLoading(false);
    }
  }, []);

  useEffect(() => {
    void loadConfig();
  }, [loadConfig]);

  const refreshStatus = useCallback(async () => {
    try {
      const next = await getStatus();
      setStatus(next);
      setStatusError("");
    } catch (error) {
      setStatusError(errorText(error));
    }
  }, []);

  useEffect(() => {
    let disposed = false;
    let timer = 0;
    const tick = async () => {
      await refreshStatus();
      if (!disposed) timer = window.setTimeout(tick, 2000);
    };
    void tick();
    return () => {
      disposed = true;
      window.clearTimeout(timer);
    };
  }, [refreshStatus]);

  const updateBridge = (patch: Partial<BridgeConfig>) => {
    setForm((current) =>
      current
        ? { ...current, bridge: { ...current.bridge, ...patch } }
        : current,
    );
  };
  const handleReviewKeyChange = (value: string) => {
    setReviewKey(value);
    if (value) setClearReviewKey(false);
  };
  const handleClearReviewKey = () => {
    setReviewKey("");
    setClearReviewKey(true);
  };
  const updateComfy = (patch: Partial<ComfyConfig>) => {
    setForm((current) =>
      current ? { ...current, comfy: { ...current.comfy, ...patch } } : current,
    );
  };
  const updateGeneration = (patch: Partial<GenerationConfig>) => {
    setForm((current) =>
      current
        ? { ...current, generation: { ...current.generation, ...patch } }
        : current,
    );
  };

  async function persist(showNotice: boolean): Promise<ConfigView> {
    if (!form) throw new Error("配置尚未加载。");
    const saved = await saveConfig(
      toPayload(form, token, reviewKey, clearReviewKey),
    );
    setForm({
      ...saved,
      bridge: {
        ...saved.bridge,
        bearerToken: "",
        desktopReviewKey: "",
      },
    });
    setToken("");
    setReviewKey("");
    setClearReviewKey(false);
    setConfigError("");
    if (showNotice) setNotice({ kind: "ok", text: "配置已保存。" });
    return saved;
  }

  async function handleSave() {
    setBusy("save");
    setNotice(null);
    try {
      await persist(true);
      await refreshStatus();
    } catch (error) {
      setNotice({ kind: "error", text: errorText(error) });
    } finally {
      setBusy("");
    }
  }

  async function handleStart() {
    if (!form) {
      setNotice({ kind: "error", text: "配置尚未加载，无法启动工作器。" });
      return;
    }
    setBusy("start");
    setNotice({ kind: "info", text: "正在保存配置并启动工作器…" });
    try {
      await persist(false);
      const next = await startWorker();
      setStatus(next);
      setNotice({
        kind: "ok",
        text: "启动请求已接受；状态会自动刷新。",
      });
      await refreshStatus();
    } catch (error) {
      setNotice({ kind: "error", text: errorText(error) });
    } finally {
      setBusy("");
    }
  }

  async function handleStop() {
    setBusy("stop");
    setNotice({ kind: "info", text: "正在停止工作器并清理本程序启动的 ComfyUI…" });
    try {
      const next = await stopWorker();
      setStatus(next);
      setNotice({ kind: "ok", text: "工作器已停止。" });
    } catch (error) {
      setNotice({ kind: "error", text: errorText(error) });
    } finally {
      setBusy("");
    }
  }

  async function handleImport(file: File | null) {
    if (!file) return;
    try {
      const text = await file.text();
      const workflow = parseApiWorkflow(text);
      updateGeneration({
        workflowJson: workflow.json,
        positiveNodeId: workflow.detectedPositiveNodeId,
      });
      setImportName(file.name);
      setNotice({
        kind: "ok",
        text: `已导入 ${workflow.nodes.length} 个节点，正向节点 ${workflow.detectedPositiveNodeId}。保存后生效。`,
      });
    } catch (error) {
      setNotice({ kind: "error", text: `导入失败：${errorText(error)}` });
    }
  }

  function handleResetWorkflow() {
    updateGeneration({ workflowJson: "", positiveNodeId: "4" });
    setImportName("");
    setNotice({
      kind: "ok",
      text: "已恢复内置标准节点 SDXL 工作流，保存后生效。",
    });
  }

  function navigate(next: PageId) {
    setPage(next);
    setNotice(null);
    window.scrollTo({ top: 0, left: 0 });
  }

  return (
    <div className="app">
      <a className="skip-link" href="#main-content">
        跳到主要内容
      </a>

      <AppHeader
        page={page}
        onNavigate={navigate}
        status={status}
        theme={theme}
        onToggleTheme={() =>
          setTheme((current) => (current === "light" ? "dark" : "light"))
        }
      />

      <main id="main-content" className="page" tabIndex={-1}>
        {notice && (
          <NoticeBanner notice={notice} onClose={() => setNotice(null)} />
        )}

        {page === "status" && (
          <StatusPage
            status={status}
            configReady={form !== null}
            busy={busy}
            statusError={statusError}
            onStart={() => void handleStart()}
            onStop={() => void handleStop()}
            onRetryStatus={() => void refreshStatus()}
            onOpenConfig={() => navigate("config")}
          />
        )}

        {page === "review" && (
          <ReviewPage
            reviewKeySet={Boolean(form?.bridge.desktopReviewKeySet)}
            onOpenConfig={() => navigate("config")}
          />
        )}

        {page === "config" && (
          <ConfigPage
            form={form}
            loading={configLoading}
            error={configError}
            token={token}
            reviewKey={reviewKey}
            clearReviewKey={clearReviewKey}
            importName={importName}
            busy={busy}
            onRetry={() => void loadConfig()}
            onSave={() => void handleSave()}
            onTokenChange={setToken}
            onReviewKeyChange={handleReviewKeyChange}
            onClearReviewKey={handleClearReviewKey}
            onUpdateBridge={updateBridge}
            onUpdateComfy={updateComfy}
            onUpdateGeneration={updateGeneration}
            onImport={(file) => void handleImport(file)}
            onResetWorkflow={handleResetWorkflow}
          />
        )}

        {page === "assets" && <AssetsPage />}

        <footer className="app-footer">
          <span>
            Comfy Bridge Desktop v0.2.3 · 单实例 · 单任务并发 · 结果仅 PNG/JPEG
          </span>
          <span className="mono">
            {status.configPath || "配置路径加载后显示"}
          </span>
        </footer>
      </main>
    </div>
  );
}

