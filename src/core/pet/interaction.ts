/**
 * 宠物交互状态机（M4）
 *
 * 三态：`IDLE`（空闲）→ `REACTING`（按下，等待判定单击 / 双击）→ `DRAGGING`（超过位移阈值，
 * 交给系统拖拽循环）；抬手后回到 `IDLE`。把原先散落在 ref 里的「按下点 + dragging 标记」
 * 收成显式状态机，行为不变：≤ 4 逻辑像素视为点击，超过即进入拖动。
 */

export type PetInteractionState = 'IDLE' | 'REACTING' | 'DRAGGING'

export type PointerUpOutcome =
  { outcome: 'click'; heldMs: number } | { outcome: 'drag-end' } | { outcome: 'none' }

export class PetInteractionMachine {
  private state: PetInteractionState = 'IDLE'
  private downX = 0
  private downY = 0
  private downAt = 0

  /** 当前状态（只读） */
  get current(): PetInteractionState {
    return this.state
  }

  /** 左键按下：进入 REACTING（拖动中忽略新的按下） */
  pointerDown(x: number, y: number, now: number = Date.now()): void {
    if (this.state === 'DRAGGING') return
    this.state = 'REACTING'
    this.downX = x
    this.downY = y
    this.downAt = now
  }

  /**
   * 指针移动：超过阈值时从 REACTING 进入 DRAGGING；返回 true 表示本次应开始拖动
   * （调用方随后触发 `startDragging`，窗口进入系统拖拽循环后不再收到 pointerup）。
   */
  pointerMove(x: number, y: number, threshold = 4): boolean {
    if (this.state !== 'REACTING') return false
    if (Math.hypot(x - this.downX, y - this.downY) <= threshold) return false
    this.state = 'DRAGGING'
    return true
  }

  /**
   * 抬手：DRAGGING → drag-end；REACTING → click（附按住时长）；IDLE / 无按下 → none。
   * 无论哪种结果都会回到 IDLE。
   */
  pointerUp(now: number = Date.now()): PointerUpOutcome {
    const prev = this.state
    this.state = 'IDLE'
    if (prev === 'DRAGGING') return { outcome: 'drag-end' }
    if (prev === 'REACTING') return { outcome: 'click', heldMs: Math.max(0, now - this.downAt) }
    return { outcome: 'none' }
  }

  /** 指针离开 / 窗口失焦：放弃当前按下态，回到 IDLE */
  cancel(): void {
    this.state = 'IDLE'
  }
}
