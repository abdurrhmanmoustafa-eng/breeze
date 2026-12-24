import react from "@vitejs/plugin-react";
import { defineConfig } from "vite";

export default defineConfig({
  plugins: [react()],
  clearScreen: false,
  server: { port: 1420, strictPort: true, host: "127.0.0.1", watch: { ignored: ["**/target/**", "**/vendor/**", "**/crates/**", "**/src-tauri/**"] } },
  // WebView2 is always a current Chromium.
  build: { target: "chrome130", chunkSizeWarningLimit: 900 },
});
