// 交互行为脚本：与扩展的 runtime.entry 合并在同一个沙箱 Worker 中执行。
// 可用事件：pet:click / pet:dblclick / pet:hover / pet:idle
// bridge.call 调用宿主能力需要 manifest runtime.permissions 里声明对应权限（如 pet:read / pet:act）。

bridge.on('pet:click', function () {
  bridge.log('info', '宠物被单击了')
  bridge
    .call('pet.info', {})
    .then(function (info) {
      bridge.log('info', '宠物状态：' + JSON.stringify(info))
    })
    .catch(function (err) {
      bridge.log('warn', '读取宠物状态失败：' + String((err && err.message) || err))
    })
})
