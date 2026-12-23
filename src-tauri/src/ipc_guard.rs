//! 应用命令的窗口守卫（补 docs/04 §3.5 的 ACL 缺口）
//!
//! **背景**：Tauri 2 的 capability 只约束**插件**命令；我们自己用 `#[tauri::command]`
//! 注册的命令不进 ACL，任何已建窗口都能 `invoke`。外部导入小工具跑在
//! `widget-ext-*` 窗口里，如果不拦，它可以绕过宿主直接调 `dock_launch` /
//! `config` / `skins_import` 等敏感命令。
//!
//! **口径**：默认拒绝。只有宿主自己的窗口 label 能调应用命令：
//!   - 固定窗口：`pet` / `library` / `chat` / `settings` / `bubble` / `toast` / `widget-ghost`
//!   - 快捷通道表单：`dock-form-*`（有非空后缀）
//!   - 内置小工具：`widget-<内置种类>-<序号>`（白名单种类见 [`BUILTIN_WIDGET_KINDS`]）
//!
//! 其余一律拒绝并记 WARN 日志（含将来任何以 `widget-ext-` 开头的第三方窗口）。
//! 守卫在 `invoke_handler` 外层统一执行，新增命令不需要逐个记得加 window 参数；
//! 新增**内置**小工具种类时记得往白名单补一项，否则它调应用命令会被拒。

/// 宿主自己的固定窗口 label
const FIXED_LABELS: &[&str] = &[
    "pet",
    "library",
    "chat",
    "settings",
    "bubble",
    "toast",
    "approval",
    "widget-ghost",
    // 旧版本曾用过的移动坞窗口 label，保留放行避免老配置回归时出怪问题
    "dock",
    "panel",
];

/// 内置小工具种类：窗口 label 形如 `widget-<kind>-<序号>`
const BUILTIN_WIDGET_KINDS: &[&str] = &[
    "clock", "sys", "disk", "weather", "todo", "pomodoro", "dock",
];

/// 只判断 label 是否属于宿主可信窗口（单元测试与运行期共用）
pub fn is_trusted_label(label: &str) -> bool {
    if FIXED_LABELS.contains(&label) {
        return true;
    }
    if let Some(rest) = label.strip_prefix("dock-form-") {
        return !rest.is_empty();
    }
    if let Some(rest) = label.strip_prefix("widget-") {
        // 内置 widget label 必须是 `<kind>-<数字序号>`；
        // `widget-ext-<...>` 的 rest 以 `ext-` 开头，不会匹配任何内置种类
        for kind in BUILTIN_WIDGET_KINDS {
            if let Some(tail) = rest.strip_prefix(kind) {
                if let Some(num) = tail.strip_prefix('-') {
                    return !num.is_empty() && num.bytes().all(|b| b.is_ascii_digit());
                }
            }
        }
        // 声明式扩展贡献的小工具（E2）：窗口仍由宿主渲染，label 形如
        // `widget-contrib-<扩展与贡献 slug>-<序号>`；只放行这一前缀 + 纯数字序号
        if let Some(tail) = rest.strip_prefix("contrib-") {
            if let Some((slug, num)) = tail.rsplit_once('-') {
                return !slug.is_empty()
                    && !num.is_empty()
                    && num.bytes().all(|b| b.is_ascii_digit());
            }
        }
    }
    false
}

/// invoke 入口守卫：返回 `Some(拒绝原因)` 表示不放行
pub fn reject_reason(label: &str, command: &str) -> Option<String> {
    if is_trusted_label(label) {
        None
    } else {
        Some(format!(
            "无权限：窗口「{label}」不能调用应用命令「{command}」"
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn trusted_internal_windows_pass() {
        for label in [
            "pet",
            "library",
            "chat",
            "settings",
            "bubble",
            "toast",
            "widget-ghost",
            "dock",
            "dock-form-dock-1",
            "widget-clock-1",
            "widget-sys-2",
            "widget-disk-3",
            "widget-weather-4",
            "widget-todo-5",
            "widget-pomodoro-6",
            "widget-dock-7",
            "widget-contrib-com-example-demo-1234-1",
        ] {
            assert!(is_trusted_label(label), "{label} 应放行");
        }
    }

    #[test]
    fn extension_and_unknown_windows_are_denied() {
        for label in [
            "widget-ext-com-example-1234-1",
            "widget-ext-foo-1",
            "widget-ext-",
            "widget-unknown-1",
            "widget-clock-",
            "widget-clock-abc",
            "dock-form-",
            "external",
            "",
            "widget-",
        ] {
            assert!(!is_trusted_label(label), "{label} 应拒绝");
            let reason = reject_reason(label, "dock_launch").expect("应给出拒绝原因");
            assert!(reason.contains("dock_launch"));
        }
    }
}
