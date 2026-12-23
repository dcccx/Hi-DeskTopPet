/**
 * 图集贴图的预降采样（Canvas2D 里的 mip 替代品）
 *
 * ## 为什么需要它
 *
 * Canvas2D 的 `drawImage` 只有双线性采样，**没有 mipmap**。spine-canvas 画一个三角形
 * 就是「把整页图集按一个仿射矩阵画出来，再用三角形裁剪」，等于每个三角形都把 2409×2409
 * 的原图缩到屏幕上（实测 386×800 的宠物窗口，相当于把图集缩到 1/3 左右）。
 *
 * 双线性在这种缩小倍数下每帧只取 2×2 个纹素：网格一动，采样点就在细线（发丝、HUD 边框、
 * 机甲缝线）两侧跳变，表现为**那些部位一直在闪、并且看起来发虚半透明**。
 * 这就是用户报的「某些部位总是在闪烁呈现出半透明效果」。
 *
 * ## 做法
 *
 * 按「1 个图集像素最终画成多少屏幕像素」（下称 ratio）把整页图集**预先**缩放到接近 1:1，
 * 逐级折半（每一步都是 2×2 盒式滤波，比一步缩到位干净得多）。之后每帧的采样比就在 1:1 附近，
 * 细线被稳定地平均成固定灰度，不再跳。
 *
 * ## 为什么这样做是安全的
 *
 * 三角形渲染的 UV 是**相对整页**的归一化坐标，整页等比缩放对 UV 完全透明 ——
 * 不需要改任何骨骼/图集数据，也不需要重新导出素材。
 */

/** 贴图源：运行时通过 `getImage()` 取它，我们按需换成缩放后的画布 */
export interface TextureSource {
  getImage(): CanvasImageSource
  /**
   * 设定贴图分辨率
   *
   * `ratio` = 1 个图集像素最终会画到多少**设备**像素。>= 0.95 时直接用原图。
   */
  setRatio(ratio: number): void
}

/** 最多降到 1/8：再小就只剩一团糊，而且缓存会变多 */
const MIN_RATIO = 1 / 8
/**
 * 分辨率按 1/8 档量化
 *
 * 不量化的话，拖窗口缩放时每一次 1% 的变化都会重做一遍贴图（2409² 缩下来不便宜），
 * 缩放过程会卡。量化到 8 档之后，整个缩放区间最多重建 8 次，缓存也永远装得下。
 */
const RATIO_STEPS = 8
/**
 * 缓存层数上限，超过就整体丢弃（量化后同一时刻只会用到 1 层）
 *
 * 从 4 收到 2：2409² 图集每张缩放画布是 MB 级，保留 4 层等于常驻几十 MB，
 * 而实际滑一格滚轮只会命中相邻一档；旧档重建一次只要几毫秒。
 */
const MAX_CACHE = 2

export function createTextureSource(image: HTMLImageElement): TextureSource {
  return new AtlasTexture(image)
}

class AtlasTexture implements TextureSource {
  private ratio = 1
  private current: CanvasImageSource
  private readonly cache = new Map<number, HTMLCanvasElement>()

  constructor(private readonly image: HTMLImageElement) {
    this.current = image
  }

  getImage(): CanvasImageSource {
    return this.current
  }

  setRatio(ratio: number): void {
    const wanted = clampRatio(ratio)
    if (wanted === this.ratio) return
    this.ratio = wanted
    this.current = wanted >= 0.95 ? this.image : this.scaled(wanted)
  }

  private scaled(ratio: number): HTMLCanvasElement {
    const width = Math.max(1, Math.round(this.image.width * ratio))
    const cached = this.cache.get(width)
    if (cached) return cached

    const canvas = resample(this.image, width)
    if (this.cache.size >= MAX_CACHE) this.cache.clear()
    this.cache.set(width, canvas)
    return canvas
  }
}

function clampRatio(ratio: number): number {
  if (!Number.isFinite(ratio) || ratio <= 0) return 1
  if (ratio >= 0.95) return 1
  // 向上取到 1/8 档：宁可多留一点分辨率（采样比略大于 1，轻微缩小），也别降到糊。
  // 早先写成 floor，0.93 会被取成 0.875 —— 明明够清晰却被多降了一档，属于方向性错误。
  const steps = Math.max(1, Math.ceil(ratio * RATIO_STEPS))
  return Math.max(MIN_RATIO, Math.min(1, steps / RATIO_STEPS))
}

/**
 * 逐级折半缩到目标宽度
 *
 * 一步 `drawImage(src, 0, 0, w, h)` 从 1/8 缩下来时浏览器只做 2×2 采样，
 * 高频细节会丢成噪点；每步只缩一半则每步都等价于一次 2×2 盒式滤波，结果稳定得多。
 */
function resample(image: HTMLImageElement, targetWidth: number): HTMLCanvasElement {
  let source: CanvasImageSource = image
  let width = image.width
  let height = image.height

  while (width / 2 > targetWidth) {
    const next = document.createElement('canvas')
    next.width = Math.max(1, Math.round(width / 2))
    next.height = Math.max(1, Math.round(height / 2))
    if (!paint(source, next)) break
    source = next
    width = next.width
    height = next.height
  }

  const out = document.createElement('canvas')
  out.width = targetWidth
  out.height = Math.max(1, Math.round((image.height * targetWidth) / Math.max(1, image.width)))
  paint(source, out)
  return out
}

/** 反正是同尺寸缩放，失败就没得画了，返回 false 让调用方收尾 */
function paint(source: CanvasImageSource, target: HTMLCanvasElement): boolean {
  const ctx = target.getContext('2d')
  if (!ctx) return false
  ctx.imageSmoothingEnabled = true
  ctx.imageSmoothingQuality = 'high'
  ctx.drawImage(source, 0, 0, target.width, target.height)
  return true
}
