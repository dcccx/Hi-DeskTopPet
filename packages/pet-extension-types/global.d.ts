/**
 * 在扩展脚本里启用全局 `bridge` 类型：
 *
 * ```ts
 * // 扩展目录/types.d.ts
 * /// <reference types="pet-extension-types/global" />
 * ```
 *
 * 或在脚本顶部直接：
 * ```ts
 * /// <reference types="pet-extension-types/global" />
 * ```
 *
 * 全局 `bridge: PetBridge` 声明在 `index.d.ts` 里，这里只负责引用。
 */
/// <reference path="./index.d.ts" />
export {}
