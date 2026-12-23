/**
 * 定时任务宿主（A5）：挂在常驻的宠物窗口里，监听调度线程的 `task:trigger`
 *
 * 只有真正收到触发事件时才动态 `import` 运行器，避免把 pi-ai / pi-agent-core
 * 打进宠物窗口的首屏 bundle（与聊天窗懒加载同一思路）。多个任务同时到点时串行执行。
 */

import { useEffect } from 'react'
import { listen } from '@tauri-apps/api/event'

import type { TaskTriggerPayload } from '@/core/api'

export function TaskRunnerHost() {
  useEffect(() => {
    let alive = true
    let unlisten: (() => void) | undefined
    const queue: TaskTriggerPayload[] = []
    let running = false

    const pump = async (): Promise<void> => {
      if (running || !alive) return
      const next = queue.shift()
      if (!next) return
      running = true
      try {
        const { runScheduledTask } = await import('@/core/tasks/runner')
        await runScheduledTask(next)
      } catch (err) {
        console.warn('定时任务执行失败', err)
      } finally {
        running = false
        if (alive && queue.length > 0) void pump()
      }
    }

    void listen<TaskTriggerPayload>('task:trigger', (event) => {
      const payload = event.payload
      if (!alive || !payload?.task?.id) return
      // 同一任务同一次触发只排队一次（调度线程与手动运行可能几乎同时到达）
      const duplicated = queue.some(
        (item) => item.task.id === payload.task.id && item.runAt === payload.runAt,
      )
      if (!duplicated) queue.push(payload)
      void pump()
    }).then((fn) => {
      if (alive) unlisten = fn
      else fn()
    })

    return () => {
      alive = false
      unlisten?.()
    }
  }, [])

  return null
}
