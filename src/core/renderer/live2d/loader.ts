/**
 * Live2D Cubism 运行时装载
 *
 * ## 为什么不能写成普通 import
 *
 * `live2dcubismcore.min.js` 是**经典脚本**（非 ESM），它把自己的 API 挂到全局
 * `Live2DCubismCore`。`pixi-live2d-display` 里的代码直接以裸标识符引用这个全局，
 * 所以必须**先注入脚本、再 import 库**，顺序反了会 ReferenceError。
 *
 * 因此整个流程是「注入 → 动态 import」，且两条路径都只在第一次用到 Live2D 皮肤时
 * 才发生：Spine / 静态图用户不会为它付首屏体积。
 *
 * ## 许可
 *
 * 该文件头部注明自己属于 Live2D EULA 里的 "Redistributable Code"，可以随应用分发，
 * 但**不得修改、不得作为独立库单独分发**，且必须保留原版权声明（文件自带）。
 * 详见 docs/07-LICENSING-STRATEGY.md §2.1。商用前需在 Live2D 官网注册。
 *
 * ## 为什么放 runtimes/ 而不是 src/
 *
 * 它是第三方专有二进制，不属于本项目 MIT 许可的源码范围。放在仓库根的 `runtimes/`
 * 并在 `?url` 里引用，构建时由 Vite 当静态资源原样发出，源码目录保持干净。
 */

import coreUrl from '@runtime/live2d-cubism-core/live2dcubismcore.min.js?url'

type PixiModule = typeof import('pixi.js')
type Live2DLibModule = typeof import('pixi-live2d-display/cubism4')

export interface Live2DRuntime {
  PIXI: PixiModule
  lib: Live2DLibModule
  /** Cubism Core 版本号，形如 `4.2.0`（诊断用） */
  coreVersion: string
}

declare global {
  interface Window {
    Live2DCubismCore?: {
      Version?: { csmGetVersion?: () => number }
      _isStarted?: boolean
    }
  }
}

let pending: Promise<Live2DRuntime> | null = null
let resolved: Live2DRuntime | null = null

/** 注入经典脚本，等它执行完 */
function injectCore(url: string): Promise<void> {
  return new Promise((resolve, reject) => {
    const el = document.createElement('script')
    el.src = url
    // 动态插入的脚本默认 async，显式关掉避免与后续依赖抢跑
    el.async = false
    el.dataset.cubismCore = '1'
    el.addEventListener('load', () => resolve(), { once: true })
    el.addEventListener(
      'error',
      () =>
        reject(
          new Error(
            'Cubism Core 加载失败。\n' +
              '请确认 runtimes/live2d-cubism-core/live2dcubismcore.min.js 存在，' +
              '该文件需从 Live2D 官网获取（见 docs/07-LICENSING-STRATEGY.md）。',
          ),
        ),
      { once: true },
    )
    document.head.appendChild(el)
  })
}

/** Core 里 csmGetVersion 把 (major<<24)|(minor<<16)|patch 打成一个整数 */
function readCoreVersion(): string {
  const raw = window.Live2DCubismCore?.Version?.csmGetVersion?.()
  if (typeof raw !== 'number' || !Number.isFinite(raw)) return 'unknown'
  const major = (raw >>> 24) & 0xff
  const minor = (raw >>> 16) & 0xff
  const patch = raw & 0xffff
  return `${major}.${minor}.${patch}`
}

/**
 * 加载 Live2D 运行时（幂等）
 *
 * 失败时清空缓存，下次调用会重试 —— 否则一次网络/磁盘抖动会让整个会话都用不了 Live2D。
 */
export function loadLive2DRuntime(): Promise<Live2DRuntime> {
  if (pending) return pending

  pending = (async () => {
    if (!window.Live2DCubismCore) {
      await injectCore(coreUrl)
    }
    if (!window.Live2DCubismCore) {
      throw new Error('Core 脚本已执行但没有产生 Live2DCubismCore 全局对象。')
    }

    // 两个包都只在真用到 Live2D 时才拉，Vite 会把它们切到独立 chunk
    const [PIXI, lib] = await Promise.all([
      import('pixi.js'),
      import('pixi-live2d-display/cubism4'),
    ])

    // 我们关掉了 autoUpdate、自己按 rAF 驱动，但库内部仍会读 ticker 做超时判定，
    // 不注册会刷 "No Ticker registered" 警告。
    lib.Live2DModel.registerTicker(PIXI.Ticker)

    const rt: Live2DRuntime = { PIXI, lib, coreVersion: readCoreVersion() }
    resolved = rt
    return rt
  })().catch((err: unknown) => {
    pending = null
    throw err
  })

  return pending
}

/** 已加载完成的运行时（未加载或加载中为 null），诊断用 */
export function currentLive2DRuntime(): Live2DRuntime | null {
  return resolved
}
