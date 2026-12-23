import type { Bounds, PetRenderer, RenderContext, SkinManifest } from './types'

/**
 * 静态图片渲染器
 *
 * 最简单的渲染形态，用来验证「透明窗口 → 绘制 → 命中测试」全链路，
 * 也是扩展作者的入门参考实现。
 *
 * 缩放规则与 SpineRenderer 一致：manifest 给了 `render.scale` 就按值画，
 * 没给则自动缩放装进画布。
 */
export class StaticImageRenderer implements PetRenderer {
  readonly type = 'static' as const

  private ctx: RenderContext | null = null
  private manifest: SkinManifest | null = null
  private image: HTMLImageElement | null = null
  private dpr = 1
  private width = 0
  private height = 0
  private bounds: Bounds = { x: 0, y: 0, width: 0, height: 0 }
  /** 复用的 2D 上下文：画布不变就一直有效，不必每帧查表 */
  private ctx2d: CanvasRenderingContext2D | null = null
  /**
   * 只在内容/尺寸变化后重画一次
   *
   * 静态图没有逐帧变化，但宠物窗口的 rAF 循环每帧都会调 tick：无脑 clear + drawImage
   * 等于让一张不动的图烧满 60–144Hz 的绘制。脏标记把绘制降到「加载/缩放时各一次」。
   */
  private dirty = true

  async load(manifest: SkinManifest, ctx: RenderContext): Promise<void> {
    this.ctx = ctx
    this.manifest = manifest

    // 与 SpineRenderer 同理：canvas 缓冲区的最终落点在 load 内部。
    // 调用方在 load 之前调 resize() 时 ctx 尚未绑定，那次调用会提前返回，
    // 缓冲区会停在 HTML 默认的 300×150 并被 CSS 拉伸。
    this.resize(
      ctx.canvas.clientWidth || 320,
      ctx.canvas.clientHeight || 320,
      ctx.dpr || window.devicePixelRatio || 1,
    )

    const base = manifest.assetDir ?? ctx.assetBase
    const url = joinUrl(base, manifest.entry)

    const img = new Image()
    img.crossOrigin = 'anonymous'
    await new Promise<void>((resolve, reject) => {
      img.onload = () => resolve()
      img.onerror = () => reject(new Error(`图片加载失败: ${url}`))
      img.src = url
    })

    this.image = img
    this.layout()
    this.dirty = true
  }

  /** 重算绘制矩形：居中 + 底对齐（anchor 可覆盖） */
  private layout(): void {
    const img = this.image
    if (!img) return

    const anchor = this.manifest?.render?.anchor ?? { x: 0.5, y: 1 }
    const offset = this.manifest?.render?.offset ?? { x: 0, y: 0 }
    const manual = this.manifest?.render?.scale

    const boxW = this.width || 320
    const boxH = this.height || 320
    const scale = manual ?? Math.min(boxW / img.naturalWidth, boxH / img.naturalHeight)

    const w = img.naturalWidth * scale
    const h = img.naturalHeight * scale
    this.bounds = {
      x: boxW * anchor.x - w * anchor.x + offset.x,
      y: boxH * anchor.y - h * anchor.y + offset.y,
      width: w,
      height: h,
    }
  }

  tick(): void {
    const canvas = this.ctx?.canvas
    const img = this.image
    if (!canvas || !img || !this.dirty) return

    const ctx2d = this.ctx2d ?? (this.ctx2d = canvas.getContext('2d'))
    if (!ctx2d) return

    ctx2d.setTransform(1, 0, 0, 1, 0, 0)
    ctx2d.clearRect(0, 0, canvas.width, canvas.height)
    ctx2d.save()
    ctx2d.scale(this.dpr, this.dpr)
    ctx2d.imageSmoothingQuality = 'high'
    ctx2d.drawImage(img, this.bounds.x, this.bounds.y, this.bounds.width, this.bounds.height)
    ctx2d.restore()
    this.dirty = false
  }

  resize(width: number, height: number, dpr: number): void {
    this.width = width
    this.height = height
    this.dpr = dpr

    const canvas = this.ctx?.canvas
    if (canvas) {
      // 同 SpineRenderer：只改缓冲区，元素尺寸交给 CSS 的 100%
      canvas.width = Math.round(width * dpr)
      canvas.height = Math.round(height * dpr)
    }

    this.layout()
    this.dirty = true
  }

  hitTest(x: number, y: number): boolean {
    return (
      x >= this.bounds.x &&
      x <= this.bounds.x + this.bounds.width &&
      y >= this.bounds.y &&
      y <= this.bounds.y + this.bounds.height
    )
  }

  setExpression(): void {}

  setLookAt(): void {}

  getBounds(): Bounds {
    return this.bounds
  }

  dispose(): void {
    this.image = null
    this.manifest = null
    this.ctx = null
    this.ctx2d = null
  }
}

function joinUrl(base: string, path: string): string {
  if (/^(https?:|asset:|blob:|data:)/i.test(path)) return path
  const b = base.endsWith('/') ? base : `${base}/`
  return b + path.replace(/^\/+/, '')
}
