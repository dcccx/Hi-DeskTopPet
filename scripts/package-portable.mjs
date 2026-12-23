#!/usr/bin/env node
/**
 * 便携版打包：把 release 的 exe 与许可 / 说明文件压成一个免安装 zip
 *
 * 前置：先跑 `npm run tauri:build`（release exe 在 src-tauri/target/release/hi-desktop-pet.exe）。
 * 输出：src-tauri/target/release/bundle/portable/Hi-DesktopPet_<version>_x64-portable.zip
 *
 * 便携版只带程序本体与许可 / 说明文件，**故意不包含 data/ 与 pet_skin/**：
 * 个人数据目录按需自己放进解压目录（见 docs/14 §8.1），发布包保持干净可分发。
 *
 * 为什么 exe 改名成 Hi-DesktopPet.exe 而不是 hi-desktop-pet.exe：Windows 任务管理器 /
 * 属性页显示的是文件名，大小写一致更规整；Tauri 的 release 产物本身不依赖 exe 名。
 * 打 zip 用系统自带 PowerShell Compress-Archive（不引第三方归档依赖）。
 */

import { execFileSync } from 'node:child_process'
import { cpSync, existsSync, mkdirSync, readFileSync, rmSync } from 'node:fs'
import { dirname, join } from 'node:path'
import { fileURLToPath } from 'node:url'

const ROOT = join(dirname(fileURLToPath(import.meta.url)), '..')
const PKG = JSON.parse(readFileSync(join(ROOT, 'package.json'), 'utf8'))
const EXE = join(ROOT, 'src-tauri', 'target', 'release', 'hi-desktop-pet.exe')
const OUT_DIR = join(ROOT, 'src-tauri', 'target', 'release', 'bundle', 'portable')
const STAGING = join(OUT_DIR, `Hi-DesktopPet_${PKG.version}_x64-portable`)
const ZIP = `${STAGING}.zip`
const FILES = ['LICENSE', 'NOTICE', 'README.md', 'README.en.md']

if (!existsSync(EXE)) {
  console.error(`[portable] 找不到 ${EXE}`)
  console.error('[portable] 请先运行 npm run tauri:build 生成 release 可执行文件')
  process.exit(1)
}

rmSync(STAGING, { recursive: true, force: true })
rmSync(ZIP, { force: true })
mkdirSync(STAGING, { recursive: true })

cpSync(EXE, join(STAGING, 'Hi-DesktopPet.exe'))
for (const name of FILES) {
  const src = join(ROOT, name)
  if (!existsSync(src)) {
    console.error(`[portable] 缺少 ${name}`)
    process.exit(1)
  }
  cpSync(src, join(STAGING, name))
}

if (process.platform === 'win32') {
  const cmd = `Compress-Archive -Path '${STAGING}\\*' -DestinationPath '${ZIP}' -Force`
  execFileSync('powershell', ['-NoProfile', '-NonInteractive', '-Command', cmd], {
    stdio: 'inherit',
  })
} else {
  execFileSync('zip', ['-qr', ZIP, '.'], { cwd: STAGING, stdio: 'inherit' })
}

console.log(`[portable] 已生成 ${ZIP}`)
