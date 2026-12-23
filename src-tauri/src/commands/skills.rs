//! 技能管理命令（A5 后续）：按宠物查看 / 打开 / 关闭 / 安装 / 导入 / 删除技能
//!
//! 纯逻辑在 `crate::skills`；这里只做参数转发。

use tauri::{AppHandle, Runtime};

use crate::skills::{self, PetSkillItem, PetSkillPet, SkillDetail, SkillSummary};

/// 可管理的宠物列表（当前宠物置顶）
#[tauri::command]
pub fn skill_pets<R: Runtime>(app: AppHandle<R>) -> Result<Vec<PetSkillPet>, String> {
    skills::list_pets(&app)
}

/// 某只宠物视角的技能列表（含未安装 / 已关闭状态）
#[tauri::command]
pub fn skill_list_for_pet<R: Runtime>(
    app: AppHandle<R>,
    pet_id: String,
) -> Result<Vec<PetSkillItem>, String> {
    skills::list_skills_for_pet(&app, &pet_id)
}

/// 为某只宠物安装 / 卸载非内置技能（安装即启用）；返回刷新后的技能列表
#[tauri::command]
pub fn skill_set_installed<R: Runtime>(
    app: AppHandle<R>,
    pet_id: String,
    name: String,
    installed: bool,
) -> Result<Vec<PetSkillItem>, String> {
    skills::set_skill_installed(&app, &pet_id, &name, installed)
}

/// 对某只宠物打开 / 关闭技能；返回刷新后的技能列表
#[tauri::command]
pub fn skill_set_enabled<R: Runtime>(
    app: AppHandle<R>,
    pet_id: String,
    name: String,
    enabled: bool,
) -> Result<Vec<PetSkillItem>, String> {
    skills::set_skill_enabled(&app, &pet_id, &name, enabled)
}

/// 读取某只宠物可获取技能的全文（「查看」弹窗）
#[tauri::command]
pub fn skill_detail_for_pet<R: Runtime>(
    app: AppHandle<R>,
    pet_id: String,
    name: String,
) -> Result<SkillDetail, String> {
    skills::skill_detail_for_pet(&app, &pet_id, &name)
}

/// 把技能文件 / 技能目录导入全局技能池（导入后对所有宠物默认关闭）
#[tauri::command]
pub fn skill_import<R: Runtime>(app: AppHandle<R>, source: String) -> Result<SkillSummary, String> {
    skills::import_skill(&app, &source)
}

/// 删除某只宠物专属目录里的技能（AI 自建 / 宠物专属技能可删；内置 / 全局池 / 扩展技能拒绝）
#[tauri::command]
pub fn skill_delete_for_pet<R: Runtime>(
    app: AppHandle<R>,
    pet_id: String,
    name: String,
) -> Result<Vec<PetSkillItem>, String> {
    skills::delete_pet_skill(&app, &pet_id, &name)
}
