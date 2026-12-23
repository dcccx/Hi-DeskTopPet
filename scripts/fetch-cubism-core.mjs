#!/usr/bin/env node
/**
 * 抓取 Live2D Cubism Core 运行时
 *
 * 为什么需要这一步：`live2dcubismcore.min.js` 是 Live2D 的专有二进制
 * （EULA 里的 "Redistributable Code"），不在本项目 MIT 源码范围内，
 * 因此**不提交进仓库**（见 .gitignore）。但 Vite 构建时以
 * `@runtime/live2d-cubism-core/live2dcubismcore.min.js?url` 静态引用它，
 * 文件缺失会让整个构建（包括只用 Spine 的人）失败。
 *
 * 所以：克隆后先跑一次 `npm run fetch:cubism`。
 *
 * 用法：
 *   node scripts/fetch-cubism-core.mjs           # 缺文件才下载
 *   node scripts/fetch-cubism-core.mjs --force   # 强制重新下载
 *
 * 许可提醒：该文件可以随应用一起分发，但不得修改、不得单独再分发；
 * 商用需要在 Live2D 官网注册。详见 docs/07-LICENSING-STRATEGY.md §2.1。
 */

import { createHash } from 'node:crypto'
import { mkdir, readFile, writeFile } from 'node:fs/promises'
import { dirname, join, relative } from 'node:path'
import { fileURLToPath } from 'node:url'

const ROOT = join(dirname(fileURLToPath(import.meta.url)), '..')
const TARGET = join(ROOT, 'runtimes', 'live2d-cubism-core', 'live2dcubismcore.min.js')

/** 官方 CDN；换域名时同步更新 docs/07-LICENSING-STRATEGY.md */
const SOURCE = 'https://cubism.live2d.com/sdk-web/cubismcore/live2dcubismcore.min.js'

/** 已知版本，仅用于提示，不参与校验（官方会原地更新同一 URL） */
const EXPECTED_MIN_BYTES = 200_000

const force = process.argv.includes('--force')

/** Windows 上 schannel 取不到吊销列表时 curl/fetch 会直接失败，这里统一给出提示 */
async function main() {
  const rel = relative(ROOT, TARGET)

  if (!force) {
    const existing = await readFile(TARGET).catch(() => null)
    if (existing && existing.byteLength > EXPECTED_MIN_BYTES) {
      console.log(`[cubism] 已存在，跳过：${rel}（${existing.byteLength} 字节）`)
      return
    }
  }

  console.log(`[cubism] 下载 ${SOURCE}`)
  const res = await fetch(SOURCE)
  if (!res.ok) {
    throw new Error(`下载失败：HTTP ${res.status} ${res.statusText}`)
  }

  const buf = Buffer.from(await res.arrayBuffer())
  if (buf.byteLength < EXPECTED_MIN_BYTES) {
    throw new Error(`下载内容异常：只有 ${buf.byteLength} 字节，可能拿到的是错误页`)
  }

  await mkdir(dirname(TARGET), { recursive: true })
  await writeFile(TARGET, buf)

  const md5 = createHash('md5').update(buf).digest('hex')
  console.log(`[cubism] 已写入 ${rel}`)
  console.log(`[cubism] 大小 ${buf.byteLength} 字节  md5 ${md5}`)
  console.log('[cubism] 该文件属 Live2D 专有运行时：可随本应用分发，不得修改、不得单独再分发。')
}

main().catch((err) => {
  console.error(`[cubism] ${err.message}`)
  console.error('[cubism] 手动方案：浏览器打开下面的地址另存到 runtimes/live2d-cubism-core/ 目录')
  console.error(`[cubism]   ${SOURCE}`)
  process.exitCode = 1
})
