/**
 * Spine 运行时加载器
 *
 * ## 为什么运行时不能随安装包分发
 *
 * Spine Runtime 采用 Editor 许可：每个使用本产品的用户都必须自己持有
 * Spine Editor 许可，再分发时还必须附带许可声明。所以运行时由用户自备，
 * 放到本地目录后由应用动态加载。详见 docs/07-LICENSING-STRATEGY.md
 *
 * ## 为什么需要 manifest
 *
 * 3.8 与 4.x 的官方产物形态不同，加载方式也不同：
 *
 * | | 3.8.75 | 4.3.13 |
 * |---|---|---|
 * | 文件 | `spine-core.js` + `spine-canvas.js`，必须按序 | `dist/iife/spine-canvas.min.js` 单文件自包含 |
 * | 全局 | UMD → `window.spine` | `var spine = (() => …)()` → `window.spine` |
 *
 * 后端导入时已把「加载哪些文件、什么顺序」写进 manifest，前端只照着做。
 *
 * ## 版本共存策略
 *
 * 脚本都是经典脚本（非 ESM），会写全局 `window.spine`。同一窗口内不能同时
 * 存在两个主版本，因此切换版本前先卸载旧全局。桌面宠物同一时刻只显示一个角色，
 * 而不同窗口本身就是独立 WebView 上下文，所以这个约束不影响功能。
 */

import { convertFileSrc } from '@tauri-apps/api/core'

/** 与后端 `RuntimeManifest` 对齐 */
export interface RuntimePack {
  kind: string
  version: string
  major: number
  renderer: string
  /** 需要按序注入的脚本文件名 */
  files: string[]
  /** 渲染器挂载位置 */
  namespace: 'canvas' | 'top' | 'webgl'
  /** 脚本是否自包含 */
  self_contained: boolean
  license_present: boolean
  origin: string
  /** 包目录绝对路径 */
  dir: string
  size_bytes: number
}

/** 加载完成的运行时 */
export interface SpineRuntime {
  /** `window.spine`，运行时命名空间 */
  ns: Record<string, unknown>
  pack: RuntimePack
}

declare global {
  interface Window {
    spine?: Record<string, unknown>
  }
}

let active: SpineRuntime | null = null

/** 把包内文件转成可加载的 URL（开发内置包也走这条，见 spine-builtin.ts） */
export function runtimeScriptUrl(pack: RuntimePack, file: string): string {
  const dir = pack.dir.replace(/\\/g, '/').replace(/\/+$/, '')
  // 探针 / 开发模式下直接给 http 前缀，避免依赖 Tauri 的 asset 协议
  if (/^https?:/i.test(dir)) return `${dir}/${file}`
  try {
    return convertFileSrc(`${dir}/${file}`)
  } catch {
    // 非 Tauri 环境（纯浏览器调试）降级为原路径
    return `${dir}/${file}`
  }
}

/** 注入经典脚本，保证按调用顺序执行 */
function injectScript(url: string): Promise<void> {
  return new Promise((resolve, reject) => {
    const el = document.createElement('script')
    el.src = url
    // 动态插入的脚本默认 async，显式关掉才能保证 core 先于 canvas 执行
    el.async = false
    el.dataset.spine = url
    el.addEventListener('load', () => resolve(), { once: true })
    el.addEventListener(
      'error',
      () =>
        reject(
          new Error(
            `运行时脚本加载失败：${url}\n` +
              '可能是运行时目录已被移动或删除，请在「设置 → 渲染器」中重新导入。',
          ),
        ),
      { once: true },
    )
    document.head.appendChild(el)
  })
}

/** 卸载已加载的运行时（切换主版本前必须调用） */
export function unloadSpineRuntime(): void {
  document.querySelectorAll('script[data-spine]').forEach((el) => el.remove())
  // 运行时脚本用 `var spine = …` 或 UMD 方式挂全局，这类属性不可配置，
  // 严格模式下 delete 会抛 TypeError，因此改为赋 undefined。
  try {
    delete window.spine
  } catch {
    // 忽略：var 声明的全局属性无法删除，下面的赋值已经足够让新版本覆盖
  }
  window.spine = undefined
  active = null
}

/** 校验运行时导出了必需的符号 */
function verifyNamespace(ns: Record<string, unknown>, pack: RuntimePack): void {
  const required = ['Skeleton', 'SkeletonJson', 'AnimationState', 'AnimationStateData', 'Vector2']
  const missing = required.filter((key) => typeof ns[key] !== 'function')
  if (missing.length > 0) {
    throw new Error(
      `运行时缺少必要的类：${missing.join(', ')}。该文件可能不是完整的 Spine 运行时。`,
    )
  }

  const renderer =
    pack.namespace === 'top'
      ? ns.SkeletonRenderer
      : (ns[pack.namespace] as Record<string, unknown> | undefined)?.SkeletonRenderer

  if (typeof renderer !== 'function') {
    throw new Error(
      `运行时中找不到 ${pack.namespace === 'top' ? 'spine.SkeletonRenderer' : `spine.${pack.namespace}.SkeletonRenderer`}。` +
        `已加载的版本是 ${pack.version}，与 manifest 记录的挂载位置不符。`,
    )
  }
}

/**
 * 加载指定运行时包
 *
 * 同一版本重复调用直接复用；版本不同会先卸载旧全局再加载。
 */
export async function loadSpineRuntime(pack: RuntimePack): Promise<SpineRuntime> {
  if (active && active.pack.version === pack.version) {
    return active
  }
  if (active) {
    unloadSpineRuntime()
  }

  for (const file of pack.files) {
    await injectScript(runtimeScriptUrl(pack, file))
  }

  const ns = window.spine
  if (!ns) {
    throw new Error(
      '脚本已加载但没有产生 spine 全局对象。请确认导入的是官方 Spine 运行时，' +
        '而不是某个依赖 ESM 的 npm dist 目录（应指向 dist/iife）。',
    )
  }

  verifyNamespace(ns, pack)
  active = { ns, pack }
  return active
}

/** 当前已加载的运行时（未加载时为 null） */
export function currentRuntime(): SpineRuntime | null {
  return active
}
