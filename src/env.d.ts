/// <reference types="vite/client" />

/**
 * 专有运行时以「静态资源」方式引入
 *
 * Cubism Core 不能当普通依赖 import —— 它是挂在全局的经典脚本，
 * 由 `src/core/renderer/live2d/loader.ts` 用 `?url` 拿到地址后手动注入 <script>。
 * 这里补一条声明，让 `?url` 导入在 tsc 下有类型。
 */
declare module '*?url' {
  const url: string
  export default url
}
