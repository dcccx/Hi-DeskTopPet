/**
 * 皮肤缩略图
 *
 * 缩略图由**宠物窗口在加载成功后自己截**：只有渲染器知道角色实际长什么样，
 * 后端重新解析一遍 Spine/Live2D 素材再画出来，等于把整套渲染逻辑抄第二份。
 *
 * 代价是从未被启用过的皮肤没有缩略图 —— 列表里显示类型占位图，这比画一张
 * 「示意图」诚实。皮肤第一次被设为当前时自动补上。
 */

/** 缩略图逻辑尺寸（3:4，够看清轮廓又不占空间） */
const THUMB_WIDTH = 120
const THUMB_HEIGHT = 160

/** 裁紧后留一点边，免得贴边显得局促 */
const PADDING = 0.04

/**
 * 求画布中「非全透明」内容的包围盒
 *
 * 为什么要裁：截图时机决定不了角色一定撑满画布 —— 换肤后窗口还在按新内容
 * 重排，Live2D 的布局更是等到下一次 resize 才生效，直接整张等比缩会把角色
 * 缩成角落里一小团。按实际像素裁紧再缩放，缩略图才总是「角色占满」。
 *
 * 返回 null 表示整张画布是全透明的（还没画上内容）。
 */
function contentBox(
  source: HTMLCanvasElement,
  ctx: CanvasRenderingContext2D,
): { x: number; y: number; width: number; height: number } | null {
  const { width, height } = source
  ctx.clearRect(0, 0, width, height)
  ctx.drawImage(source, 0, 0)

  let data: Uint8ClampedArray
  try {
    data = ctx.getImageData(0, 0, width, height).data
  } catch {
    // WebGL 画布理论上受同源限制读不了像素；真读不到就退回整张缩放
    return { x: 0, y: 0, width, height }
  }

  let minX = width
  let minY = height
  let maxX = -1
  let maxY = -1
  for (let y = 0; y < height; y += 1) {
    const rowStart = y * width * 4
    for (let x = 0; x < width; x += 1) {
      if (data[rowStart + x * 4 + 3] === 0) continue
      if (x < minX) minX = x
      if (x > maxX) maxX = x
      if (y < minY) minY = y
      if (y > maxY) maxY = y
    }
  }

  if (maxX < 0 || maxY < 0) return null
  return { x: minX, y: minY, width: maxX - minX + 1, height: maxY - minY + 1 }
}

/**
 * 把画布内容压成缩略图 PNG 字节
 *
 * 先裁到内容包围盒再用 contain 方式缩放：桌宠角色通常细长，拉伸会显得很胖。
 */
export async function captureThumbnail(source: HTMLCanvasElement): Promise<number[]> {
  if (source.width === 0 || source.height === 0) {
    throw new Error('画布还没有内容')
  }

  // 借一张同尺寸的 2D 画布读像素：WebGL 画布本身没有 getImageData
  const probe = document.createElement('canvas')
  probe.width = source.width
  probe.height = source.height
  const probeCtx = probe.getContext('2d', { willReadFrequently: true })
  if (!probeCtx) throw new Error('无法创建取景画布')

  const box = contentBox(source, probeCtx)
  if (!box) throw new Error('画布还没有内容')

  const canvas = document.createElement('canvas')
  canvas.width = THUMB_WIDTH
  canvas.height = THUMB_HEIGHT

  const ctx = canvas.getContext('2d')
  if (!ctx) throw new Error('无法创建缩略图画布')

  const usableW = THUMB_WIDTH * (1 - PADDING * 2)
  const usableH = THUMB_HEIGHT * (1 - PADDING * 2)
  const scale = Math.min(usableW / box.width, usableH / box.height)
  const w = box.width * scale
  const h = box.height * scale

  ctx.imageSmoothingEnabled = true
  ctx.imageSmoothingQuality = 'high'
  // 九参数 drawImage：只取包围盒那一块再落到居中位置
  ctx.drawImage(
    source,
    box.x,
    box.y,
    box.width,
    box.height,
    (THUMB_WIDTH - w) / 2,
    (THUMB_HEIGHT - h) / 2,
    w,
    h,
  )

  const blob = await new Promise<Blob | null>((resolve) => canvas.toBlob(resolve, 'image/png'))
  if (!blob) throw new Error('缩略图编码失败')

  const buffer = await blob.arrayBuffer()
  return Array.from(new Uint8Array(buffer))
}
