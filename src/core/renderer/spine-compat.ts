/**
 * Spine 运行时差异适配层
 *
 * ## 为什么按「能力探测」而不是版本号分档
 *
 * 最初按 `major >= 4` 分档，实测 4.0 后这个判据是错的 —— 4.0 更像 3.8 而不是 4.3：
 *
 * | 能力 | 3.8.75 | 4.0.31 | 4.3.13 |
 * |---|---|---|---|
 * | `spine.canvas` 命名空间 | 有 | 无（挂顶层） | 无（挂顶层） |
 * | `CanvasTexture` | 无 | 有 | 有 |
 * | `Physics` 枚举 | 无 | 无 | 有 |
 * | 复位方法 | `setToSetupPose()` | `setToSetupPose()` | `setupPose()` |
 * | `TextureAtlas` 构造 | `(text, loader)` | `(text)` 后逐页 setTexture | `(text)` 后逐页 setTexture |
 *
 * 4.0 与 4.3 同属「新图集路径」，但复位方法和世界变换参数又是 3.8 的写法。
 * 任何「按版本号二分」都会错一半，所以全部改成运行时探测实际能力。
 *
 * ## 探测点
 *
 * - 图集形态：`ns.CanvasTexture` 是否存在
 * - 渲染器挂载：`ns.canvas?.SkeletonRenderer` 是否存在
 * - 世界变换参数：`ns.Physics` 是否存在
 * - 复位方法名：探测 skeleton 实例上有哪个方法（最可靠，不依赖版本）
 */

import type { RuntimePack } from './runtime-loader'
import { createTextureSource } from './spine-atlas-mip'
import type { TextureSource } from './spine-atlas-mip'

/** 探测出的运行时形态，仅用于展示与日志 */
export type SpineFlavor = '3.x' | '4.0' | '4.2+'

/** 图集：运行时对象 + 可调分辨率的贴图句柄 */
export interface SpineAtlas {
  /** 交给 AtlasAttachmentLoader 的图集对象 */
  atlas: unknown
  /** 各页贴图，用来按最终渲染比例换分辨率（见 spine-atlas-mip.ts） */
  textures: TextureSource[]
}

/** 渲染器需要的最小兼容接口 */
export interface SpineCompat {
  /** 探测得到的形态（不是声明的版本，是实际能力） */
  readonly flavor: SpineFlavor

  /** 解析图集文本并按页加载贴图 */
  createAtlas(
    text: string,
    baseUrl: string,
    loadImage: (url: string) => Promise<HTMLImageElement>,
  ): Promise<SpineAtlas>

  /** 由图集构造附件加载器，供 SkeletonJson / SkeletonBinary 使用 */
  createAttachmentLoader(atlas: unknown): unknown

  /** 创建 Canvas 2D 渲染器 */
  createCanvasRenderer(ctx: CanvasRenderingContext2D): unknown

  /** 复位到 setup pose（方法名在 3.8/4.0 与 4.2+ 之间改过） */
  resetPose(skeleton: unknown): void

  /** 把动画状态写入骨架姿势（缺了它动画就只有时钟在走、画面不动） */
  applyState(state: unknown, skeleton: unknown): void

  /** 推进世界变换（4.2+ 需要 physics 枚举） */
  updateWorldTransform(skeleton: unknown): void

  /** 骨架本地坐标包围盒 */
  bounds(skeleton: unknown): { x: number; y: number; width: number; height: number }
}

type AnyCtor = new (...args: unknown[]) => unknown
type Dict = Record<string, unknown>

interface Vec2 {
  x: number
  y: number
}

interface BoundedSkeleton {
  getBounds(offset: unknown, size: unknown): void
}

function ctor(ns: Dict, key: string): AnyCtor {
  const value = ns[key]
  if (typeof value !== 'function') {
    throw new Error(`运行时缺少 ${key} 构造器`)
  }
  return value as AnyCtor
}

/** 拼接素材 URL，处理斜杠与绝对地址 */
export function joinUrl(base: string, path: string): string {
  if (/^(https?:|asset:|blob:|data:|file:)/i.test(path)) return path
  if (/^[a-z]:[\\/]/i.test(path)) return path
  const b = base.endsWith('/') ? base : `${base}/`
  return b + path.replace(/^\/+/, '')
}

/**
 * 从 atlas 文本中提取页名
 *
 * atlas 格式里页名后面紧跟 `size: w, h`，且页名不带缩进 —— 用这个特征判定，
 * 比「第一个非空行」可靠（图集可能有多页）。
 */
export function atlasPageNames(text: string): string[] {
  const lines = text.split(/\r?\n/)
  const names: string[] = []
  for (let i = 0; i < lines.length - 1; i += 1) {
    const line = lines[i] ?? ''
    const next = lines[i + 1] ?? ''
    if (line.length === 0) continue
    if (/^\s/.test(line)) continue
    if (/^\s*size\s*:/i.test(next)) {
      names.push(line.trim())
    }
  }
  return names
}

/** 探测运行时形态 */
export function detectFlavor(ns: Dict): SpineFlavor {
  const hasCanvasNs = Boolean(ns.canvas)
  if (hasCanvasNs) return '3.x'
  return ns.Physics ? '4.2+' : '4.0'
}

/**
 * 创建适配器
 *
 * 所有分派都基于能力探测，`pack` 只用于在错误信息里给出用户可读的版本号。
 */
export function createCompat(ns: Dict, pack: RuntimePack): SpineCompat {
  const flavor = detectFlavor(ns)

  // 图集路径：4.0 与 4.3 都有 CanvasTexture，走同一套（先建空集再逐页 setTexture）
  const modernAtlas = typeof ns.CanvasTexture === 'function'
  const canvasNs = ns.canvas as Dict | undefined

  return {
    flavor,

    async createAtlas(text, baseUrl, loadImage) {
      const TextureAtlas = ctor(ns, 'TextureAtlas')
      const textures: TextureSource[] = []

      if (modernAtlas) {
        // 4.0 / 4.3：构造时不带 loader，建完后逐页塞贴图
        const CanvasTexture = ctor(ns, 'CanvasTexture')
        const atlas = new TextureAtlas(text) as {
          pages: { name: string; setTexture(texture: unknown): void }[]
        }
        if (!Array.isArray(atlas.pages) || atlas.pages.length === 0) {
          throw new Error('图集文件格式异常：未解析到任何页')
        }
        for (const page of atlas.pages) {
          const image = await loadImage(joinUrl(baseUrl, page.name))
          const texture = new CanvasTexture(image) as {
            setImage?(next: CanvasImageSource): void
          }
          page.setTexture(texture)
          textures.push(wrapRuntimeTexture(texture, image))
        }
        return { atlas, textures }
      }

      // 3.8：textureLoader 是同步回调，必须先备好所有贴图
      const pages = atlasPageNames(text)
      if (pages.length === 0) {
        throw new Error('图集文件格式异常：未解析到任何页')
      }
      const images = new Map<string, HTMLImageElement>()
      await Promise.all(
        pages.map(async (name) => {
          images.set(name, await loadImage(joinUrl(baseUrl, name)))
        }),
      )
      const sources = new Map<string, TextureSource>()
      for (const [name, image] of images) {
        sources.set(name, createTextureSource(image))
      }
      const atlas = new TextureAtlas(text, (pageName: string) => {
        const source = sources.get(pageName)
        if (!source) {
          throw new Error(`图集引用的贴图未预加载：${pageName}`)
        }
        // 3.8 的 canvas 渲染器只用 getImage()，滤镜与包裹交给浏览器默认值
        return {
          getImage: () => source.getImage(),
          setFilters: () => undefined,
          setWraps: () => undefined,
        }
      })
      textures.push(...sources.values())
      return { atlas, textures }
    },

    createAttachmentLoader(atlas) {
      const AtlasAttachmentLoader = ctor(ns, 'AtlasAttachmentLoader')
      return new AtlasAttachmentLoader(atlas)
    },

    createCanvasRenderer(ctx) {
      // 3.8 挂在 spine.canvas 下，4.x 挂顶层
      const host = canvasNs ?? ns
      const SkeletonRenderer = ctor(host, 'SkeletonRenderer')
      return new SkeletonRenderer(ctx)
    },

    resetPose(skeleton) {
      // 方法名 3.8/4.0 是 setToSetupPose，4.2 起改名为 setupPose。
      // 探测实例比探测版本可靠：同一版本的不同构建也可能有差异。
      const target = skeleton as {
        setupPose?: () => void
        setToSetupPose?: () => void
        updateCache?: () => void
      }
      if (typeof target.setupPose === 'function') {
        target.setupPose()
      } else if (typeof target.setToSetupPose === 'function') {
        target.setToSetupPose()
      } else {
        throw new Error(
          `运行时 ${pack.version} 的 Skeleton 既没有 setupPose 也没有 setToSetupPose，` +
            '这不是完整的 Spine 运行时。',
        )
      }

      // 4.2+ 把「骨骼是否激活 + 绘制顺序」挪进了 updateCache()，setupPose 不再顺手做。
      // 不调它三个后果实测都在：`bone.active` 全是 undefined → `getBounds()` 跳过所有
      // 骨骼返回 ±Infinity（包围盒 NaN、角色缩放成 NaN、画不出来）；官方渲染器的
      // drawOrder 是空的（0% 非透明像素）；`slot.appliedPose` 里的附件也不更新。
      // 3.8 / 4.0 没有这个方法，探测后再调，对它们零影响。
      if (typeof target.updateCache === 'function') {
        target.updateCache()
      }
    },

    applyState(state, skeleton) {
      // 标准用法三段式：state.update(dt) → state.apply(skeleton) → skeleton.updateWorldTransform()
      //
      // update 只推进 track 的时间轴与事件队列，**不写骨架姿势**；
      // 不调 apply 的后果不是报错，而是「加载成功、骨骼数据里有动画、画面一动不动」——
      // 实测 3.8.75 的 spine-core.js 里 update 与 apply 是两个独立方法。
      const target = state as {
        apply?: (s: unknown) => void
      }
      if (typeof target.apply === 'function') {
        target.apply(skeleton)
        return
      }
      // 没有 apply 说明这不是标准的 spine-ts 运行时（3.8 / 4.0 / 4.2 / 4.3 都有）。
      // 不抛错：宁可少动也别让整只宠物消失，只在控制台留一条可查的线索。
      console.warn(`[spine] 运行时 ${pack.version} 的 AnimationState 没有 apply()，动画可能不会动`)
    },

    updateWorldTransform(skeleton) {
      const target = skeleton as { updateWorldTransform(physics?: unknown): void }
      // 4.2+ 的约束更新依赖 physics 参数（不传会拿到 undefined）；
      // 3.8 / 4.0 的方法无参，多传一个 undefined 无副作用。
      const physics = ns.Physics as { update?: unknown } | undefined
      target.updateWorldTransform(physics?.update)
    },

    bounds(skeleton) {
      const Vector2 = ctor(ns, 'Vector2')
      const offset = new Vector2() as Vec2
      const size = new Vector2() as Vec2
      const bounded = skeleton as BoundedSkeleton
      bounded.getBounds(offset, size)
      return { x: offset.x, y: offset.y, width: size.x, height: size.y }
    },
  }
}

/**
 * 把运行时自带的 CanvasTexture 包成可调分辨率的贴图源（4.x 路径）
 *
 * 4.x 的贴图对象自己持有 image，只能通过 `setImage` 换掉。
 * 运行时若没有 `setImage`（版本差异），就退化为「原图不动」——
 * 少了预降采样，但功能不受影响。
 */
function wrapRuntimeTexture(
  texture: { setImage?(next: CanvasImageSource): void },
  image: HTMLImageElement,
): TextureSource {
  const source = createTextureSource(image)
  let applied = 1

  return {
    getImage: () => source.getImage(),
    setRatio(next) {
      if (Math.abs(next - applied) < 0.02) return
      applied = next
      source.setRatio(next)
      texture.setImage?.(source.getImage())
    },
  }
}
