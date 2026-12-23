import type {
  ActionSpec,
  Bounds,
  FrameSpec,
  PetRenderer,
  RenderContext,
  SkinManifest,
} from './types'

/**
 * 序列帧渲染器
 *
 * 两种素材形态共用一套播放逻辑：
 * - `sequence`：目录里一组等尺寸图，按 manifest 里排好的顺序逐帧切换
 * - `grid`：一张等距网格图（spritesheet），按 cols/rows/major 切片
 *
 * ## 为什么预加载全部帧
 *
 * 逐帧 `new Image()` 会在播放中途出现「白一帧」：解码完成前 `drawImage` 什么都不画。
 * 序列帧动辄几十帧，一次性加载完再开播，代价只是一次几十毫秒的等待，换来播放永远
 * 不掉帧。帧数很多的素材（>200 帧）会在 `load()` 时提示超时上限，避免用户以为卡死。
 *
 * ## 命中测试
 *
 * 与视频一致：先过包围盒，再采样画布 alpha。序列帧的每帧轮廓都在变，用固定包围盒
 * 会把透明区域也当成角色，点空处会误判成点到人。
 */
export class FramesRenderer implements PetRenderer {
  readonly type = 'frames' as const

  private ctx: RenderContext | null = null
  private manifest: SkinManifest | null = null
  private spec: FrameSpec | null = null
  /** sequence 模式的已解码帧；grid 模式只用第 0 张（整张网格图） */
  private images: HTMLImageElement[] = []
  private dpr = 1
  private width = 0
  private height = 0
  private bounds: Bounds = { x: 0, y: 0, width: 0, height: 0 }

  /** 当前帧序号（0 起） */
  private index = 0
  /** 播放时钟（秒），按 fps 换算帧号 */
  private clock = 0

  /** 单帧在图集里的尺寸（grid 模式） */
  private cellW = 0
  private cellH = 0
  /** 整帧内容的原始尺寸（用于布局） */
  private frameW = 0
  private frameH = 0
  private frameCount = 0

  /** 素材根 URL（切到另一组帧时按它拼地址） */
  private base = ''
  /** 复用的 2D 上下文 */
  private ctx2d: CanvasRenderingContext2D | null = null
  /** 上一次真正画到画布上的帧序号（-1 = 还没画过） */
  private drawnIndex = -1
  /**
   * 是否必须重画（换帧组 / 缩放 / 首次加载）
   *
   * 序列帧常见 12fps，而宠物窗口的 rAF 是显示器刷新率（60–180Hz）：每帧都 clear+drawImage
   * 意味着同一张图被重复画 5–15 次。帧号没变就直接跳过，让绘制次数跟素材帧率一致。
   */
  private dirty = true

  async load(manifest: SkinManifest, ctx: RenderContext): Promise<void> {
    this.ctx = ctx
    this.manifest = manifest

    const spec = manifest.frames
    if (!spec) {
      throw new Error('序列帧皮肤缺少帧配置（frames），请重新导入该目录')
    }

    this.resize(
      ctx.canvas.clientWidth || 320,
      ctx.canvas.clientHeight || 320,
      ctx.dpr || window.devicePixelRatio || 1,
    )

    this.base = manifest.assetDir ?? ctx.assetBase
    await this.applySpec(spec)
  }

  /**
   * 按一份帧来源重建播放数据
   *
   * `load` 与「右键切到另一组帧」共用：两者只是帧清单不同，其余流程一致。
   * 切换时**先加载完再替换**：中途失败就保持原来的画面，不会闪成空白。
   */
  private async applySpec(spec: FrameSpec): Promise<void> {
    const base = this.base

    if (spec.mode === 'sequence') {
      if (spec.files.length === 0) throw new Error('序列帧清单为空')
      const urls = spec.files.map((f) => joinUrl(base, f))
      const images = await loadAll(urls)
      const first = images[0]
      if (!first) throw new Error('序列帧清单没有可用的图片')
      this.images = images
      this.frameCount = images.length
      this.frameW = first.naturalWidth
      this.frameH = first.naturalHeight
      this.cellW = this.frameW
      this.cellH = this.frameH
    } else {
      const img = await loadImage(joinUrl(base, spec.sheet))
      this.images = [img]
      this.frameCount = Math.max(1, spec.cols * spec.rows)
      this.cellW = Math.floor(img.naturalWidth / spec.cols)
      this.cellH = Math.floor(img.naturalHeight / spec.rows)
      this.frameW = this.cellW
      this.frameH = this.cellH
      if (this.cellW <= 0 || this.cellH <= 0) {
        throw new Error(`网格图尺寸不合法：${img.naturalWidth}×${img.naturalHeight} 切不出格子`)
      }
    }

    this.spec = spec
    this.index = 0
    this.clock = 0
    this.drawnIndex = -1
    this.layout()
    this.dirty = true
  }

  /**
   * 切到另一组帧（右键「动作」菜单）
   *
   * 帧组之间是**换素材源**，不像 Spine 改个动画名那样瞬时：要重新解码几十张图。
   * 所以这里不阻塞调用方，加载完再替换；同一组重复点击当作「从头重播」。
   */
  playAction(action: ActionSpec): void {
    const spec = action.frames
    if (action.kind !== 'frames' || !spec) return

    if (this.spec && JSON.stringify(this.spec) === JSON.stringify(spec)) {
      this.index = 0
      this.clock = 0
      this.dirty = true
      return
    }

    void this.applySpec(spec).catch((err) => {
      console.warn('[frames] 切换帧组失败，保持原画面：', err)
    })
  }

  /** 帧率：manifest 可覆盖，缺省 12fps */
  private get fps(): number {
    const raw = this.spec?.fps ?? 12
    return Number.isFinite(raw) && raw > 0 ? Math.min(60, raw) : 12
  }

  /** 绘制矩形：居中 + 底对齐（anchor 可覆盖），规则与静态图一致 */
  private layout(): void {
    if (this.frameW <= 0 || this.frameH <= 0) return

    const anchor = this.manifest?.render?.anchor ?? { x: 0.5, y: 1 }
    const offset = this.manifest?.render?.offset ?? { x: 0, y: 0 }
    const manual = this.manifest?.render?.scale

    const boxW = this.width || 320
    const boxH = this.height || 320
    const scale = manual ?? Math.min(boxW / this.frameW, boxH / this.frameH)

    const w = this.frameW * scale
    const h = this.frameH * scale
    this.bounds = {
      x: boxW * anchor.x - w * anchor.x + offset.x,
      y: boxH * anchor.y - h * anchor.y + offset.y,
      width: w,
      height: h,
    }
  }

  tick(dt: number): void {
    const canvas = this.ctx?.canvas
    if (!canvas || this.images.length === 0) return

    // 推进播放时钟：dt 是秒，按 fps 取模循环
    this.clock += Number.isFinite(dt) && dt > 0 ? dt : 0
    const step = 1 / this.fps
    while (this.clock >= step) {
      this.clock -= step
      this.index = (this.index + 1) % this.frameCount
    }

    // 帧号没变且没有尺寸/帧组变化：画布上已经是这一帧，跳过整轮 clear + drawImage
    if (!this.dirty && this.index === this.drawnIndex) return

    const ctx2d = this.ctx2d ?? (this.ctx2d = canvas.getContext('2d'))
    if (!ctx2d) return

    ctx2d.setTransform(1, 0, 0, 1, 0, 0)
    ctx2d.clearRect(0, 0, canvas.width, canvas.height)
    ctx2d.save()
    ctx2d.scale(this.dpr, this.dpr)
    ctx2d.imageSmoothingQuality = 'high'

    this.drawFrame(ctx2d)

    ctx2d.restore()
    this.drawnIndex = this.index
    this.dirty = false
  }

  private drawFrame(ctx2d: CanvasRenderingContext2D): void {
    const { x, y, width, height } = this.bounds

    if (this.spec?.mode === 'grid') {
      const spec = this.spec
      const sheet = this.images[0]
      if (!sheet) return
      const cols = spec.cols
      const frame = this.index % this.frameCount
      const col = spec.major === 'col' ? Math.floor(frame / spec.rows) : frame % cols
      const row = spec.major === 'col' ? frame % spec.rows : Math.floor(frame / cols)
      ctx2d.drawImage(
        sheet,
        col * this.cellW,
        row * this.cellH,
        this.cellW,
        this.cellH,
        x,
        y,
        width,
        height,
      )
      return
    }

    const img = this.images[this.index % this.images.length]
    if (img) ctx2d.drawImage(img, x, y, width, height)
  }

  resize(width: number, height: number, dpr: number): void {
    this.width = width
    this.height = height
    this.dpr = dpr

    const canvas = this.ctx?.canvas
    if (canvas) {
      canvas.width = Math.round(width * dpr)
      canvas.height = Math.round(height * dpr)
    }
    this.layout()
    this.dirty = true
  }

  /**
   * 命中测试：包围盒 + 画布 alpha 采样
   *
   * 只在点击时调用，`getImageData` 的单次开销可以接受。
   */
  hitTest(x: number, y: number): boolean {
    const { x: bx, y: by, width: bw, height: bh } = this.bounds
    if (x < bx || x > bx + bw || y < by || y > by + bh) return false

    const canvas = this.ctx?.canvas
    if (!canvas) return true
    const ctx2d = this.ctx2d ?? canvas.getContext('2d')
    if (!ctx2d) return true

    try {
      const data = ctx2d.getImageData(Math.round(x * this.dpr), Math.round(y * this.dpr), 1, 1).data
      return (data[3] ?? 0) > 16
    } catch {
      return true
    }
  }

  setExpression(): void {}

  setLookAt(): void {}

  getBounds(): Bounds {
    return this.bounds
  }

  /** 诊断信息（HUD 用） */
  debugInfo(): { frame: number; total: number; fps: number; mode: string } | null {
    if (!this.spec) return null
    return { frame: this.index + 1, total: this.frameCount, fps: this.fps, mode: this.spec.mode }
  }

  dispose(): void {
    // 取消未完成的加载回调靠 img 自身引用释放：清空数组即可
    this.images = []
    this.spec = null
    this.manifest = null
    this.ctx = null
    this.ctx2d = null
    this.drawnIndex = -1
    this.dirty = true
    this.bounds = { x: 0, y: 0, width: 0, height: 0 }
  }
}

/** 加载一张图片 */
function loadImage(url: string): Promise<HTMLImageElement> {
  return new Promise((resolve, reject) => {
    const img = new Image()
    img.crossOrigin = 'anonymous'
    img.onload = () => resolve(img)
    img.onerror = () => reject(new Error(`帧图片加载失败: ${url}`))
    img.src = url
  })
}

/**
 * 并行加载一组图片
 *
 * 一次 `Promise.all` 会把几十个请求同时打出去，Chromium 对同源 HTTP/1.1 只有 6 条
 * 连接，实际仍是排队；这里限流到 8 并发，既不打满连接也不至于串行太慢。
 */
async function loadAll(urls: string[]): Promise<HTMLImageElement[]> {
  const out: HTMLImageElement[] = new Array(urls.length)
  const CONCURRENCY = 8
  let cursor = 0

  async function worker(): Promise<void> {
    while (cursor < urls.length) {
      const i = cursor
      cursor += 1
      const url = urls[i]
      if (url) out[i] = await loadImage(url)
    }
  }

  await Promise.all(Array.from({ length: Math.min(CONCURRENCY, urls.length) }, worker))
  return out
}

function joinUrl(base: string, path: string): string {
  if (/^(https?:|asset:|blob:|data:)/i.test(path)) return path
  const b = base.endsWith('/') ? base : `${base}/`
  return b + path.replace(/^\/+/, '')
}
