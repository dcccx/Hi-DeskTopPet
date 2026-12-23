/**
 * 台词引擎
 *
 * 原则：
 *   1. **不打扰** —— 同一句话短期内不重复，连续触发有最小间隔（由调用方控制）。
 *   2. **可覆盖** —— 皮肤可以在 manifest 里给 `lines`，按触发源覆盖默认池；
 *      没给就退回内置池，空池直接不说话（不报错、不显示占位文字）。
 *   3. **短** —— 气泡只显示 3 秒左右，长句读不完。中文字符控制在 14 字以内。
 *
 * 台词刻意写得克制：桌宠长时间在屏幕上，热闹型文案三天就烦。
 */

export type LineTrigger = 'click' | 'doubleClick' | 'idle' | 'dragEnd' | 'greet'

type LinePool = Record<string, string[]>

const DEFAULT_LINES: Record<LineTrigger, string[]> = {
  click: ['嗯？', '怎么啦', '我在', '别戳啦', '有事吗'],
  doubleClick: ['诶，两下了', '你想干嘛呀', '轻一点'],
  idle: ['有点无聊…', '要不要歇会儿', '该喝水了', '窗外好像不错', '我在这儿呢'],
  dragEnd: ['就这儿吧', '视野不错', '要住下了？'],
  greet: ['我来了', '今天也一起吧', '早上好'],
}

/** 记住最近说过的话，避免连着蹦同一句 */
const RECENT_LIMIT = 4

export class LineEngine {
  private recent: string[] = []

  /**
   * 取一句话。没有可用台词时返回 null（调用方据此跳过气泡）
   *
   * `pools` 按优先级依次覆盖默认池：人格台词 > 皮肤 manifest.lines > 内置默认。
   * 某个池子对当前触发源没有可用台词时继续往下一层找。
   */
  say(trigger: LineTrigger, ...pools: (LinePool | null | undefined)[]): string | null {
    let pool: string[] = []
    for (const candidate of pools) {
      const lines = candidate?.[trigger]
      if (!Array.isArray(lines)) continue
      const valid = lines
        .filter((line) => typeof line === 'string' && line.trim().length > 0)
        .map((line) => line.trim())
      if (valid.length > 0) {
        pool = valid
        break
      }
    }
    if (pool.length === 0) pool = DEFAULT_LINES[trigger] ?? []

    if (pool.length === 0) return null

    const fresh = pool.filter((line) => !this.recent.includes(line))
    // 池子比「最近记录」还小的时候必然全被过滤掉，这时允许重复
    const candidates = fresh.length > 0 ? fresh : pool
    const picked = candidates[Math.floor(Math.random() * candidates.length)]
    if (!picked) return null

    this.recent.push(picked)
    if (this.recent.length > RECENT_LIMIT) this.recent.shift()
    return picked
  }
}
