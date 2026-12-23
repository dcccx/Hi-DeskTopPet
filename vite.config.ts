import { defineConfig } from 'vite'
import react from '@vitejs/plugin-react'
import tailwindcss from '@tailwindcss/vite'
import { fileURLToPath, URL } from 'node:url'

// Tauri expects a fixed port and does not want vite to obscure rust errors
const host = process.env.TAURI_DEV_HOST

export default defineConfig(({ command }) => ({
  plugins: [react(), tailwindcss()],
  // public/probe 只放本地验证素材（Spine 运行时与测试皮肤，约 9MB）。
  // dev 下需要它可访问，build 时必须排除，否则会进安装包。
  publicDir: command === 'serve' ? 'public' : false,
  resolve: {
    alias: {
      '@': fileURLToPath(new URL('./src', import.meta.url)),
      // 专有运行时（Cubism Core）放在仓库根的 runtimes/，不进 src，
      // 以免被 MIT 许可的源码目录吸收；构建时由 Vite 当静态资源发出去。
      '@runtime': fileURLToPath(new URL('./runtimes', import.meta.url)),
    },
  },
  // Tauri uses rust for the main loop, so we need to disable the browser's sourcemap
  clearScreen: false,
  server: {
    // 端口选择说明：
    // Windows 会保留一批动态端口段（1076-1875 等），落在这些段里的端口
    // 会出现 "listen EACCES: permission denied"。
    // 1420 正好落在 1376-1475 段内，因此改用 5173 之外的 24720。
    port: 24720,
    strictPort: true,
    host: host || false,
    hmr: host
      ? {
          protocol: 'ws',
          host,
          port: 24721,
        }
      : undefined,
    watch: {
      ignored: ['**/src-tauri/**'],
    },
  },
  envPrefix: ['VITE_', 'TAURI_'],
  build: {
    target: 'chrome105',
    minify: !process.env.TAURI_ENV_DEBUG ? 'esbuild' : false,
    sourcemap: !!process.env.TAURI_ENV_DEBUG,
    chunkSizeWarningLimit: 1500,
  },
}))
