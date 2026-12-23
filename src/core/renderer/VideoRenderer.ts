import type { ActionSpec, Bounds, PetRenderer, RenderContext, SkinManifest } from './types'

/**
 * 视频渲染器
 *
 * 用隐藏的 `<video>` 解码，再逐帧 `drawImage` 到 2D 画布 —— 不直接把 video 元素
 * 摆到窗口上，原因有两个：
 *
 * 1. 统一走 canvas：命中测试、包围盒、缩略图截图都是基于画布像素的，把 video
 *    浮在上面会让这些能力全部分叉出第二套实现。
 * 2. 抠像/调色（后续的色度键）只能在绘制这一步做。
 *
 * ## alpha 通道
 *
 * WebM (VP9, `yuva420p`) 的透明通道能被 Chromium 原样画进画布，所以带 alpha 的
 * 视频就是真正的「透明底角色」。H.264 的 MP4 没有 alpha，画出来是不透明矩形 ——
 * 这类素材要走抠像，见 docs/03-ROADMAP.md 里的可选步骤。
 *
 * ## 为什么 video 要挂进 DOM
 *
 * 完全游离的 `<video>` 在部分 Chromium 版本里不会被推进解码时钟，表现为
 * 「第一帧之后就不动了」。挂进 DOM 但移到视口外、尺寸 1px、`opacity: 0`，
 * 既不占位也不闪，解码是正常的。
 */
export class VideoRenderer implements PetRenderer {
  readonly type = 'video' as const

  /** 接口约定：一次性动作播到片尾时回报（`PetDirector` 在构造时挂上） */
  onActionEnded?: (actionId: string) => void

  private ctx: RenderContext | null = null
  private manifest: SkinManifest | null = null
  private video: HTMLVideoElement | null = null
  private dpr = 1
  private width = 0
  private height = 0
  private bounds: Bounds = { x: 0, y: 0, width: 0, height: 0 }
  /** 元素是否已挂进 DOM（dispose 时要记得摘掉） */
  private attached = false
  /** 素材根 URL（切到另一个视频时按它拼地址） */
  private sourceBase = ''
  /** 解码还没起来时至少要能画一帧，避免开窗全透明 */
  private ready = false
  /** 当前正在播的 action id（片尾回报给 `PetDirector` 用） */
  private currentActionId: string | null = null
  /** 当前源是否循环（`looping === false` 的动作播到片尾要回待机） */
  private currentLooping = true
  /** 复用的 2D 上下文（画布不变就一直有效） */
  private ctx2d: CanvasRenderingContext2D | null = null
  /** 非视频帧事件（首次加载 / 换源 / 缩放 / 换动作）强制下一帧重画 */
  private dirty = true
  /** rVFC 每解出一帧 +1；tick 只在帧号变化时重画，高刷屏不再按刷新率重复画 30fps 视频 */
  private frameSeq = 0
  private drawnSeq = -1
  private frameHookId: number | null = null
  private hasFrameHook = false
  /** 是否应当处于播放状态（窗口隐藏时暂停解码，恢复可见时按它续播） */
  private shouldPlay = false

  /** 窗口隐藏时暂停解码：rAF 停了但 `<video>` 自己还会继续解码烧 CPU */
  private readonly handleVisibility = (): void => {
    const video = this.video
    if (!video) return
    if (document.hidden) {
      if (!video.paused) video.pause()
    } else if (this.shouldPlay) {
      void video.play().catch(() => undefined)
    }
  }

  /**
   * 一次性动作播完通知：委托方是 `PetDirector`（`onActionEnded`）
   *
   * 直接挂成接口约定的属性，`load()` 里绑 `ended` 事件；回调只在非循环动作
   * 播到片尾时触发一次。循环中的源不会触发 `ended`，这里再兜一层判断。
   */
  private readonly handleEnded = (): void => {
    if (this.currentLooping || !this.currentActionId) return
    const id = this.currentActionId
    this.currentActionId = null
    this.onActionEnded?.(id)
  }

  async load(manifest: SkinManifest, ctx: RenderContext): Promise<void> {
    this.ctx = ctx
    this.manifest = manifest

    // 与其它适配器一致：画布缓冲区在 load 内建立
    this.resize(
      ctx.canvas.clientWidth || 320,
      ctx.canvas.clientHeight || 320,
      ctx.dpr || window.devicePixelRatio || 1,
    )

    const video = document.createElement('video')
    video.muted = true
    video.loop = true
    video.playsInline = true
    video.preload = 'auto'
    video.crossOrigin = 'anonymous'
    video.setAttribute('disablepictureinpicture', '')
    video.style.cssText =
      'position:fixed;left:-9999px;top:0;width:1px;height:1px;opacity:0;pointer-events:none'
    video.addEventListener('ended', this.handleEnded)

    this.sourceBase = manifest.assetDir ?? ctx.assetBase
    const url = joinUrl(this.sourceBase, manifest.entry)
    video.src = url

    document.body.appendChild(video)
    this.attached = true
    this.video = video

    await this.waitMetadata(video, url)

    this.layout()

    // 自动播放策略：muted + playsInline 在 Chromium 里放行；万一被拦，
    // 至少还能画第一帧，不该把整个皮肤判为加载失败。
    // 启动即最小化（窗口隐藏）时先不播，等窗口重新可见再开始解码。
    this.shouldPlay = true
    document.addEventListener('visibilitychange', this.handleVisibility)
    if (!document.hidden) {
      try {
        await video.play()
      } catch {
        this.ready = video.readyState >= 2
      }
    }
    this.armFrameHook()
  }

  /**
   * 等视频元数据（宽高、时长）
   *
   * 超时也不阻塞加载：用户可能把素材放在网络盘上，慢一点总比整只宠物消失好。
   * 真正的解码失败由 `error` 事件立刻报出来。
   */
  private waitMetadata(video: HTMLVideoElement, url: string): Promise<void> {
    return new Promise<void>((resolve, reject) => {
      const timer = window.setTimeout(() => {
        cleanup()
        reject(new Error(`视频元数据读取超时: ${url}`))
      }, 15_000)

      const onMeta = (): void => {
        cleanup()
        this.ready = true
        resolve()
      }
      const onError = (): void => {
        cleanup()
        const code = video.error?.code
        reject(new Error(`视频加载失败: ${url}${code ? `（错误码 ${code}）` : ''}`))
      }
      const cleanup = (): void => {
        window.clearTimeout(timer)
        video.removeEventListener('loadedmetadata', onMeta)
        video.removeEventListener('error', onError)
      }

      video.addEventListener('loadedmetadata', onMeta, { once: true })
      video.addEventListener('error', onError, { once: true })
    })
  }

  /**
   * 换一个视频源（右键「动作」菜单）
   *
   * 视频的「动作」就是另一个文件，所以切换是**换素材源**：要重新解封装、等元数据，
   * 中间会有一次短暂停顿。这里不阻塞调用方，失败时保持原视频继续播。
   */
  playAction(action: ActionSpec): void {
    if (action.kind !== 'video' || !action.src) return
    const video = this.video
    if (!video) return

    const url = joinUrl(this.sourceBase, action.src)
    // 待机 / 氛围片段循环播；点击回应等一次性片段播到片尾由 `ended` 回待机
    const looping = action.looping !== false
    this.currentActionId = action.id
    this.currentLooping = looping
    this.shouldPlay = true
    this.dirty = true
    video.loop = looping

    // 同一个源再点一次 = 从头播，不重新解封装
    if (video.src === url) {
      try {
        video.currentTime = 0
      } catch {
        /* 元数据还没到时设 currentTime 会抛，忽略即可 */
      }
      void video.play().catch(() => undefined)
      this.armFrameHook()
      return
    }

    // 切换是异步的：先记下这次要播的动作，等新源就绪后 loop 生效
    void this.switchSource(video, url, looping)
  }

  private async switchSource(
    video: HTMLVideoElement,
    url: string,
    looping: boolean,
  ): Promise<void> {
    this.ready = false
    this.dirty = true
    // 换源会中断解码时钟：挂起的帧回调先撤掉，播起来后再重新挂
    this.cancelFrameHook()
    try {
      video.src = url
      video.loop = looping
      video.load()
      await this.waitMetadata(video, url)
      this.layout()
      await video.play()
      this.shouldPlay = true
      this.armFrameHook()
    } catch (err) {
      // 保留旧画面比换成黑屏好：新源失败时用户至少还看得见角色
      this.ready = video.readyState >= 2
      console.warn('[video] 切换视频失败：', err)
    }
  }

  /**
   * 挂「新视频帧」回调（requestVideoFrameCallback）
   *
   * 视频文件通常 24–30fps，而宠物窗口的 rAF 跟显示器刷新率走（60–180Hz）。
   * 没有这个钩子时同一帧会被 clear + drawImage 重复画 2–6 次；有它之后每次新帧
   * 只画一次。旧内核不支持 rVFC 时 `hasFrameHook` 保持 false，tick 退回每帧都画。
   */
  private armFrameHook(): void {
    const video = this.video as unknown as VideoFrameCallbacks | null
    if (!video || typeof video.requestVideoFrameCallback !== 'function') return
    this.hasFrameHook = true
    if (this.frameHookId !== null) return
    const onFrame = (): void => {
      this.frameHookId = null
      if (this.video !== (video as unknown as HTMLVideoElement)) return
      this.frameSeq += 1
      this.armFrameHook()
    }
    this.frameHookId = video.requestVideoFrameCallback(onFrame)
  }

  private cancelFrameHook(): void {
    const video = this.video as unknown as VideoFrameCallbacks | null
    if (
      video &&
      this.frameHookId !== null &&
      typeof video.cancelVideoFrameCallback === 'function'
    ) {
      video.cancelVideoFrameCallback(this.frameHookId)
    }
    this.frameHookId = null
  }

  /** 绘制矩形：居中 + 底对齐（anchor 可覆盖），规则与静态图一致 */
  private layout(): void {
    const video = this.video
    if (!video) return

    const vw = video.videoWidth || 16
    const vh = video.videoHeight || 9
    const anchor = this.manifest?.render?.anchor ?? { x: 0.5, y: 1 }
    const offset = this.manifest?.render?.offset ?? { x: 0, y: 0 }
    const manual = this.manifest?.render?.scale

    const boxW = this.width || 320
    const boxH = this.height || 320
    const scale = manual ?? Math.min(boxW / vw, boxH / vh)

    const w = vw * scale
    const h = vh * scale
    this.bounds = {
      x: boxW * anchor.x - w * anchor.x + offset.x,
      y: boxH * anchor.y - h * anchor.y + offset.y,
      width: w,
      height: h,
    }
    this.dirty = true
  }

  tick(): void {
    const canvas = this.ctx?.canvas
    const video = this.video
    if (!canvas || !video) return
    // 还没解出帧就画会抛 InvalidStateError（videoWidth 为 0）
    if (!this.ready || video.readyState < 2) return
    // 没有新视频帧、也没有换源/缩放：画布上已经是当前帧，不重复绘制
    if (this.hasFrameHook && !this.dirty && this.frameSeq === this.drawnSeq) return

    const ctx2d = this.ctx2d ?? (this.ctx2d = canvas.getContext('2d'))
    if (!ctx2d) return

    ctx2d.setTransform(1, 0, 0, 1, 0, 0)
    ctx2d.clearRect(0, 0, canvas.width, canvas.height)
    ctx2d.save()
    ctx2d.scale(this.dpr, this.dpr)
    ctx2d.imageSmoothingQuality = 'high'
    ctx2d.drawImage(video, this.bounds.x, this.bounds.y, this.bounds.width, this.bounds.height)
    ctx2d.restore()
    this.drawnSeq = this.frameSeq
    this.dirty = false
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
  }

  /**
   * 命中测试：先过包围盒，再**采样画布 alpha**
   *
   * 视频素材基本上是满幅画面，用包围盒会把整块矩形都当成角色，透明区域点一下
   * 也会拦住拖拽。这里直接读画布像素：alpha 低于阈值算「没点到人」。
   * 只在点击时调用一次，getImageData 的开销可以接受，不做缓存。
   */
  hitTest(x: number, y: number): boolean {
    const { x: bx, y: by, width: bw, height: bh } = this.bounds
    if (x < bx || x > bx + bw || y < by || y > by + bh) return false

    const canvas = this.ctx?.canvas
    if (!canvas) return true

    const ctx2d = this.ctx2d ?? canvas.getContext('2d')
    if (!ctx2d) return true

    const px = Math.round(x * this.dpr)
    const py = Math.round(y * this.dpr)
    try {
      const data = ctx2d.getImageData(px, py, 1, 1).data
      return (data[3] ?? 0) > 16
    } catch {
      // 读不到像素（理论上不会，同源画布）就退回包围盒结论
      return true
    }
  }

  setExpression(): void {}

  setLookAt(): void {}

  getBounds(): Bounds {
    return this.bounds
  }

  /** 视频是否在正常播放（诊断用：HUD 显示 play/pause + 当前时间） */
  playbackState(): { paused: boolean; time: number; readyState: number } | null {
    const video = this.video
    if (!video) return null
    return { paused: video.paused, time: video.currentTime, readyState: video.readyState }
  }

  dispose(): void {
    const video = this.video
    this.onActionEnded = undefined
    this.currentActionId = null
    this.shouldPlay = false
    document.removeEventListener('visibilitychange', this.handleVisibility)
    this.cancelFrameHook()
    if (video) {
      video.removeEventListener('ended', this.handleEnded)
      video.pause()
      // 先断源再摘元素：直接 remove 有时会让解码线程多跑一会儿
      video.removeAttribute('src')
      video.load()
      if (this.attached) video.remove()
    }
    this.video = null
    this.attached = false
    this.ready = false
    this.manifest = null
    this.ctx = null
    this.ctx2d = null
    this.frameSeq = 0
    this.drawnSeq = -1
    this.hasFrameHook = false
    this.dirty = true
    this.bounds = { x: 0, y: 0, width: 0, height: 0 }
  }
}

/** `requestVideoFrameCallback` 在旧 lib.dom 里没有类型声明，单独收窄成可选方法 */
interface VideoFrameCallbacks {
  requestVideoFrameCallback?: (callback: () => void) => number
  cancelVideoFrameCallback?: (handle: number) => void
}

function joinUrl(base: string, path: string): string {
  if (/^(https?:|asset:|blob:|data:)/i.test(path)) return path
  const b = base.endsWith('/') ? base : `${base}/`
  return b + path.replace(/^\/+/, '')
}
