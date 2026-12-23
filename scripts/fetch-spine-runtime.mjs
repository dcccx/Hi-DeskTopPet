#!/usr/bin/env node
/**
 * 抓取官方 Spine 运行时（**仅开发期内置**）
 *
 * ## 为什么有这个脚本
 *
 * Spine Runtime 采用 Editor 许可：每个使用者都要自持 Spine Editor 授权，
 * 再分发时还要附许可声明。所以**发布包绝不含运行时**，正式流程是用户
 * 在「设置 → 渲染器」里自己导入（docs/07-LICENSING-STRATEGY.md §2.2 方案 A）。
 *
 * 但开发时每台机器都要手动导入一遍太碍事，所以这里把官方 npm 包的 iife
 * 产物抓到 `public/probe/spine-builtin/`，让开发环境开箱能出图：
 *
 *   - `public/probe/` 在 .gitignore 里 —— 不进仓库
 *   - `vite.config.ts` 里 `publicDir` 只在 serve 时为 `public`，build 时是 `false`
 *     —— **构建产物结构性拿不到这些文件**，不是靠人记得删
 *
 * 换句话说：「发布时排除」是构建配置的结果，不是一条待办事项。
 *
 * ## 用法
 *
 *   npm run fetch:spine            # 缺文件才下载
 *   npm run fetch:spine -- --force # 强制重下
 *
 * 只拉 4.x。3.8 不在 npm 上（GitHub 分支打包），且官方 3.8 产物是
 * core + canvas 两个文件、必须按序加载 —— 需要 3.8 时仍按文档导入一次即可。
 */

import { mkdir, readFile, readdir, writeFile } from 'node:fs/promises'
import { existsSync } from 'node:fs'
import { dirname, join, relative } from 'node:path'
import { fileURLToPath } from 'node:url'
import { gunzipSync } from 'node:zlib'

const ROOT = join(dirname(fileURLToPath(import.meta.url)), '..')
const TARGET_DIR = join(ROOT, 'public', 'probe', 'spine-builtin')
const REGISTRY = 'https://registry.npmjs.org'

/** 内置哪些版本。4.3 能读 4.0/4.1/4.2 的数据，反过来不行，所以两个都留。 */
const PACKAGES = [
  { name: '@esotericsoftware/spine-canvas', version: '4.3.13' },
  { name: '@esotericsoftware/spine-canvas', version: '4.0.31' },
]

/** npm 包内的 iife 产物路径（esbuild `--format=iife --global-name=spine`） */
const IIFE_FILE = 'dist/iife/spine-canvas.min.js'

const force = process.argv.includes('--force')

/** tarball 地址：@scope/name → /@scope/name/-/name-version.tgz */
function tarballUrl(name, version) {
  const base = name.slice(name.lastIndexOf('/') + 1)
  return `${REGISTRY}/${name}/-/${base}-${version}.tgz`
}

/**
 * 最小 tar 解包
 *
 * 不调外部 `tar`：npm 脚本在 Windows 下走 cmd.exe，PATH 里的 tar 版本和行为
 * 不统一（bsdtar / GNU tar 都有），为省一个依赖去猜环境不值得。
 */
function untarGz(buffer) {
  const tar = gunzipSync(buffer)
  const out = new Map()
  let offset = 0

  while (offset + 512 <= tar.length) {
    const header = tar.subarray(offset, offset + 512)
    // 连续两个全零块表示归档结束
    if (header.every((byte) => byte === 0)) break

    const name = cstr(header, 0, 100)
    const prefix = cstr(header, 345, 155)
    const size = parseInt(cstr(header, 124, 12).trim(), 8) || 0
    const type = String.fromCharCode(header[156] || 0x30)
    const start = offset + 512
    const isFile = type === '0' || type === '\0'

    if (isFile) {
      const path = prefix ? `${prefix}/${name}` : name
      out.set(path, tar.subarray(start, start + size))
    }

    offset = start + Math.ceil(size / 512) * 512
  }

  return out
}

function cstr(buffer, start, length) {
  const slice = buffer.subarray(start, start + length)
  const end = slice.indexOf(0)
  return slice.subarray(0, end === -1 ? slice.length : end).toString('utf8')
}

async function download(name, version) {
  const url = tarballUrl(name, version)
  const res = await fetch(url)
  if (!res.ok) throw new Error(`下载失败：HTTP ${res.status} ${url}`)
  return Buffer.from(await res.arrayBuffer())
}

/** 一个版本是否已完整落盘（脚本可重复执行） */
async function isComplete(version) {
  const dir = join(TARGET_DIR, version)
  return existsSync(join(dir, 'spine-canvas.min.js')) && existsSync(join(dir, 'manifest.json'))
}

async function installOne(pkg) {
  const { name, version } = pkg
  const major = Number.parseInt(version, 10)
  const dir = join(TARGET_DIR, version)

  if (!force && (await isComplete(version))) {
    console.log(`[spine] 已存在，跳过：${relative(ROOT, dir)}`)
    return null
  }

  console.log(`[spine] 下载 ${name}@${version}`)
  const files = untarGz(await download(name, version))

  const script = files.get(`package/${IIFE_FILE}`)
  if (!script) {
    throw new Error(`包里没有 ${IIFE_FILE}，上游产物结构变了？`)
  }
  // 140–200KB 量级；明显偏小说明拿到的是错误页或占位
  if (script.byteLength < 50_000) {
    throw new Error(`iife 产物只有 ${script.byteLength} 字节，疑似不完整`)
  }

  const license = files.get('package/LICENSE')
  const meta = files.get('package/package.json')

  await mkdir(dir, { recursive: true })
  await writeFile(join(dir, 'spine-canvas.min.js'), script)
  if (license) await writeFile(join(dir, 'LICENSE'), license)
  if (meta) await writeFile(join(dir, 'package.json'), meta)

  const manifest = {
    kind: 'spine',
    version,
    major,
    renderer: 'canvas',
    files: ['spine-canvas.min.js'],
    namespace: 'top',
    self_contained: true,
    license_present: Boolean(license),
    origin: `npm:${name}@${version}`,
    dir: `/probe/spine-builtin/${version}`,
    size_bytes: script.byteLength,
  }
  await writeFile(join(dir, 'manifest.json'), `${JSON.stringify(manifest, null, 2)}\n`)

  console.log(
    `[spine] 已写入 ${relative(ROOT, dir)}（${Math.round(script.byteLength / 1024)} KB` +
      `${license ? '，含 LICENSE' : '，上游未附 LICENSE'}）`,
  )
  return manifest
}

/**
 * 目录清单
 *
 * 前端靠它知道「本机现在内置了哪些版本」，再逐个探测文件是否真的可达。
 * 只写磁盘上确实存在的条目 —— 单独删掉某个版本目录后，清单里也不该再有它。
 */
async function writeCatalog() {
  const entries = []
  const versions = await readdir(TARGET_DIR).catch(() => [])

  for (const version of versions.sort().reverse()) {
    const file = join(TARGET_DIR, version, 'manifest.json')
    try {
      entries.push(JSON.parse(await readFile(file, 'utf8')))
    } catch {
      // 不是版本目录（catalog.json 自己、半截目录）就跳过
    }
  }

  await mkdir(TARGET_DIR, { recursive: true })
  await writeFile(join(TARGET_DIR, 'catalog.json'), `${JSON.stringify(entries, null, 2)}\n`)
  console.log(`[spine] catalog.json：${entries.length} 个版本`)
}

async function main() {
  const installed = []
  for (const pkg of PACKAGES) {
    const manifest = await installOne(pkg)
    if (manifest) installed.push(manifest)
  }
  await writeCatalog()

  console.log(
    '[spine] 这些文件仅用于本机开发调试：public/probe/ 不入库，' +
      'vite build 时 publicDir=false，安装包里不会出现。',
  )
  console.log('[spine] 正式分发仍要求用户自备运行时，见 docs/07-LICENSING-STRATEGY.md §2.2。')
}

main().catch((err) => {
  console.error(`[spine] ${err.message}`)
  console.error('[spine] 内置运行时是可选的：失败不影响启动，只是 Spine 皮肤会要求先导入运行时。')
  process.exitCode = 1
})
