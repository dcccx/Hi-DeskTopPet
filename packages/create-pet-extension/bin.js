#!/usr/bin/env node
/**
 * create-pet-extension — Hi-DesktopPet 扩展脚手架
 *
 * 用法：
 *   node packages/create-pet-extension/bin.js <目录> [--template widget-script|behavior|widget-declarative]
 *                                              [--name "显示名"] [--id com.example.xxx]
 *   npx create-pet-extension my-widget
 *
 * 生成一个可直接被「设置 → 扩展 → 开发目录」加载的扩展目录：
 *   复制模板 → 替换 ext.json 的 id / name → 补一个扩展侧 package.json（带 pet-extension-types 类型依赖提示）。
 */
import fs from 'node:fs'
import path from 'node:path'
import { fileURLToPath } from 'node:url'

const HERE = path.dirname(fileURLToPath(import.meta.url))
const TEMPLATES_DIR = path.join(HERE, 'templates')

const TEMPLATES = {
  'widget-script': {
    label: '脚本型小工具（widget.render 视图树 + widget:action 事件）',
    hint: '打开小工具库把「计数器」加到桌面，点 +1 / -1 试试',
  },
  behavior: {
    label: '交互行为（监听宠物点击 / 双击 / 悬停 / 空闲事件）',
    hint: '单击宠物后在扩展页「扩展调试日志」里看输出',
  },
  'widget-declarative': {
    label: '声明式小工具（复用宿主内置时钟组件）',
    hint: '打开小工具库把「时钟」加到桌面',
  },
}

const USAGE = `create-pet-extension — 生成一个 Hi-DesktopPet 扩展目录

用法：
  create-pet-extension <目录> [选项]

选项：
  -t, --template <名称>   模板：${Object.keys(TEMPLATES).join(' | ')}（默认 widget-script）
  -n, --name <显示名>     ext.json 的 name（默认取目录名）
      --id <反域名>       ext.json 的 id（默认 com.example.<目录名>）
      --list              列出可用模板
  -h, --help              显示本帮助

示例：
  npx create-pet-extension my-widget
  npx create-pet-extension pet-clicker --template behavior --name "点击反应"
  node packages/create-pet-extension/bin.js my-clock -t widget-declarative
`

function fail(message) {
  console.error(`✗ ${message}`)
  process.exit(1)
}

function parseArgs(argv) {
  const out = {
    target: null,
    template: 'widget-script',
    name: null,
    id: null,
    help: false,
    list: false,
  }
  const takeValue = (flag, i) => {
    const value = argv[i + 1]
    if (value === undefined || value.startsWith('-')) fail(`${flag} 需要一个值`)
    return value
  }
  for (let i = 0; i < argv.length; i += 1) {
    const arg = argv[i]
    if (arg === '-h' || arg === '--help') out.help = true
    else if (arg === '--list') out.list = true
    else if (arg === '-t' || arg === '--template') {
      out.template = takeValue(arg, i)
      i += 1
    } else if (arg === '-n' || arg === '--name') {
      out.name = takeValue(arg, i)
      i += 1
    } else if (arg === '--id') {
      out.id = takeValue(arg, i)
      i += 1
    } else if (arg.startsWith('-')) fail(`未知选项：${arg}\n\n${USAGE}`)
    else if (out.target === null) out.target = arg
    else fail(`多余的参数：${arg}`)
  }
  return out
}

function slugify(input) {
  const cleaned = String(input)
    .toLowerCase()
    .replace(/[^a-z0-9]+/g, '-')
    .replace(/^-+|-+$/g, '')
  return cleaned.slice(0, 40) || 'my-extension'
}

function validateId(id) {
  const n = Array.from(id).length
  if (n < 3 || n > 64) return 'id 长度需在 3–64 之间'
  if (!/^[a-z0-9._-]+$/.test(id)) return 'id 只能用小写字母、数字与 . _ -'
  if (id.includes('..')) return 'id 不能有连续的点'
  if (/^[._-]|[._-]$/.test(id)) return 'id 首尾不能是 . _ -'
  const segments = id.split('.')
  if (segments.length < 2) return 'id 至少两段（反域名写法，如 com.example.my-widget）'
  if (segments.some((s) => s.length === 0)) return 'id 有点号分隔出空段'
  return null
}

function validateName(name) {
  const n = Array.from(name).length
  if (n < 1 || n > 60) return 'name 长度需在 1–60 之间'
  if (/[\u0000-\u001f\u007f]/.test(name)) return 'name 不能含控制字符'
  return null
}

function copyDir(from, to, skip = new Set()) {
  fs.mkdirSync(to, { recursive: true })
  for (const entry of fs.readdirSync(from, { withFileTypes: true })) {
    const src = path.join(from, entry.name)
    const rel = path.relative(TEMPLATES_DIR, src).split(path.sep).join('/')
    if (skip.has(rel)) continue
    const dest = path.join(to, entry.name)
    if (entry.isDirectory()) copyDir(src, dest, skip)
    else if (entry.isFile()) fs.copyFileSync(src, dest)
  }
}

function main() {
  const args = parseArgs(process.argv.slice(2))
  if (args.help) {
    console.log(USAGE)
    return
  }
  if (args.list) {
    for (const [name, info] of Object.entries(TEMPLATES)) {
      console.log(`  ${name.padEnd(20)} ${info.label}`)
    }
    return
  }
  if (!args.target) fail(`缺少目标目录\n\n${USAGE}`)
  const template = TEMPLATES[args.template]
  if (!template) {
    fail(`未知模板「${args.template}」。可用：${Object.keys(TEMPLATES).join(' / ')}`)
  }

  const target = path.resolve(process.cwd(), args.target)
  if (fs.existsSync(target)) {
    const entries = fs.readdirSync(target)
    if (entries.length > 0) fail(`目标目录已存在且非空：${target}`)
  }

  const base = path.basename(target)
  const id = args.id ?? `com.example.${slugify(base)}`
  const name = (args.name ?? base).trim() || '我的扩展'
  const idError = validateId(id)
  if (idError) fail(`--id 不合法：${idError}`)
  const nameError = validateName(name)
  if (nameError) fail(`--name 不合法：${nameError}`)

  const templateDir = path.join(TEMPLATES_DIR, args.template)
  if (!fs.existsSync(path.join(templateDir, 'ext.json'))) {
    fail(`模板缺失：${templateDir}`)
  }
  copyDir(templateDir, target)

  // 替换 ext.json 的 id / name
  const manifestPath = path.join(target, 'ext.json')
  let manifest
  try {
    manifest = JSON.parse(fs.readFileSync(manifestPath, 'utf8'))
  } catch (err) {
    fail(`模板 ext.json 解析失败：${err.message}`)
  }
  manifest.id = id
  manifest.name = name
  fs.writeFileSync(manifestPath, `${JSON.stringify(manifest, null, 2)}\n`, 'utf8')

  // 扩展侧 package.json：仅开发期类型提示，不引入运行时依赖
  const pkgPath = path.join(target, 'package.json')
  if (!fs.existsSync(pkgPath)) {
    const pkg = {
      name: slugify(base),
      version: manifest.version,
      private: true,
      description: manifest.description ?? '',
      devDependencies: {
        'pet-extension-types': '^1.0.0',
      },
    }
    fs.writeFileSync(pkgPath, `${JSON.stringify(pkg, null, 2)}\n`, 'utf8')
  }

  // 类型提示文件：让 .js 脚本里的 bridge 有补全
  const typesPath = path.join(target, 'types.d.ts')
  fs.writeFileSync(typesPath, '/// <reference types="pet-extension-types/global" />\n', 'utf8')

  const rel = path.relative(process.cwd(), target) || '.'
  console.log(`✓ 已创建扩展目录：${rel}`)
  console.log(`  模板：${args.template} — ${template.label}`)
  console.log(`  id：${id}`)
  console.log(`  name：${name}`)
  console.log('')
  console.log('下一步：')
  console.log(`  1. 启动桌面端（START-DEV.bat），进入「设置 → 扩展 → 开发目录」，选择：${target}`)
  console.log(`  2. 修改目录里的文件保存后会自动热重载；${template.hint}`)
  console.log('  3. 调试输出可在扩展页「扩展调试日志」查看（脚本里用 bridge.log(level, message)）')
  console.log('  4. 分发时把目录内容压成 zip 并把扩展名改为 .petpack（根目录必须有 ext.json）')
  console.log('  5. 需要类型补全时在扩展目录执行 npm i（devDependencies 已带 pet-extension-types）')
}

main()
