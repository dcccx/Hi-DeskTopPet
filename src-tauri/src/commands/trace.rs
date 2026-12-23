//! 前端 → 终端 的调试输出通道
//!
//! 为什么需要它：宠物窗口是 WebView2，默认不带 devtools，`console.log` 只落在
//! 那个看不见的控制台里。窗口里能看到的 HUD 需要 `?debug`、且一秒钟才刷一次，
//! 排查「一帧内发生的状态变化」（缩放阻尼、帧循环）时完全抓不住。
//!
//! 用法：前端 `devTrace('scale', \`s=${s} t=${t} dt=${dt}\`)`，终端里就能看到
//! `[trace] scale s=2.21 t=2.3 dt=0.016`，时间戳由日志框架补。
//! 只在 debug 构建里真正输出，release 里静默丢弃（前端无需判断构建类型）。

/// 打一行前端调试日志（release 构建里是空操作）
#[tauri::command]
pub fn dev_trace(scope: String, detail: String) {
    if !cfg!(debug_assertions) {
        return;
    }
    // 作用域里只留 ASCII 与常见符号，避免前端塞进换行把日志撑乱
    let scope: String = scope
        .chars()
        .filter(|c| c.is_ascii_graphic() || *c == ' ')
        .take(24)
        .collect();
    log::info!("[trace] {scope} {detail}");
}

/* -------------------------------------------------------------------------- */
/* AI 工具审计（A2）                                                           */
/* -------------------------------------------------------------------------- */

/// 清洗审计字段：工具名只留 ASCII 安全字符（≤40）；决策只认白名单；摘要去控制字符并截断（≤140）
fn sanitize_audit(tool: &str, detail: &str, decision: &str) -> (String, String, String) {
    let tool: String = tool
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || *c == '_' || *c == '-')
        .take(40)
        .collect();
    let decision = match decision {
        "auto" | "approved" | "denied" | "timeout" | "aborted" | "blocked" => decision,
        _ => "unknown",
    }
    .to_string();
    let detail: String = detail
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .take(140)
        .collect();
    (tool, detail.trim().to_string(), decision)
}

/// AI 工具调用的审计日志（A2，docs/05 §12.3）
///
/// 只记录工具名、脱敏参数摘要、审批决策、成功与否和耗时 —— 不记录对话全文、
/// Key、完整路径。release 构建也写（走 tracing → 日志文件）。
/// 字段清洗见 `sanitize_audit`，保证一行一条、不会把日志撑乱。
#[tauri::command]
pub fn ai_audit(tool: String, detail: String, decision: String, duration_ms: u64, ok: bool) {
    let (tool, detail, decision) = sanitize_audit(&tool, &detail, &decision);
    log::info!(
        "[ai-tool] tool={tool} decision={decision} ok={ok} duration_ms={duration_ms} detail={detail}"
    );
}

#[cfg(test)]
mod tests {
    use super::sanitize_audit;

    #[test]
    fn audit_fields_are_sanitized() {
        let (tool, detail, decision) = sanitize_audit("open_dock_item", "id=m1", "approved");
        assert_eq!(tool, "open_dock_item");
        assert_eq!(detail, "id=m1");
        assert_eq!(decision, "approved");

        let (tool, _, _) = sanitize_audit("bad tool!\n", "", "auto");
        assert_eq!(tool, "badtool");
        assert_eq!(sanitize_audit(&"a".repeat(80), "", "auto").0.len(), 40);

        let (_, detail, _) = sanitize_audit("x", "cue=success\nok", "auto");
        assert_eq!(detail, "cue=success ok");
        let (_, long, _) = sanitize_audit("x", &"字".repeat(200), "auto");
        assert_eq!(long.chars().count(), 140);
        assert_eq!(sanitize_audit("x", "  ", "auto").1, "");

        let (_, _, decision) = sanitize_audit("x", "", "everything");
        assert_eq!(decision, "unknown");
    }
}
