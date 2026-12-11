import { defineConfig } from "vite";
import react from "@vitejs/plugin-react";

// Tauri 只加载本地构建产物；开发服务器固定端口，避免与 Tauri devUrl 漂移。
export default defineConfig({
  plugins: [react()],
  clearScreen: false,
  server: {
    port: 1420,
    strictPort: true,
    host: "127.0.0.1",
  },
  build: {
    target: "chrome105",
    outDir: "dist",
    emptyOutDir: true,
    sourcemap: false,
  },
});
