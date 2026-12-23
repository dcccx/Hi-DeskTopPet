// 脚本型小工具入口：运行在沙箱 Worker 中（没有 DOM / fetch，只能通过 bridge 与宿主交互）
// 用 bridge.render(view) 提交受限视图树；按钮点击会以 widget:action 事件回传。
//
// 可用视图节点：stack / row / text / bar / button / spacer
// 类型提示：在扩展目录放一个 types.d.ts，内容为 /// <reference types="pet-extension-types/global" />

var count = 0

function draw() {
  bridge.render({
    type: 'stack',
    gap: 6,
    children: [
      { type: 'text', text: '点击次数：' + count, size: 'lg', bold: true },
      {
        type: 'row',
        gap: 6,
        children: [
          { type: 'button', label: '+1', action: 'inc', primary: true },
          { type: 'button', label: '-1', action: 'dec' }
        ]
      }
    ]
  })
}

bridge.on('widget:action', function (payload) {
  var action = payload && payload.action
  if (action === 'inc') count += 1
  else if (action === 'dec') count -= 1
  draw()
})

draw()
