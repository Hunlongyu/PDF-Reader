<p align="center">
  <img src="assets/pdf-reader.png" width="76" alt="">
</p>

<h1 align="center">PDF Reader</h1>

<p align="center">适用于 Windows、macOS 和 Linux 的 PDF 阅读器。Lite 和 Pro 均可免费下载、免费使用。</p>

<p align="center">
  <img src="assets/badges.svg" width="632" alt="Windows · macOS 14+ · Linux · x64 与 ARM64 · v0.7.3 · 简体中文与 English">
</p>

<p align="center">
  <a href="#下载"><strong>下载安装包或便携版</strong></a>
  &nbsp; · &nbsp;
  <a href="https://github.com/Hunlongyu/PDF-Reader/releases/tag/v0.7.3">v0.7.3 更新说明</a>
  &nbsp; · &nbsp;
  <a href="https://github.com/Hunlongyu/PDF-Reader/releases">版本记录</a>
</p>

## Lite 和 Pro 怎么选

**两个版本都免费，无需购买或订阅。** Pro 只表示功能更多。日常阅读、查找和摘录选 **Lite**，需要自定义书签、识别扫描件、翻译或 AI 对话选 **Pro**。

| 功能 | Lite | Pro |
| --- | :---: | :---: |
| 多标签、目录、缩略图、断点续读 | ✓ | ✓ |
| PDF 改名或移动后续读 | ✓ | ✓ |
| 全文查找、搜索结果侧栏、文档属性 | ✓ | ✓ |
| 跨页选择、智能复制、提取嵌入图片 | ✓ | ✓ |
| 全部、当前页或自定义页码打印 | ✓ | ✓ |
| 本地配置、便携数据模式 | ✓ | ✓ |
| 自定义书签 | — | ✓ |
| 阅读统计、阅读日历 | — | ✓ |
| 本地 OCR、扫描件查找 | — | ✓ |
| 扫描页选词、框选识别、混合页补识别和可选 OCR 缓存 | — | ✓ |
| AI 对话、快捷指令、可选对话记录 | — | ✓ |
| 全文或指定页码提问、引用定位 | — | ✓ |
| 本页、章节与全文总结 | — | ✓ |
| AI 翻译、DeepL 翻译、自动翻译 | — | ✓ |
| 全文翻译、双语对照、双向划词高亮 | — | ✓ |
| 多个 AI 实例、独立选择模型、代理设置 | — | ✓ |

Lite 独立编译，不包含 AI 和 OCR 模块。Pro 的 OCR 模型按需下载，下载后可离线识别。**AI 和在线翻译需要自行配置服务**，第三方服务商可能按用量收费，PDF Reader 不收取这些费用。

[下载 Lite 或 Pro](#下载) · [配置 Pro](docs/pro.md) · [从源码构建](docs/release.md#本地构建-lite-和-pro)

## 按目录读长文

打开带书签的 PDF，左侧默认显示目录。输入标题中的几个字，就能找到折叠在多级目录里的章节。查完引用的章节，点一下后退就能回到原来的段落。

[![浅色主题下的《山川行记》，左侧目录列出五个章节，右侧显示封面。](assets/screenshots/outline.png)](assets/screenshots/outline.png)

## 在全文中定位关键词

按 `Ctrl+F` 从当前页开始查找，使用 `Ctrl+Shift+F` 展开右侧搜索结果（macOS 使用 `Cmd`）。点击右侧片段或正文滚动条上的标记可跳到原文。

每份 PDF 的右栏默认收起。切回已打开的文档时，会恢复各自的开合状态、宽度、工具标签、搜索词和结果列表位置。切书时会优先显示目标页的预览，再补齐清晰页面。最近两份后台文档的页面图像合计最多缓存 24 MiB，仅保存在内存中。

点击工具栏的「文档属性」或按 `Ctrl+D`（macOS 使用 `Cmd+D`），可在右栏查看文件信息和当前页尺寸。翻页时尺寸会更新。点击文件名旁的复制按钮可复制全部属性。

按 `Ctrl+B` 展开或收起左侧目录和缩略图。拖动两侧分隔线调整宽度，双击恢复默认宽度。窗口过窄时只显示最近展开的一栏，拉宽后自动恢复。

[![在《自然地理读本》中查找“山谷”，左侧保留目录，右侧显示匹配片段，正文高亮当前结果。](assets/screenshots/search.png)](assets/screenshots/search.png)

查英文资料时，可以区分大小写或只匹配完整单词。纯图片扫描件需要先做文字识别，才能查找和复制文字。

## 打印文档

Lite 和 Pro 都支持打印。在工具栏点击「打印」或按 `Ctrl+P`（macOS 用 `Cmd+P`），在右栏选择全部、当前页或自定义页码。输入 `5,1-3` 会按第 5、1、2、3 页的顺序打印。重复页码只打印一次。可设置份数、适合可打印区或实际大小、自动旋转和灰度。选择实际大小时，超出纸张可打印区域的内容会被裁切。

Windows 会打开系统打印对话框，可选择打印机并在打印机属性中调整纸张、方向及设备支持的双面选项。macOS 和 Linux 通过 CUPS 直接提交到默认打印机，点击「立即打印」前请确认默认设备。任务提交后可在系统打印队列中管理。打印使用原始 PDF 页面，搜索高亮和双语对照栏不会印到纸上。

## 按缩略图翻页

只记得一张图的样子，也能从缩略图找到那一页。放大图表、旋转横向页面，或让整页适合窗口大小，都不会改动原文件。界面可选浅色、深色或跟随系统。

[![深色主题下通过缩略图翻到《山川行记》第三页“山野入夜”。](assets/screenshots/thumbnails.png)](assets/screenshots/thumbnails.png)

## 同时查阅多份资料

- **拖放打开**　将多个 PDF 拖到窗口可一次打开，按住 Shift 松开鼠标只打开第一个。Windows 还支持从资源管理器的 ZIP 压缩文件夹拖出 PDF。此类临时副本合计上限为 256 MiB，正常退出时清理，不加入最近文件或启动恢复列表。
- **从上次的位置继续**　每个标签分别记住阅读位置和缩放比例。重新启动时先显示上次正在读的文档，其余标签切换时再加载。
- **改名后续读**　开启最近文件和阅读进度记录后，打开改名或移动后的 PDF，阅读器会按内容找回进度。旧版记录需要先在原路径打开一次。内容完全相同的副本共享记录。
- **摘录文字与图片**　可以跨页选择文字，直接在文档中查找选中的内容。文档允许复制时，还能单独复制可提取的嵌入图片。
- **智能复制**　选中文字，右键选择「智能复制」或按 `Ctrl+Shift+C`（macOS 用 `Cmd+Shift+C`），在本地整理中文断行、多余空格和英文跨行断词。Lite 和 Pro 都可用。要保留原始排版，仍用「复制」或 `Ctrl+C`。
- **跟进文件变化**　其他程序重新生成 PDF 后，阅读器会自动刷新，尽量保留原来的阅读位置和缩放比例。
- **独立渲染**　主进程负责窗口和标签，所有标签共用一个按需启动的 PDF 渲染进程。渲染进程意外退出时，主窗口会保留标签并尝试恢复当前页面。Windows 版还会在阅读停顿时回收部分文档缓存，保留屏幕上已绘制的页面。

## 使用 Pro

- **AI 实例**　每个实例可单独填写名称、接口地址、密钥和默认模型。点击模型框可查询、筛选和刷新可用模型，也可手动填写。支持先测试连接再保存。
- **选择模型**　对话和翻译分别记住选择。例如，使用 OpenAI 的 GPT 对话，使用 DeepSeek 翻译。点击右栏顶部的下拉框就能切换实例或改用该实例的其他模型。
- **问 AI**　点击工具栏的星形按钮，或选中文字后右键选择「问 AI」。点击闪电图标可填入解释、总结、改写等指令。回答支持流式显示、Markdown、停止和重试。可在「设置 → AI」添加自定义指令，或开启按文档保存对话记录。
- **全文提问**　在 AI 对话里选「全文」，页码留空或填 `1, 3-5`。发送后先在本地检索，最多附上 6 段原文。点击回答下方的页码即可跳转并高亮原文。详见[全文提问](docs/pro.md#全文提问)。
- **[文档总结](docs/pro.md#文档总结)**　从 AI 面板选择本页、章节或全文。先在本机预览范围，确认后按章节整理要点、数据和结论。点击引用可跳回原文核对。
- **翻译**　粘贴原文、提取本页或右键翻译选区。在「设置 → 翻译」可切换 AI 和 DeepL，按需开启「选中自动填入」和「自动翻译」。
- **[全文翻译](docs/pro.md#全文翻译)**　选择页码、目录章节或整本书，先在本机预览发送量，确认后分段翻译。可填写术语表、暂停和重试。开启本地译文缓存后可跨次续译。
- **[双语对照](docs/pro.md#双语对照)**　主阅读区可左右分栏，原文和译文同步滚动、缩放，划词时在另一栏高亮对应词或段落。也可逐段上下对照或只看译文。翻页跟译和预译下一页默认关闭。
- **[阅读统计](docs/pro.md#阅读统计)**　在首页或设置打开，按日期和文档查看阅读时长、已读页数和进度。记录默认关闭，开启后仅保存在本机。
- **自定义书签**　按 `Ctrl+Shift+B` 打开书签面板。可为当前页添加书签、命名、跳转或删除，原 PDF 保持不变。
- **任务完成通知**　在「设置 → 隐私」中开启后，OCR 或全文翻译完成时会显示系统通知。通知不含文件名或正文。文档仍打开时，点击通知可查看结果。此选项默认关闭。
- **本地 OCR**　在「设置 → 文字识别」选择并下载 PP-OCRv6 模型。下载后可离线识别、校对和复制扫描页文字，在查找栏启用 OCR 搜索扫描件，或把文字放入翻译。Lite 不包含 OCR。
- **扫描页选词与框选识别**　在「文字识别」中点「识别本页」，即可在扫描页上拖选文字或双击选词。也可点「框选识别」单独提取一块区域。还支持搜索图文混排页及[按需缓存整页识别结果](docs/pro.md#本地文字识别)。
- **代理**　在「设置 → 代理」选择跟随系统、直连或手动填写 HTTP 代理。保存后对新的 AI、翻译和 OCR 下载请求生效。
- **右栏**　书签、AI 对话、翻译、文字识别、搜索和文档属性按首次使用顺序出现。点击右上角的 × 关闭当前工具标签。切换文档时各自保留对话、译文和草稿。已发出的请求可在后台完成，切回原文档即可查看结果。

[服务地址、密钥和数据范围](docs/pro.md)

## 本地阅读与隐私

PDF Reader 以只读方式打开本地文件，全文搜索在本机完成。最近文件和阅读进度保存在本机，可在「隐私」中清除或关闭记录。文档密码不会保存。主动选择网页搜索时，所选文字会发送给选定的搜索引擎。Pro 在提问或翻译时向所选服务发送文本。自动翻译默认关闭，开启后会自动发送变更的原文，可能计费。查询模型列表不会发送文档或对话。「测试连接」仅发送固定短句，可能消耗少量额度。

### 数据位置

Lite 和 Pro 均可在「设置 → 常规 → 数据位置」切换存储位置。Windows 默认使用 AppData。更改后重启生效。

| 版本 | AppData | 便携模式（相对程序目录） |
| --- | --- | --- |
| Lite | `%APPDATA%\org.hunlongyu.leafreader\storage.json` | `Data\Lite\storage.json` |
| Pro | `%APPDATA%\org.hunlongyu.leafreader.pro\storage.json` | `Data\Pro\storage.json` |

目标位置没有配置文件时，阅读器会复制切换时的设置、最近文件、阅读进度和自定义书签。Pro 还会复制快捷指令和已保存的对话记录。已有配置直接沿用。两份数据独立保存，之后不会相互同步。便携模式请使用可写目录，移动程序时保留整个 `Data` 文件夹，包括 `portable.flag`。API 密钥仍由原设备的系统凭据管理器保存。

## 下载

<!-- pdf-reader:downloads -->
**按操作系统下载**

| 系统 | Lite | Pro |
| :--- | :--- | :--- |
| Windows | [![Windows 安装版 Lite x64](https://img.shields.io/badge/Lite%20Setup-x64-2d7d9a.svg?logo=windows)](https://github.com/Hunlongyu/PDF-Reader/releases/download/v0.7.3/PDF-Reader-0.7.3-setup.exe)&#8203;<br>[![Windows 便携版 Lite x64](https://img.shields.io/badge/Lite%20Portable-x64-67b7d1.svg?logo=windows)](https://github.com/Hunlongyu/PDF-Reader/releases/download/v0.7.3/PDF-Reader-0.7.3-windows-x86_64.zip)&#8203;<br>[![Windows 安装版 Lite ARM64](https://img.shields.io/badge/Lite%20Setup-ARM64-2d7d9a.svg?logo=windows)](https://github.com/Hunlongyu/PDF-Reader/releases/download/v0.7.3/PDF-Reader-0.7.3-windows-arm64-setup.exe)&#8203;<br>[![Windows 便携版 Lite ARM64](https://img.shields.io/badge/Lite%20Portable-ARM64-67b7d1.svg?logo=windows)](https://github.com/Hunlongyu/PDF-Reader/releases/download/v0.7.3/PDF-Reader-0.7.3-windows-arm64.zip) | [![Windows 安装版 Pro x64](https://img.shields.io/badge/Pro%20Setup-x64-2d7d9a.svg?logo=windows)](https://github.com/Hunlongyu/PDF-Reader/releases/download/v0.7.3/PDF-Reader-Pro-0.7.3-setup.exe)&#8203;<br>[![Windows 便携版 Pro x64](https://img.shields.io/badge/Pro%20Portable-x64-67b7d1.svg?logo=windows)](https://github.com/Hunlongyu/PDF-Reader/releases/download/v0.7.3/PDF-Reader-Pro-0.7.3-windows-x86_64.zip)&#8203;<br>[![Windows 安装版 Pro ARM64](https://img.shields.io/badge/Pro%20Setup-ARM64-2d7d9a.svg?logo=windows)](https://github.com/Hunlongyu/PDF-Reader/releases/download/v0.7.3/PDF-Reader-Pro-0.7.3-windows-arm64-setup.exe)&#8203;<br>[![Windows 便携版 Pro ARM64](https://img.shields.io/badge/Pro%20Portable-ARM64-67b7d1.svg?logo=windows)](https://github.com/Hunlongyu/PDF-Reader/releases/download/v0.7.3/PDF-Reader-Pro-0.7.3-windows-arm64.zip) |
| macOS | [![macOS 14+ 安装版 Lite Apple Silicon](https://img.shields.io/badge/Lite%20DMG-Apple%20Silicon-111111.svg?logo=apple)](https://github.com/Hunlongyu/PDF-Reader/releases/download/v0.7.3/PDF-Reader-0.7.3-macos-arm64.dmg)&#8203;<br>[![macOS 14+ 便携版 Lite Apple Silicon](https://img.shields.io/badge/Lite%20ZIP-Apple%20Silicon-111111.svg?logo=apple)](https://github.com/Hunlongyu/PDF-Reader/releases/download/v0.7.3/PDF-Reader-0.7.3-macos-arm64.zip)&#8203;<br>[![macOS 14+ 安装版 Lite Intel x64](https://img.shields.io/badge/Lite%20DMG-Intel%20x64-00a9e0.svg?logo=apple)](https://github.com/Hunlongyu/PDF-Reader/releases/download/v0.7.3/PDF-Reader-0.7.3-macos-x86_64.dmg)&#8203;<br>[![macOS 14+ 便携版 Lite Intel x64](https://img.shields.io/badge/Lite%20ZIP-Intel%20x64-00a9e0.svg?logo=apple)](https://github.com/Hunlongyu/PDF-Reader/releases/download/v0.7.3/PDF-Reader-0.7.3-macos-x86_64.zip) | [![macOS 14+ 安装版 Pro Apple Silicon](https://img.shields.io/badge/Pro%20DMG-Apple%20Silicon-111111.svg?logo=apple)](https://github.com/Hunlongyu/PDF-Reader/releases/download/v0.7.3/PDF-Reader-Pro-0.7.3-macos-arm64.dmg)&#8203;<br>[![macOS 14+ 便携版 Pro Apple Silicon](https://img.shields.io/badge/Pro%20ZIP-Apple%20Silicon-111111.svg?logo=apple)](https://github.com/Hunlongyu/PDF-Reader/releases/download/v0.7.3/PDF-Reader-Pro-0.7.3-macos-arm64.zip)&#8203;<br>[![macOS 14+ 安装版 Pro Intel x64](https://img.shields.io/badge/Pro%20DMG-Intel%20x64-00a9e0.svg?logo=apple)](https://github.com/Hunlongyu/PDF-Reader/releases/download/v0.7.3/PDF-Reader-Pro-0.7.3-macos-x86_64.dmg)&#8203;<br>[![macOS 14+ 便携版 Pro Intel x64](https://img.shields.io/badge/Pro%20ZIP-Intel%20x64-00a9e0.svg?logo=apple)](https://github.com/Hunlongyu/PDF-Reader/releases/download/v0.7.3/PDF-Reader-Pro-0.7.3-macos-x86_64.zip) |
| Linux | [![Linux 便携版 Lite x64](https://img.shields.io/badge/Lite%20AppImage-x64-f84e29.svg?logo=linux)](https://github.com/Hunlongyu/PDF-Reader/releases/download/v0.7.3/PDF-Reader-0.7.3-linux-x86_64.AppImage)&#8203;<br>[![Ubuntu / Debian 安装版 Lite x64](https://img.shields.io/badge/Lite%20DebPackage-x64-ff9966.svg?logo=debian)](https://github.com/Hunlongyu/PDF-Reader/releases/download/v0.7.3/PDF-Reader-0.7.3-linux-amd64.deb)&#8203;<br>[![Fedora 安装版 Lite x64](https://img.shields.io/badge/Lite%20RpmPackage-x64-f1b42f.svg?logo=redhat)](https://github.com/Hunlongyu/PDF-Reader/releases/download/v0.7.3/PDF-Reader-0.7.3-linux-x86_64.rpm)&#8203;<br>[![Linux 便携版 Lite ARM64](https://img.shields.io/badge/Lite%20AppImage-ARM64-f84e29.svg?logo=linux)](https://github.com/Hunlongyu/PDF-Reader/releases/download/v0.7.3/PDF-Reader-0.7.3-linux-aarch64.AppImage)&#8203;<br>[![Ubuntu / Debian 安装版 Lite ARM64](https://img.shields.io/badge/Lite%20DebPackage-ARM64-ff9966.svg?logo=debian)](https://github.com/Hunlongyu/PDF-Reader/releases/download/v0.7.3/PDF-Reader-0.7.3-linux-arm64.deb)&#8203;<br>[![Fedora 安装版 Lite ARM64](https://img.shields.io/badge/Lite%20RpmPackage-ARM64-f1b42f.svg?logo=redhat)](https://github.com/Hunlongyu/PDF-Reader/releases/download/v0.7.3/PDF-Reader-0.7.3-linux-aarch64.rpm) | [![Linux 便携版 Pro x64](https://img.shields.io/badge/Pro%20AppImage-x64-f84e29.svg?logo=linux)](https://github.com/Hunlongyu/PDF-Reader/releases/download/v0.7.3/PDF-Reader-Pro-0.7.3-linux-x86_64.AppImage)&#8203;<br>[![Ubuntu / Debian 安装版 Pro x64](https://img.shields.io/badge/Pro%20DebPackage-x64-ff9966.svg?logo=debian)](https://github.com/Hunlongyu/PDF-Reader/releases/download/v0.7.3/PDF-Reader-Pro-0.7.3-linux-amd64.deb)&#8203;<br>[![Fedora 安装版 Pro x64](https://img.shields.io/badge/Pro%20RpmPackage-x64-f1b42f.svg?logo=redhat)](https://github.com/Hunlongyu/PDF-Reader/releases/download/v0.7.3/PDF-Reader-Pro-0.7.3-linux-x86_64.rpm)&#8203;<br>[![Linux 便携版 Pro ARM64](https://img.shields.io/badge/Pro%20AppImage-ARM64-f84e29.svg?logo=linux)](https://github.com/Hunlongyu/PDF-Reader/releases/download/v0.7.3/PDF-Reader-Pro-0.7.3-linux-aarch64.AppImage)&#8203;<br>[![Ubuntu / Debian 安装版 Pro ARM64](https://img.shields.io/badge/Pro%20DebPackage-ARM64-ff9966.svg?logo=debian)](https://github.com/Hunlongyu/PDF-Reader/releases/download/v0.7.3/PDF-Reader-Pro-0.7.3-linux-arm64.deb)&#8203;<br>[![Fedora 安装版 Pro ARM64](https://img.shields.io/badge/Pro%20RpmPackage-ARM64-f1b42f.svg?logo=redhat)](https://github.com/Hunlongyu/PDF-Reader/releases/download/v0.7.3/PDF-Reader-Pro-0.7.3-linux-aarch64.rpm) |

<!-- /pdf-reader:downloads -->

### Windows

Intel 和 AMD 处理器选 **x64**，骁龙等 Arm 处理器选 **ARM64**。安装版可设为系统默认 PDF 阅读器。便携版请完整解压到可写目录，保留随附的文件夹。Lite 运行 `pdf-reader.exe`，Pro 运行 `pdf-reader-pro.exe`。

**x64 和 ARM64** 正式版可在「设置 → 关于」检查更新或开启自动更新。Lite 和 Pro 分别获取同一版别的更新。开启后每天检查一次，验证签名并校验下载包。安装版会在安装前请求确认，便携版自动下载的更新会在正常退出时安装。切换数据位置不会改变更新方式。有匹配的差分补丁时优先下载补丁，校验失败时回退到完整 ZIP。安装版若因阅读器自身占用文件而无法替换，安全回滚后会在退出时再试一次。没有更新入口的旧版 ARM64 需要先手动升级一次。

### macOS 14 及以上

在「关于本机」查看芯片。M 系列选 **Apple Silicon**，Intel 处理器选 **Intel x64**。[查看 Mac 版运行截图](assets/screenshots/macos.png)

打开 DMG，将 `PDF Reader.app`（Lite）或 `PDF Reader Pro.app`（Pro）拖到「应用程序」。要直接运行，下载同架构的 ZIP 并解压。更新时先退出应用，再用新版替换旧版。

当前 Mac 包采用本地签名，尚未使用 Apple 开发者 ID 签名和公证。首次打开时系统可能阻止运行。请参阅 [Apple 的应用安全说明](https://support.apple.com/zh-cn/102445)。

### Linux

需要 GTK 4.14 及以上和 glibc 2.39 及以上。运行 `uname -m`，输出 `x86_64` 选 **x64**，输出 `aarch64` 选 **ARM64**。[查看 Linux 版运行截图](assets/screenshots/linux.png)

| 使用场景 | 下载格式 | 使用方法 |
| --- | --- | --- |
| 免安装运行 | AppImage | 在文件属性中允许作为程序执行，双击打开 |
| Ubuntu 24.04、Debian 13 | DEB | 用软件安装器打开，安装后可设为 PDF 默认应用 |
| Fedora 44 | RPM | 用软件安装器打开，安装后可设为 PDF 默认应用 |

如果系统没有 FUSE，可在下载目录运行 `./文件名.AppImage --appimage-extract-and-run`，把文件名换成实际下载的名称。更新时从发布页下载相同架构的新版。

使用 AppImage 打印时，请先安装提供 `/usr/bin/lp` 的 CUPS 客户端并设置默认打印机。DEB 和 RPM 会自动安装所需的客户端。

Pro 的联网功能需要 OpenSSL 3 和系统根证书。保存 API 密钥还需要 `secret-tool` 和可用的 Secret Service。

[构建与发布](docs/release.md) · [反馈问题](https://github.com/Hunlongyu/PDF-Reader/issues/new) · [查看已有反馈](https://github.com/Hunlongyu/PDF-Reader/issues)
