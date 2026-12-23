import type { PetRenderer, RenderContext, SkinManifest } from './types'
import type { RuntimePack } from './runtime-loader'
import { SpineRenderer } from './SpineRenderer'
import { builtinSpineForSkin } from './spine-builtin'
import { StaticImageRenderer } from './StaticImageRenderer'
import { Live2DRenderer } from './Live2DRenderer'
import { VideoRenderer } from './VideoRenderer'
import { FramesRenderer } from './FramesRenderer'
import { Model3DRenderer } from './Model3DRenderer'

export * from './types'
export * from './runtime-loader'
export * from './spine-compat'
export * from './spine-builtin'
export { SpineRenderer } from './SpineRenderer'
export { StaticImageRenderer } from './StaticImageRenderer'
export { Live2DRenderer, live2dCoreVersion } from './Live2DRenderer'
export { VideoRenderer } from './VideoRenderer'
export { FramesRenderer } from './FramesRenderer'
export { Model3DRenderer } from './Model3DRenderer'

/** 渲染器工厂所需的外部依赖 */
export interface RendererDeps {
  /**
   * 用户导入的 Spine 运行时包
   *
   * 缺省是合法的：开发环境下会回退到内置运行时（见 spine-builtin.ts），
   * 生产环境回退结果恒为空，仍按「请先导入运行时」提示。
   */
  spinePack?: RuntimePack
  /** 素材根目录 URL 前缀 */
  assetBase: string
}

/**
 * 渲染器工厂
 *
 * 按皮肤类型创建对应的适配器。专有运行时缺失时抛出可读错误，由上层提示用户导入。
 */
export async function createRenderer(
  manifest: SkinManifest,
  _ctx: RenderContext,
  deps: RendererDeps,
): Promise<PetRenderer> {
  switch (manifest.type) {
    case 'spine': {
      // 用户导入的包优先（来源可审计、版本更贴素材）；
      // 没有时退到开发内置包，生产环境这一步恒为空。
      // 内置包不设任何界面入口：它只在开发机存在，界面上多一块只会让用户以为已经装过。
      const major = manifest.expectedMajor ?? 4
      // 按素材版本精确匹配（4.0 素材必须用 4.0.x 运行时，不能用 4.3 读二进制 .skel）
      const pack = deps.spinePack ?? (await builtinSpineForSkin(manifest.spineVersion, major))
      if (!pack) {
        // 提示里带上素材自己声明的版本：用户不需要去猜「我这份素材是几版的」
        const who = manifest.spineVersion
          ? `这份素材是 Spine ${manifest.spineVersion}，`
          : `这份素材是 Spine ${major}.x，`
        throw new Error(
          `${who}需要 ${major}.x 运行时。请到「设置 → 渲染器」导入 ` +
            `Spine ${major}.x 的运行时（需自行从 esotericsoftware.com 获取，并持有 Spine Editor 许可）。`,
        )
      }
      if (!deps.spinePack && import.meta.env.DEV) {
        console.warn(
          `[spine] 未导入运行时，使用开发内置 ${pack.version}（素材 ${manifest.spineVersion ?? `${major}.x`}）`,
        )
      }
      return new SpineRenderer({
        pack,
        expectedMajor: manifest.expectedMajor ?? pack.major,
      })
    }

    case 'live2d':
      // 运行时（Cubism Core + pixi-live2d-display）由适配器按需拉取，
      // 不在这里做存在性检查：Spine 用户不该为 Live2D 付首屏成本。
      return new Live2DRenderer()

    case 'model3d':
      // three.js 由适配器按需动态 import，2D 用户不付这段体积
      return new Model3DRenderer()

    case 'video':
      return new VideoRenderer()

    case 'frames':
      return new FramesRenderer()

    case 'static':
      return new StaticImageRenderer()
  }
}
