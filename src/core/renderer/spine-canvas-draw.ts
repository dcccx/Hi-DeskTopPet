/**
 * spine-canvas 三角形渲染的加固层
 *
 * 官方 `spine-canvas` 的 `drawTriangles` 有三个实测问题，都会让「某些部位一直发虚/发闪」：
 *
 * 1. **`globalAlpha` 是粘的**
 *    它只在 `颜色 != 全 1` 时才写 `ctx.globalAlpha`：
 *    ```js
 *    if (color.r != 1 || color.g != 1 || color.b != 1 || color.a != 1) ctx.globalAlpha = color.a
 *    ```
 *    于是一个半透明 slot 之后的 slot 会**继承**它的 alpha，直到再遇到一个显式半透明的 slot。
 *    素材里只要有淡入淡出的特效层，后面整段图层都会发虚。
 *    这里改成每个 slot 都显式写一次。
 *
 * 2. **完全不处理混合模式**
 *    它把 `slot.data.blendMode` 读出来赋给局部变量，然后就没再用过 ——
 *    加色（`add`）/正片叠底 / 滤色的特效层一律按普通 alpha 叠加，看起来就是一层半透明脏东西。
 *
 * 3. **逐三角形裁剪的抗锯齿缝**
 *    每个三角形各自 `clip()` + `drawImage`，相邻三角形共享边被两次半覆盖地画，
 *    缝比周围淡一截；网格一变形，这条缝就在动 —— 表现为细线闪。
 *    这里把裁剪路径沿重心外扩 0.5px，让相邻三角形轻微重叠，缝就闭掉了。
 *
 * ## 兼容性
 *
 * 只依赖运行时暴露的内部方法（`computeRegionVertices` / `computeMeshVertices`），
 * 拿不到就返回 false，调用方继续用官方实现 —— 宁可少优化，也不能画不出来。
 *
 * **只接管 3.8。** 4.x 的 spine-canvas 是重写版：`drawOrder` 变成 Pose 对象、
 * 顶点计算多两个入参、贴图路径也不同，套用这里的调用会抛错或画成空白
 * （4.3.13 抛 `slots is not iterable`，4.0.31 出 0% 非透明像素，两个都实测过）。
 * 判据是 `ns.CanvasTexture` —— 只有 4.x 有，与 spine-compat 的探测口径一致。
 */

type Dict = Record<string, unknown>

/** 混合模式：Spine 的枚举值 → Canvas 合成算子 */
const BLEND_MODES: Record<number, GlobalCompositeOperation> = {
  0: 'source-over',
  1: 'lighter',
  2: 'multiply',
  3: 'screen',
}

/** 三角形顶点数据里每个顶点占几个 float（x, y, r, g, b, a, u, v） */
const VERTEX_STRIDE = 8
const UV_U = 6
const UV_V = 7

interface ColorLike {
  a: number
}

interface AttachmentLike {
  color?: ColorLike
  triangles?: ArrayLike<number>
  region?: TextureHolder
}

interface TextureHolder {
  texture?: { getImage?(): CanvasImageSource }
  renderObject?: { texture?: { getImage?(): CanvasImageSource } }
}

interface SlotLike {
  color?: ColorLike
  data?: { blendMode?: number }
  bone?: { active?: boolean }
  getAttachment?(): AttachmentLike | null
  attachment?: AttachmentLike | null
}

interface SkeletonLike {
  color?: ColorLike
  drawOrder?: SlotLike[]
}

interface TriangleRenderer {
  ctx: CanvasRenderingContext2D
  computeRegionVertices?(slot: unknown, attachment: unknown, pma: boolean): ArrayLike<number>
  computeMeshVertices?(slot: unknown, attachment: unknown, pma: boolean): ArrayLike<number>
  constructor?: { QUAD_TRIANGLES?: ArrayLike<number> }
}

/**
 * 裁剪路径外扩量（CSS 像素）：小于 0.5 闭不上缝，大于 1 会啃掉轮廓
 *
 * 单位是 CSS 像素，调用方若在带缩放的上下文里绘制，需要折算成当前用户坐标单位
 * （SpineRenderer 的视图缩放做在画布变换上，传 `0.5 / viewScale`）。
 */
export const SEAM_OUTSET = 0.5

/**
 * 接管 Canvas 渲染器的 `draw`
 *
 * @param outsetFor 可选：返回当前上下文里的裁剪外扩量（用户坐标单位）。
 *   省略时用 `SEAM_OUTSET`（适合用户坐标 = CSS 像素的调用方）。
 * @returns 是否接管成功；false 时调用方应保持官方实现
 */
export function hardenSpineCanvasRenderer(
  renderer: unknown,
  ns: Dict,
  outsetFor?: () => number,
): boolean {
  const target = renderer as TriangleRenderer
  if (!target?.ctx) return false

  // 4.x 的 spine-canvas 是重写版，内部形状与 3.8 完全不同：
  //   - `skeleton.drawOrder` 不是数组，而是 Pose 对象，真正的顺序在 `.appliedPose`
  //   - 附件在 `slot.appliedPose.attachment` 上，没有 `getAttachment()`
  //   - `computeRegionVertices(slot, attachment, offsets, uvs, pma)` 多两个入参
  //   - 贴图走 `attachment.sequence.regions[i].texture`，不是 `attachment.region.texture`
  // 硬套这套 3.8 的调用只会「要么整帧抛错（4.3）、要么取不到贴图画成空白（4.0）」。
  // 所以这里不接管，交给官方实现 —— 官方在 4.x 上是对的。
  // 判据与 spine-compat 一致：CanvasTexture 只有 4.x 有。
  if (typeof ns.CanvasTexture === 'function') return false

  if (typeof target.computeRegionVertices !== 'function') return false
  if (typeof target.computeMeshVertices !== 'function') return false

  const RegionAttachment = asCtor(ns.RegionAttachment)
  const MeshAttachment = asCtor(ns.MeshAttachment)
  if (!RegionAttachment || !MeshAttachment) return false

  const quad = target.constructor?.QUAD_TRIANGLES ?? [0, 1, 2, 0, 2, 3]
  const canvasRenderer = target as unknown as { draw(skeleton: unknown): void }
  if (typeof canvasRenderer.draw !== 'function') return false

  const official = canvasRenderer.draw.bind(target)

  canvasRenderer.draw = (skeleton: unknown) => {
    // 兜底：drawOrder 不是数组说明这仍是种没见过的形状（未来某个 4.x 变体）。
    // 与其整帧抛错，不如退回官方实现 —— 至少能出图。
    if (!Array.isArray((skeleton as SkeletonLike).drawOrder)) {
      official(skeleton)
      return
    }
    drawSkeleton(target, skeleton as SkeletonLike, {
      RegionAttachment,
      MeshAttachment,
      quad,
      outsetFor,
    })
  }
  return true
}

/** 运行时导出的构造器（只用来做 instanceof 判定） */
type Ctor = new (...args: never[]) => unknown

interface Constructors {
  RegionAttachment: Ctor
  MeshAttachment: Ctor
  quad: ArrayLike<number>
  outsetFor?: () => number
}

function asCtor(value: unknown): Ctor | null {
  return typeof value === 'function' ? (value as Ctor) : null
}

function drawSkeleton(
  renderer: TriangleRenderer,
  skeleton: SkeletonLike,
  ctors: Constructors,
): void {
  const ctx = renderer.ctx
  const slots = skeleton.drawOrder ?? []
  const prevAlpha = ctx.globalAlpha
  const prevOperation = ctx.globalCompositeOperation
  const skeletonAlpha = skeleton.color?.a ?? 1
  let blend = -1
  // 外扩量每帧取一次（缩放变了要跟着变），坏值退回默认
  const requested = ctors.outsetFor?.() ?? SEAM_OUTSET
  const outset = Number.isFinite(requested) && requested > 0 ? requested : SEAM_OUTSET

  // 任何一次绘制抛错都不能把 globalAlpha / 合成模式留在半路：
  // 这两个值是 ctx 全局状态，下一帧会从脏状态开始画（表现为整只角色突然变淡）。
  try {
    for (const slot of slots) {
      if (slot.bone?.active === false) continue

      const attachment = slot.getAttachment?.() ?? slot.attachment ?? null
      if (!attachment) continue

      let vertices: ArrayLike<number> | null = null
      let triangles: ArrayLike<number> | null = null
      let texture: CanvasImageSource | null = null

      if (attachment instanceof ctors.RegionAttachment) {
        vertices = renderer.computeRegionVertices!(slot, attachment, false)
        triangles = ctors.quad
        texture = attachment.region?.texture?.getImage?.() ?? null
      } else if (attachment instanceof ctors.MeshAttachment) {
        vertices = renderer.computeMeshVertices!(slot, attachment, false)
        triangles = attachment.triangles ?? null
        texture = attachment.region?.renderObject?.texture?.getImage?.() ?? null
      } else {
        continue
      }

      if (!vertices || !triangles || !texture) continue

      // 每个 slot 都写一次：官方实现只在「颜色非全 1」时写，半透明层会污染后面的图层
      const alpha = skeletonAlpha * (slot.color?.a ?? 1) * (attachment.color?.a ?? 1)
      ctx.globalAlpha = alpha

      const mode = slot.data?.blendMode ?? 0
      if (mode !== blend) {
        blend = mode
        ctx.globalCompositeOperation = BLEND_MODES[mode] ?? 'source-over'
      }

      for (let i = 0; i + 2 < triangles.length; i += 3) {
        drawTriangle(
          ctx,
          texture,
          vertices,
          triangles[i]! * VERTEX_STRIDE,
          triangles[i + 1]! * VERTEX_STRIDE,
          triangles[i + 2]! * VERTEX_STRIDE,
          outset,
        )
      }
    }
  } finally {
    ctx.globalAlpha = prevAlpha
    ctx.globalCompositeOperation = prevOperation
  }
}

/**
 * 画一个带纹理的三角形
 *
 * 与官方实现的差别只有一处：裁剪路径沿重心外扩 `outset` 像素。
 * 仿射矩阵仍按**未外扩**的顶点与 UV 求解，所以纹理映射是精确的，
 * 外扩出来的只是一圈 1px 以内的重叠采样，正好补上相邻三角形的抗锯齿缝。
 */
function drawTriangle(
  ctx: CanvasRenderingContext2D,
  image: CanvasImageSource,
  vertices: ArrayLike<number>,
  i0: number,
  i1: number,
  i2: number,
  outset: number,
): void {
  const width = imageWidth(image)
  const height = imageHeight(image)
  if (!(width > 0) || !(height > 0)) return

  const x0 = vertices[i0]!
  const y0 = vertices[i0 + 1]!
  const x1 = vertices[i1]!
  const y1 = vertices[i1 + 1]!
  const x2 = vertices[i2]!
  const y2 = vertices[i2 + 1]!
  const u0 = vertices[i0 + UV_U]! * width
  const v0 = vertices[i0 + UV_V]! * height
  const u1 = vertices[i1 + UV_U]! * width
  const v1 = vertices[i1 + UV_V]! * height
  const u2 = vertices[i2 + UV_U]! * width
  const v2 = vertices[i2 + UV_V]! * height

  // UV 三角形的面积决定仿射矩阵：退化成一条线时矩阵会炸掉（表现为整张图糊成一片）
  const det = (u1 - u0) * (v2 - v0) - (u2 - u0) * (v1 - v0)
  if (!Number.isFinite(det) || Math.abs(det) < 1e-9) return
  const invert = 1 / det

  const a = ((v2 - v0) * (x1 - x0) - (v1 - v0) * (x2 - x0)) * invert
  const b = ((v2 - v0) * (y1 - y0) - (v1 - v0) * (y2 - y0)) * invert
  const c = ((u1 - u0) * (x2 - x0) - (u2 - u0) * (x1 - x0)) * invert
  const d = ((u1 - u0) * (y2 - y0) - (u2 - u0) * (y1 - y0)) * invert
  const e = x0 - a * u0 - c * v0
  const f = y0 - b * u0 - d * v0

  const cx = (x0 + x1 + x2) / 3
  const cy = (y0 + y1 + y2) / 3
  const [px0, py0] = outward(x0, y0, cx, cy, outset)
  const [px1, py1] = outward(x1, y1, cx, cy, outset)
  const [px2, py2] = outward(x2, y2, cx, cy, outset)

  ctx.beginPath()
  ctx.moveTo(px0, py0)
  ctx.lineTo(px1, py1)
  ctx.lineTo(px2, py2)
  ctx.closePath()
  ctx.save()
  ctx.transform(a, b, c, d, e, f)
  ctx.clip()
  ctx.drawImage(image, 0, 0)
  ctx.restore()
}

/** 沿「顶点 → 重心」方向外推，长度不足时按比例缩短，避免细长三角形被推飞 */
function outward(x: number, y: number, cx: number, cy: number, distance: number): [number, number] {
  if (distance <= 0) return [x, y]
  const dx = x - cx
  const dy = y - cy
  const length = Math.hypot(dx, dy)
  if (length < 1e-6) return [x, y]
  const step = Math.min(distance, length * 0.5)
  return [x + (dx / length) * step, y + (dy / length) * step]
}

function imageWidth(image: CanvasImageSource): number {
  return (image as { width?: number }).width ?? 0
}

function imageHeight(image: CanvasImageSource): number {
  return (image as { height?: number }).height ?? 0
}
