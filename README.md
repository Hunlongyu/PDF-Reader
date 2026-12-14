<p align="center">
  <img src="assets/pdf-reader.png" width="76" alt="">
</p>

<h1 align="center">PDF Reader</h1>

<p align="center">轻量的 PDF 阅读器，支持 Windows、macOS 和 Linux。可同时查阅多份文档、全文搜索和断点续读。</p>

<p align="center">
  <img src="assets/badges.svg" width="632" alt="Windows · macOS 14+ · Linux · x64 与 ARM64 · v0.4.5 · 简体中文与 English">
</p>

<p align="center">
  <a href="#下载"><strong>下载安装包或便携版</strong></a>
  &nbsp; · &nbsp;
  <a href="https://github.com/Hunlongyu/PDF-Reader/releases/tag/v0.4.5">v0.4.5 更新说明与校验值</a>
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

## 下载

<!-- pdf-reader:downloads -->
**按操作系统下载**

| 系统 | 下载 |
| :--- | :--- |
| Windows | [![Windows 安装版 x64](https://img.shields.io/badge/Setup-x64-2d7d9a.svg?logo=windows)](https://github.com/Hunlongyu/PDF-Reader/releases/download/v0.4.5/PDF-Reader-0.4.5-setup.exe)&#8203;<br>[![Windows 便携版 x64](https://img.shields.io/badge/Portable-x64-67b7d1.svg?logo=windows)](https://github.com/Hunlongyu/PDF-Reader/releases/download/v0.4.5/PDF-Reader-0.4.5-windows-x86_64.zip)&#8203;<br>[![Windows 安装版 ARM64](https://img.shields.io/badge/Setup-ARM64-2d7d9a.svg?logo=windows)](https://github.com/Hunlongyu/PDF-Reader/releases/download/v0.4.5/PDF-Reader-0.4.5-windows-arm64-setup.exe)&#8203;<br>[![Windows 便携版 ARM64](https://img.shields.io/badge/Portable-ARM64-67b7d1.svg?logo=windows)](https://github.com/Hunlongyu/PDF-Reader/releases/download/v0.4.5/PDF-Reader-0.4.5-windows-arm64.zip) |
| macOS | [![macOS 14+ 安装版 Apple Silicon](https://img.shields.io/badge/DMG-Apple%20Silicon-111111.svg?logo=apple)](https://github.com/Hunlongyu/PDF-Reader/releases/download/v0.4.5/PDF-Reader-0.4.5-macos-arm64.dmg)&#8203;<br>[![macOS 14+ 便携版 Apple Silicon](https://img.shields.io/badge/ZIP-Apple%20Silicon-111111.svg?logo=apple)](https://github.com/Hunlongyu/PDF-Reader/releases/download/v0.4.5/PDF-Reader-0.4.5-macos-arm64.zip)&#8203;<br>[![macOS 14+ 安装版 Intel x64](https://img.shields.io/badge/DMG-Intel%20x64-00a9e0.svg?logo=apple)](https://github.com/Hunlongyu/PDF-Reader/releases/download/v0.4.5/PDF-Reader-0.4.5-macos-x86_64.dmg)&#8203;<br>[![macOS 14+ 便携版 Intel x64](https://img.shields.io/badge/ZIP-Intel%20x64-00a9e0.svg?logo=apple)](https://github.com/Hunlongyu/PDF-Reader/releases/download/v0.4.5/PDF-Reader-0.4.5-macos-x86_64.zip) |
| Linux | [![Linux 便携版 x64](https://img.shields.io/badge/AppImage-x64-f84e29.svg?logo=linux)](https://github.com/Hunlongyu/PDF-Reader/releases/download/v0.4.5/PDF-Reader-0.4.5-linux-x86_64.AppImage)&#8203;<br>[![Ubuntu / Debian 安装版 x64](https://img.shields.io/badge/DebPackage-x64-ff9966.svg?logo=debian)](https://github.com/Hunlongyu/PDF-Reader/releases/download/v0.4.5/PDF-Reader-0.4.5-linux-amd64.deb)&#8203;<br>[![Fedora 安装版 x64](https://img.shields.io/badge/RpmPackage-x64-f1b42f.svg?logo=redhat)](https://github.com/Hunlongyu/PDF-Reader/releases/download/v0.4.5/PDF-Reader-0.4.5-linux-x86_64.rpm)&#8203;<br>[![Linux 便携版 ARM64](https://img.shields.io/badge/AppImage-ARM64-f84e29.svg?logo=linux)](https://github.com/Hunlongyu/PDF-Reader/releases/download/v0.4.5/PDF-Reader-0.4.5-linux-aarch64.AppImage)&#8203;<br>[![Ubuntu / Debian 安装版 ARM64](https://img.shields.io/badge/DebPackage-ARM64-ff9966.svg?logo=debian)](https://github.com/Hunlongyu/PDF-Reader/releases/download/v0.4.5/PDF-Reader-0.4.5-linux-arm64.deb)&#8203;<br>[![Fedora 安装版 ARM64](https://img.shields.io/badge/RpmPackage-ARM64-f1b42f.svg?logo=redhat)](https://github.com/Hunlongyu/PDF-Reader/releases/download/v0.4.5/PDF-Reader-0.4.5-linux-aarch64.rpm) |

<!-- /pdf-reader:downloads -->

### Windows

Intel 和 AMD 处理器选 **x64**，骁龙等 Arm 处理器选 **ARM64**。安装版可设为系统默认 PDF 阅读器。便携版请完整解压到可写目录，保留 `nsh` 和 `licenses` 文件夹，运行 `pdf-reader.exe`。

**x64** 可在「设置 → 关于」开启自动更新。阅读器每天检查一次，验证签名并校验下载包。安装版会在安装前请求确认，便携版自动下载的更新会在正常退出时安装。**ARM64** 请从发布页手动下载对应架构的新版。

### macOS 14 及以上

在「关于本机」查看芯片。M 系列选 **Apple Silicon**，Intel 处理器选 **Intel x64**。[查看 Mac 版运行截图](assets/screenshots/macos.png)

打开 DMG，将 `PDF Reader.app` 拖到「应用程序」。要直接运行，下载同架构的 ZIP 并解压。更新时先退出应用，再用新版替换旧版。

当前 Mac 包采用本地签名，尚未使用 Apple 开发者 ID 签名和公证。首次打开时系统可能阻止运行。请核对发布页列出的 SHA-256，并参阅 [Apple 的应用安全说明](https://support.apple.com/zh-cn/102445)。

### Linux

需要 GTK 4.14 及以上和 glibc 2.39 及以上。运行 `uname -m`，输出 `x86_64` 选 **x64**，输出 `aarch64` 选 **ARM64**。[查看 Linux 版运行截图](assets/screenshots/linux.png)

| 使用场景 | 下载格式 | 使用方法 |
| --- | --- | --- |
| 免安装运行 | AppImage | 在文件属性中允许作为程序执行，双击打开 |
| Ubuntu 24.04、Debian 13 | DEB | 用软件安装器打开，安装后可设为 PDF 默认应用 |
| Fedora 44 | RPM | 用软件安装器打开，安装后可设为 PDF 默认应用 |

如果系统没有 FUSE，可在下载目录运行 `./文件名.AppImage --appimage-extract-and-run`，把文件名换成实际下载的名称。更新时从发布页下载相同架构的新版。

[构建与发布](docs/release.md) · [反馈问题](https://github.com/Hunlongyu/PDF-Reader/issues/new) · [查看已有反馈](https://github.com/Hunlongyu/PDF-Reader/issues)
