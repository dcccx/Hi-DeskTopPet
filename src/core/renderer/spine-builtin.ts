import type { RuntimePack } from './runtime-loader'
import { runtimeScriptUrl } from './runtime-loader'

/**
 * 开发期内置的 Spine 运行时
 *
 * ## 它是什么
 *
 * `scripts/fetch-spine-runtime.mjs` 从官方 npm 包抓下来的 iife 产物，放在
 * `public/probe/spine-builtin/<version>/`，附一份 `catalog.json` 描述有哪些版本。
 * 目的是**开发时不用每次手动导入运行时**就能看 Spine 皮肤。
 *
 * ## 为什么它一定进不了发布包
 *
 * 三道独立的拦截，任一成立都不会分发出去：
 *   1. `import.meta.env.DEV` 为假时本模块直接返回空（生产 bundle 里这段被折叠）
 *   2. 目录在 `public/probe/` 下，而 `.gitignore` 忽略整个 `public/probe/`
 *   3. `vite.config.ts` 里 `publicDir` 只在 serve 时为真，build 时为 `false`
 *      —— 构建产物里根本没有这些文件，请求只会 404
 *
 * 第 3 条是结构性的：**不靠人记得删**。许可依据见 docs/07-LICENSING-STRATEGY.md §2.2。
 *
 * ## 与「用户导入」的关系
 *
 * 优先级低于用户导入：`createRenderer` 只在后端 `runtimes_resolve` 返回空时才看这里。
 * 用户导入了对应主版本的包，用的永远是用户的包（版本更贴、来源可审计）。
 */

const CATALOG_URL = '/probe/spine-builtin/catalog.json'

/** 一次会话内只读一次目录清单；失败也记住，避免每次换肤都打一次 404 */
let cache: Promise<RuntimePack[]> | null = null

/** 本机可用的内置运行时（非开发环境恒为空数组） */
export function builtinSpinePacks(): Promise<RuntimePack[]> {
  if (!import.meta.env.DEV) return Promise.resolve([])
  cache ??= readCatalog()
  return cache
}

/**
 * 选一个内置运行时。
 *
 * 优先按素材的 `spineVersion` 精确匹配到**同 minor 版本**：4.0.x 素材用 4.0.31，
 * 4.3.x 素材用 4.3.13。原因：4.x 内部二进制 `.skel` 不保证向后兼容 ——
 * 4.3 运行时读 4.0 导出的 `.skel` 会在骨架解析时抛 `boneData cannot be null`
 * （4.3 能读 4.0/4.1/4.2 只对 **JSON** 成立，二进制格式不行）。
 *
 * 没有精确版本信息时才退回「同主版本取最高」的老行为。
 */
export async function builtinSpineForSkin(
  spineVersion: string | undefined,
  major: number,
): Promise<RuntimePack | null> {
  const packs = (await builtinSpinePacks()).filter((pack) => pack.major === major)
  if (packs.length === 0) return null

  const wanted = minorOf(spineVersion)
  if (wanted !== null) {
    const exact = packs.filter(
      (pack) => majorOf(pack.version) === major && minorOf(pack.version) === wanted,
    )
    if (exact.length > 0) {
      exact.sort((a, b) => compareVersion(b.version, a.version))
      return exact[0] ?? null
    }
  }

  packs.sort((a, b) => compareVersion(b.version, a.version))
  return packs[0] ?? null
}

/** 兼容旧调用方：只按主版本取最高 */
export async function builtinSpineForMajor(major: number): Promise<RuntimePack | null> {
  return builtinSpineForSkin(undefined, major)
}

function majorOf(version: string): number {
  return Number.parseInt(version.split('.')[0] ?? '', 10) || 0
}

function minorOf(version: string | undefined): number | null {
  if (!version) return null
  const part = version.split('.')[1]
  if (part === undefined) return null
  const n = Number.parseInt(part, 10)
  return Number.isNaN(n) ? null : n
}

/**
 * 读清单并逐条探测可达性
 *
 * 只看清单不够：目录可能被单独删掉一部分，而 `catalog.json` 还留着条目。
 * 探测存在性再返回，才能保证「报告可用」和「真的能加载」是一回事。
 */
async function readCatalog(): Promise<RuntimePack[]> {
  try {
    const res = await fetch(CATALOG_URL, { cache: 'no-store' })
    if (!res.ok) return []

    const raw = (await res.json()) as RuntimePack[]
    if (!Array.isArray(raw)) return []

    const packs = raw.map(normalize).filter((pack): pack is RuntimePack => pack !== null)
    const checks = await Promise.all(
      packs.map(async (pack) => ((await reachable(pack)) ? pack : null)),
    )
    return checks.filter((pack): pack is RuntimePack => pack !== null)
  } catch {
    // 没跑过 fetch 脚本、或纯浏览器环境 —— 都属于「没有内置」，不是错误
    return []
  }
}

/** 清单里的 `dir` 是站点相对路径，加载器要的是绝对 URL */
function normalize(raw: RuntimePack): RuntimePack | null {
  if (!raw || typeof raw.version !== 'string' || !Array.isArray(raw.files)) return null
  if (raw.files.length === 0) return null
  try {
    return { ...raw, dir: new URL(raw.dir, window.location.href).href.replace(/\/+$/, '') }
  } catch {
    return null
  }
}

async function reachable(pack: RuntimePack): Promise<boolean> {
  const first = pack.files[0]
  if (!first) return false
  try {
    const res = await fetch(runtimeScriptUrl(pack, first), { method: 'HEAD' })
    return res.ok
  } catch {
    return false
  }
}

/** 版本号按数字段比较（"4.3.13" > "4.0.31"，字符串比较会得出相反结论） */
function compareVersion(a: string, b: string): number {
  const pa = a.split('.').map((part) => Number.parseInt(part, 10) || 0)
  const pb = b.split('.').map((part) => Number.parseInt(part, 10) || 0)
  for (let i = 0; i < Math.max(pa.length, pb.length); i += 1) {
    const diff = (pa[i] ?? 0) - (pb[i] ?? 0)
    if (diff !== 0) return diff
  }
  return 0
}
