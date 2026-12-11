export type Theme = "light" | "dark";

const STORAGE_KEY = "comfy-bridge-desktop.theme";

/** 首次启动固定浅色；只有用户主动切到深色后才在本地记住。 */
export function readStoredTheme(): Theme {
  try {
    return window.localStorage.getItem(STORAGE_KEY) === "dark" ? "dark" : "light";
  } catch {
    return "light";
  }
}

export function applyTheme(theme: Theme): void {
  document.documentElement.dataset.theme = theme;
  document.documentElement.style.colorScheme = theme;
}

export function persistTheme(theme: Theme): void {
  try {
    window.localStorage.setItem(STORAGE_KEY, theme);
  } catch {
    // 本地存储不可用时，本次会话仍保持当前主题。
  }
}
