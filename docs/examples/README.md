# 写一个 `.petwidget`（小工具扩展包）

这是**包作者**看的说明；设计与安全边界见 `../11-WIDGET-PLATFORM.md` §10 / §23。
最快的上手方式是跑一遍同目录的 `make-demo-petwidget.py`，改里面的 `MANIFEST` 再打包。

```bash
python docs/examples/make-demo-petwidget.py my-widget.petwidget
```

然后把 `my-widget.petwidget` 拖进应用的小工具库窗口。

## 1. 包结构

`.petwidget` 就是一个 zip（扩展名改成 `.petwidget`），里面只允许这三个文件：

```
my-widget.petwidget
├─ widget.json       必需，声明清单
├─ thumbnail.png     必需，**正好** 256×160 的 PNG
└─ template.html     可选，纯静态占位；含 <script> 会被拒（首版只存不渲染）
```

多一个文件都会被拒（没有 `assets/` 这类口子）。把整个文件夹压缩也可以：
只要根目录没有 `widget.json`、而唯一一层前缀下有，就按那个前缀解析。

包体 ≤ 2 MB，条目 ≤ 64，不允许符号链接与 `..`。

## 2. `widget.json`

```json
{
  "schema": 1,
  "id": "com.example.github-user",
  "name": "GitHub 用户",
  "version": "1.0.0",
  "author": "你",
  "description": "显示某个 GitHub 用户的仓库数与关注者",
  "size": { "w": 240, "h": 104 },
  "fit": "scale",
  "refresh": 600,
  "data": [
    {
      "id": "user",
      "url": "https://api.github.com/users/{{user}}",
      "hosts": ["api.github.com"],
      "params": {
        "user": { "type": "string", "label": "用户名", "default": "tauri-apps" }
      },
      "pick": { "repos": "public_repos", "followers": "followers", "login": "login" }
    }
  ],
  "view": {
    "type": "fields",
    "title": "@{{login}}",
    "fields": [
      { "label": "仓库", "value": "{{repos}}", "align": "right" },
      { "label": "关注者", "value": "{{followers}}", "align": "right" }
    ]
  }
}
```

### 字段约束（导入时逐条校验，失败会一次列出全部问题）

| 字段 | 规则 |
|---|---|
| `schema` | 必须 `1` |
| `id` | 反域名，3–64 字符，只允许 `a-z 0-9 . _ -`，至少两段，不认大写 |
| `name` | 非空，≤ 40 字符（库卡片标题） |
| `version` | `1.0.0` 这种数字点分，最多三段 |
| `size` | 宽 120–800、高 60–600；默认 / 基准窗口尺寸（`scale` 的设计稿尺寸）。非锁定时用户可自由拉伸，范围按基准推导（宽 60%–300% 且至少 120–480，高 90%–300% 且至少 60–300，再受工作区 90%/80% 限制） |
| `fit` | 可选：`scale`（缺省，整张卡片等比缩放）或 `responsive`（字号/间距随窗口重排）；其它值拒收 |
| `refresh` | 30–86400 秒，默认 300 |
| `data` | ≤ 6 个数据源；每个 `id` 唯一、只允许 `a-z 0-9 _ -` |
| `data[].url` | 必须 `https://`；不能带端口、userinfo、`#片段`；路径/查询只能是可见 ASCII |
| `data[].hosts` | 必须**正好**是 `url` 的域名（大小写无关），多写少写都拒 |
| `data[].params` | ≤ 8 个；值 ≤ 64 字符；`{{名字}}` 必须在 `params` 里声明过 |
| `data[].pick` | ≤ 12 个；键只允许 `a-z 0-9 _ -`；值只支持点号路径 + `[n]` 下标 |
| `view.type` | 只能是 `fields` 或 `text` |
| `view.fields` | ≤ 6 行；`label` ≤ 12 字符；`value` ≤ 80；`align` 只能是 `left` / `right` |
| `view.text` | ≤ 300 字符 |
| `view` 里的 `{{...}}` | 必须是某个 `pick` 的键；`{{name}}` 特指清单的 `name` |

## 3. 取数与渲染是怎么发生的

1. 应用按 `refresh` 间隔（窗口隐藏时暂停）用**后端**发 `GET`：把 `params` 的值百分号编码后
   填进 `{{占位符}}`，只允许打到 `hosts` 里那一个域名。
2. 响应必须是 JSON。应用按 `pick` 的点号路径取值，标量转成字符串（数字自动去掉多余小数位）。
3. 取不到的字段显示 `—`，不会整卡报错；整次失败保留上一次的数值并标「未更新」。
4. `view` 由应用自己的渲染器画，**包里没有任何代码会被执行**。

用户可以在「设置 → 小工具」的已添加行里改你声明的参数，改完立刻按新参数重取。

## 4. 不支持的事（首版边界，写死）

- 不跟随 302 跳转 —— 直接把最终地址写进清单
- 不发 `Accept-Encoding`，也不接受压缩响应
- 不支持 POST / 鉴权头 / cookie。要 API key 的服务现阶段不合适
- 不支持多页、滚动、图表、自定义字体与图标（只有 `thumbnail.png`）
- `template.html` 只校验不渲染

## 5. 常见拒绝原因与改法

| 报错 | 原因 |
|---|---|
| `包里有多余文件：…` | 只允许 `widget.json` / `thumbnail.png` / `template.html` |
| `thumbnail.png 必须是 256×160，实际 128×80` | 缩略图尺寸不对，按 16:10 重出 |
| `thumbnail.png 里没有图像数据（IDAT）` | 文件被截断，或根本不是 PNG |
| `hosts 必须与 url 的域名一致 —— url 是 a.com，hosts 写的是 [b.com]` | 两处写成一样的 |
| `url 里的 {{symbol}} 没有在 params 里声明` | 补 `params.symbol`，或删掉占位符 |
| `视图引用了 {{lastt}}，但没有任何 data.pick 取这个字段` | 占位符拼错了，或 `pick` 少了一项 |
| `refresh 是 5 秒，必须在 30–86400 之间` | 数据源扛不住这么密的请求 |
| `fit「xxx」不支持` | 只能写 `scale`（缺省）或 `responsive` |

## 6. 两种缩放适配怎么选（`fit`）

- **`scale`（缺省）**：按 `size` 排好的设计稿整体等比缩放。适合字段固定、想把卡片
  「一键放大/缩小」的包；窗口拉成非设计宽高比时内容居中、两侧留空，不会挤压变形。
  代价是放大后所有文字/间距一起变大（没有 10px→30px 这种失控字体，但有比例放大）。
- **`responsive`**：字号、间距、两栏布局随窗口宽高用容器查询自适应，字号有上下限；
  适合字段多、希望宽而矮 / 窄而高时重新分配空间的包。作者需要自测接近最小尺寸
  （`size.w × 0.6`、`size.h × 0.9`）时不裁掉最后一行。

两者可在**不同包**间共存，同一个包选一个写进 `widget.json` 的顶层 `fit` 即可。
用户在桌面上非锁定时可以自由拉伸；锁定后位置与大小一起锁住。

## 7. 自测清单（提交给别人之前）

- [ ] 在「小工具库」里能导入，卡片显示自己的缩略图
- [ ] 拖到桌面后 5 秒内出现数值（不是 `—`）
- [ ] 断网后再看：数值还在，角落标「未更新」
- [ ] 改参数（设置 → 小工具）后数值跟着变
- [ ] 非锁定时把窗口拉大/缩到接近最小尺寸，内容完整不裁切
- [ ] 卸载后桌面实例一起消失，库卡片也没了
