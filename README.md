<p align="center">
  <img src="assets/pdf-reader.png" width="76" alt="">
</p>

<h1 align="center">PDF Reader</h1>

<p align="center">轻量的 PDF 阅读器，支持 Windows、macOS 和 Linux。可同时查阅多份文档、全文搜索和断点续读。</p>

<p align="center">
  <img src="assets/badges.svg" width="632" alt="Windows x64 · macOS 14+ · Linux x64 · v0.4.4 · 简体中文与 English">
</p>

<p align="center">
  <a href="https://github.com/Hunlongyu/PDF-Reader/releases/download/v0.4.4/PDF-Reader-0.4.4-setup.exe"><strong>Windows 安装版</strong></a>
  &nbsp; · &nbsp;
  <a href="https://github.com/Hunlongyu/PDF-Reader/releases/download/v0.4.4/PDF-Reader-0.4.4-windows-x86_64.zip"><strong>Windows 便携版</strong></a>
  &nbsp; · &nbsp;
  <a href="https://github.com/Hunlongyu/PDF-Reader/releases/download/v0.4.4/PDF-Reader-0.4.4-macos-universal.zip"><strong>macOS 通用版</strong></a>
  &nbsp; · &nbsp;
  <a href="https://github.com/Hunlongyu/PDF-Reader/actions/workflows/linux.yml"><strong>Linux 测试版</strong></a>
  &nbsp; · &nbsp;
  <a href="https://github.com/Hunlongyu/PDF-Reader/releases">版本记录</a>
</p>

## 按目录读长文

打开带书签的 PDF，左侧默认显示目录。输入标题中的几个字，就能找到折叠在多级目录里的章节。查完引用的章节，点一下后退就能回到原来的段落。

[![浅色主题下的《山川行记》，左侧目录列出五个章节，右侧显示封面。](assets/screenshots/outline.png)](assets/screenshots/outline.png)

## 在全文中定位关键词

搜索从当前页开始。比如在《自然地理读本》中查找「山谷」，左侧会按页码列出四处匹配的上下文。点击片段可以对照原文，也可以直接点击右侧滚动条上的标记跳转。

[![在《自然地理读本》中查找“山谷”，侧栏显示匹配片段，正文高亮当前结果。](assets/screenshots/search.png)](assets/screenshots/search.png)

查英文资料时，可以区分大小写或只匹配完整单词。纯图片扫描件需要先做文字识别，才能查找和复制文字。

## 按缩略图翻页

只记得一张图的样子，也能从缩略图找到那一页。放大图表、旋转横向页面，或让整页适合窗口大小，都不会改动原文件。界面可选浅色、深色或跟随系统。

[![深色主题下通过缩略图翻到《山川行记》第三页“山野入夜”。](assets/screenshots/thumbnails.png)](assets/screenshots/thumbnails.png)

## 同时查阅多份资料

- **从上次的位置继续**　每个标签分别记住阅读位置和缩放比例。重新启动时先显示上次正在读的文档，其余标签切换时再加载。
- **摘录文字与图片**　可以跨页选择文字，直接在文档中查找选中的内容。文档允许复制时，还能单独复制可提取的嵌入图片。
- **跟进文件变化**　其他程序重新生成 PDF 后，阅读器会自动刷新，尽量保留原来的阅读位置和缩放比例。
- **独立渲染**　负责显示 PDF 的进程意外退出时，主窗口会保留打开的标签，并尝试恢复当前页面。

## 本地阅读与隐私

PDF Reader 以只读方式打开本地文件，全文搜索在本机完成。最近文件和阅读进度保存在本机，可在「隐私」中清除或关闭记录。文档密码不会保存。主动选择网页搜索时，所选文字会发送给选定的搜索引擎。

## 安装与更新

### Windows x64

在「设置 → 关于」中可以检查更新或开启自动更新。开启后，阅读器每天在后台检查一次，验证更新清单的签名，发现新版就下载并校验更新包。

- **便携版**　完整解压到独立的可写文件夹，保留 `nsh` 和 `licenses` 目录，运行 `pdf-reader.exe`。自动下载的更新会在正常退出时安装，下次打开就是新版。也可以立即安装并重启。手动下载的更新仍需确认安装。
- **安装版**　可以在 Windows 设置中设为默认 PDF 阅读器。所有更新都在你确认后安装。

### macOS 14 及以上

Apple 芯片和 Intel Mac 共用一个下载包。[查看 Mac 版运行截图](assets/screenshots/macos.png)

解压后将 `PDF Reader.app` 拖到「应用程序」。在「设置 → 关于」中可以打开版本下载页，退出应用后手动替换旧版。

当前 Mac 包采用本地签名，尚未使用 Apple 开发者 ID 签名和公证。首次打开时系统可能阻止运行。请核对发布页列出的 SHA-256，并参阅 [Apple 的应用安全说明](https://support.apple.com/zh-cn/102445)。

### Linux x86_64

需要 GTK 4.14 及以上和 glibc 2.39 及以上。[查看 Linux 版阅读和查找界面](assets/screenshots/linux.png)

登录 GitHub，打开 [Linux 构建页面](https://github.com/Hunlongyu/PDF-Reader/actions/workflows/linux.yml)，选择最近一次成功的构建，在 Artifacts 中下载 `linux-x86_64`。解压后按需选择其中一个包。

| 发行版 | 选择哪个包 | 打开方式 |
| --- | --- | --- |
| Ubuntu 24.04、Debian 13 | `.deb` | 用软件安装器打开，安装后可设为 PDF 默认应用 |
| Fedora 44 | `.rpm` | 用软件安装器打开，安装后可设为 PDF 默认应用 |
| 其他满足上述依赖的发行版 | `.tar.gz` | 完整解压，在解压目录运行 `./pdf-reader`，保留旁边的 `libpdfium.so` |

[构建与发布](docs/release.md) · [反馈问题](https://github.com/Hunlongyu/PDF-Reader/issues/new) · [查看已有反馈](https://github.com/Hunlongyu/PDF-Reader/issues)
