# 人格写作指南（persona-guide）

人格存在 `persona.yaml`（每只宠物一份副本，路径 `<工作区>/pets/<petId>/persona.yaml`；全局人格库在 `<appdata>/personas/<id>.yaml`）。在 pet-maker 流程里，你只需要填 `pet-mod.json` 的 `personality`，`build_pet.py` 会生成规范 `persona.yaml`。

## 人格在宿主里如何生效

| 场景 | 行为 |
| --- | --- |
| AI 聊天 / Agent | `persona.yaml` 的 name / description / traits / speech / behavior 会拼进 system prompt（只影响语气与说话方式，**不授予任何权限或工具**） |
| 宠物气泡台词 | 优先级：**人格 `lines` > 皮肤 manifest.lines > 宿主默认台词池**；`lines.idle` 为空时用 `behavior.idleChatter` 兜底 |
| 台词触发源 | `click`（单击）、`doubleClick`（双击）、`idle`（随机闲聊）、`dragEnd`（拖拽放下）、`greet`（出现/问候） |
| 语义 cue 动作 | `cues.<cue>` 的关键词会去匹配当前皮肤的动作 `label / name / id`（不区分大小写）；命中则优先播放该动作/表情，未命中回落默认池 |
| 切换皮肤 | 切换皮肤 = 切换宠物；设置页选择人格会把全局人格库条目复制到当前宠物 `persona.yaml` |

## 字段与上限（超出会被宿主归一化截断）

| 字段 | 类型 | 上限 | 说明 |
| --- | --- | --- | --- |
| `personality.id` | string | 1–32 字符 | 人格 id，同时是文件名。允许中文、小写字母、数字、`-`、`_`；**禁止** ASCII 大写、空格、点、`/`、`\`、Windows 保留名（con/nul/com1…）；不要用内置 id `default`、`whale` |
| `name` | string | 40 字 | 显示名，不能为空 |
| `description` | string | 200 字 | 一句话简介 |
| `traits` | string[] | 8 个 × 16 字 | 性格标签 |
| `speech.style` | string | 120 字 | 说话风格 |
| `speech.emoji` | bool | — | 是否用颜文字/emoji |
| `speech.formality` | string | 40 字 | 亲切/正式程度 |
| `speech.catchphrases` | string[] | 8 个 × 24 字 | 口癖 |
| `behavior.morningGreeting` | string | 120 字 | 早上问候 |
| `behavior.idleChatter` | string[] | 12 句 × 60 字 | 发呆时说的话（也是 `lines.idle` 兜底） |
| `behavior.tiredResponse` | string | 120 字 | 用户疲惫时的回应 |
| `behavior.praiseStyle` | string | 120 字 | 夸奖风格 |
| `behavior.refuseStyle` | string | 120 字 | 拒绝风格 |
| `lines.click` | string[] | 12 句 × 60 字 | 单击台词 |
| `lines.doubleClick` | string[] | 12 句 × 60 字 | 双击台词 |
| `lines.idle` | string[] | 12 句 × 60 字 | 发呆台词 |
| `lines.dragEnd` | string[] | 12 句 × 60 字 | 拖拽放下台词 |
| `lines.greet` | string[] | 12 句 × 60 字 | 出现/问候台词 |
| `cues.think/drop/success/error/click/doubleClick` | string | 24 字 | 语义 cue → 动作关键词；留空时由 `actions[].cue` 自动补 |

空数组 = 不覆盖该触发源，回落到下一级台词池。字段全部会做空白合并、去空项、限长。

## 写作要点

1. **像人设，不像说明书**：`description` 写「它是什么样」，`speech.style` 写「它怎么说话」，`behavior` 写「它在具体情境怎么反应」。
2. **台词要短、能独立成立**：单句 ≤60 字，建议 6–24 字；气泡显示时间有限，长句来不及看。
3. **差异感**：click 是被打扰的即时反应；doubleClick 更热情；idle 是自说自话；dragEnd 是位置变化后的吐槽；greet 是刚上线。别五个触发源写同一类句子。
4. **口癖克制**：1–3 个，别每句都用，否则像复读机。
5. **性格标签 2–4 个**，彼此有一点反差更鲜活（「嘴硬心软」「表面懒散其实细心」）。
6. **不要越权承诺**：人格只影响说话风格；不要写「能帮主人执行命令/操作电脑/记住所有事」之类描述，避免模型产生错误预期。
7. **cue 关键词要对得上动作 label**：例如 `cues.think: "思考"` 要求皮肤里有 label 含「思考」的动作。用模板里的 6 个动作 label（待机/点击回应/双击回应/思考/成功/出错）时保持 cues 原样即可；删了某个动作就把对应 cue 清空或改关键词。

## 生成后的 persona.yaml 形态（由 build_pet.py 生成）

```yaml
name: "泡泡猫"
description: "看起来懒洋洋，其实很黏人的吐槽系小猫。"
traits:
  - "慵懒"
  - "嘴硬心软"
  - "爱吐槽"
speech:
  style: "短句、慢悠悠，吐槽完会补一句关心"
  emoji: true
  formality: "随和"
  catchphrases:
    - "喵呜~"
behavior:
  morningGreeting: "早——喵……今天也勉强陪你一下吧。"
  tiredResponse: "累了就趴一会儿吧，我帮你看着。"
  praiseStyle: "先别扭地哼一声，再小声夸回去"
  refuseStyle: "懒懒地拖长音说不要"
  idleChatter:
    - "又在摸鱼？"
lines:
  click:
    - "干嘛啦，喵。"
    - "在的在的……"
  doubleClick:
    - "哇——两下！"
  idle:
    - "发呆中……"
  dragEnd:
    - "就放这儿吧，喵。"
  greet:
    - "我来了，喵。"
cues:
  think: "思考"
  drop: "惊讶"
  success: "成功"
  error: "出错"
  click: "点击回应"
  doubleClick: "双击回应"
```

## 常见问题

- **人格列表里没有新人格**：`personas/<id>.yaml` 文件名就是 id；确认 id 合法（不能大写/空格/点），YAML 能解析（`validate_pet.py` 会查），然后关掉设置窗口重开。
- **改完没变化**：改的是 `pet-mod.json` 却没有重新 `build_pet.py` + `install_pet.py`；或者设置页已经选择了该人格，但当前宠物 `pets/<petId>/persona.yaml` 是旧副本——重新在 设置 → AI → 人格 里选一次即可覆盖。
- **内置人格不能覆盖**：`default`（贴心小助手）和 `whale`（鲸鱼娘）是内置只读 id，自定义人格换别的 id/名字。
- **cue 不触发动作**：检查 `cues` 关键词是否出现在动作 label/id 里；`validate_pet.py` 会对匹配不到任何动作的 cue 给出警告。
