# 构建与发布 PDF Reader

Windows、macOS 和 Linux 共用 `Cargo.toml` 的版本号。三套 GitHub Actions 工作流分别构建，在同一个 Release 草稿中汇合。换电脑后只需有仓库发布权限，无需将 Windows 更新签名私钥复制到新电脑。

## 本地构建 Lite 和 Pro

默认构建为 Lite，保留已有的 PDF Reader 名称、应用 ID、配置和更新通道。Pro 的 Cargo 功能为 `pro`，独立使用 `PDF Reader Pro` 和 `org.hunlongyu.leafreader.pro`。两个版本可以同时运行。两版共享阅读和搜索功能。Pro 独立编译 [AI 对话、翻译与 OCR](pro.md)。Windows x64 与 ARM64 正式版按版别、架构分别使用独立的签名更新清单。

| 版本 | Cargo 编译和测试 | 原生构建目录 |
| --- | --- | --- |
| Lite | `cargo build --locked --release --no-default-features` | `target/release/` |
| Pro | `cargo build --locked --profile release-pro --no-default-features --features pro` | `target/release-pro/` |

将命令中的 `build` 换成 `test` 可按同一配置运行测试。指定 `--target` 时，构建目录位于对应目标三元组下。两次构建的 Cargo 目标均为 `pdf-reader`，打包时 Pro 程序改名为 `pdf-reader-pro`。直接使用 Cargo 只编译程序，打包脚本负责加入 PDFium 和许可文件。

在 Windows 上分别执行以下命令生成本地 x64 安装程序与便携包。需要 Visual Studio C++ 工具、Inno Setup 6，以及用于生成测试样本的 Python、pypdfium2、ReportLab 和 Pillow。

```powershell
./scripts/build.ps1 -Edition Lite -Test -Versioned -Zip -Installer
./scripts/build.ps1 -Edition Pro  -Test -Versioned -Zip -Installer
```

两版均输出至 `dist/X.Y.Z/`，Pro 使用独立的 `PDF-Reader-Pro` 前缀。以上命令生成的本地包没有配置更新源。Windows x64 默认 Debug 程序可在「设置 → 关于」手动检查并验证官方清单，发现新版本后可前往发布页，程序不会自动下载或替换自身。独立的 `editions.yml` 工作流在拉取请求或手动触发时验证 Windows x64 两版依赖、测试、程序身份和体积，不上传安装包。

macOS 与 Linux 分别按下文准备 PDFium 和平台工具。执行 `bash scripts/package-macos.sh --pro` 或 `bash scripts/package-linux.sh --pro` 可构建并打包 Pro，输出到 `dist/X.Y.Z/pro/`。省略 `--pro` 时构建 Lite。Ubuntu 24.04 构建 Pro 还需要 `pkg-config` 和 `libssl-dev`。Pro AppImage 运行时使用宿主的 OpenSSL 3、根证书及 `/usr/bin/secret-tool`，需有可用的 Secret Service。

## 发布前验证

1. 更新 `Cargo.toml`、`Cargo.lock`、README 下载链接和版本徽章。运行 `cargo fmt --all --check`，将改动合入 `main`。
2. 在 [Windows 工作流](https://github.com/Hunlongyu/PDF-Reader/actions/workflows/windows.yml) 选择 `main`，点击 Run workflow。Lite 和 Pro 各有 x64 与 ARM64 两个任务。每个任务都在原生环境检查安装版和便携版的程序身份、架构、PDFium 和更新配置，并打开测试 PDF。四个任务各自签名后，使用客户端更新程序验证并试装对应的 ZIP。Pro 测试跳过需要在线下载或额外模型文件的三项 OCR 用例。
3. 在 [macOS 工作流](https://github.com/Hunlongyu/PDF-Reader/actions/workflows/macos.yml) 验证同一提交。在 Apple 芯片和 Intel Mac 上分别运行 Lite 和 Pro 原生测试，从解压的 ZIP 和挂载的 DMG 分别打开 PDF。
4. 在 [Linux 工作流](https://github.com/Hunlongyu/PDF-Reader/actions/workflows/linux.yml) 验证同一提交。两个架构都在 Ubuntu 24.04 上运行两版测试，检查三种包的首屏渲染、滚轮缩放和窗口复用。AppImage 在无 FUSE 模式下启动，DEB 和 RPM 还会分别在 Debian 13 和 Fedora 44 容器中安装并打开两份 PDF。手动运行后，可从 `linux-ui-架构` 和 `linux-ui-pro-架构` 下载中文样稿的阅读和查找截图。

手动运行只生成 Actions 构建产物，不改动 GitHub Release。

## 正式发布

1. 在 `main` 上已验证的提交创建与版本号相符的新标签，使用 `git push origin vX.Y.Z` 推送标签。Windows 仅对已合入 `main` 的提交签名。
2. 三个平台串行补充同名草稿，每次根据实际上传成功的附件刷新下载表，保留标记之外的版本说明。工作流不会覆盖同名文件。公开前检查下表的 28 个包，以及四个 Windows 更新清单和各自的签名，共 36 个必需附件。另有最多 4 个可选的差分补丁。

   | 系统 | 架构 | 每个架构的格式 | 包数 |
   | --- | --- | --- | --- |
   | Windows Lite | x64、ARM64 | EXE、ZIP | 4 |
   | Windows Pro | x64、ARM64 | EXE、ZIP | 4 |
   | macOS Lite 和 Pro | Apple Silicon、Intel x64 | 每版 DMG、ZIP | 8 |
   | Linux Lite 和 Pro | x64、ARM64 | 每版 AppImage、DEB、RPM | 12 |

3. 补充版本说明，核对 README 与草稿中的下载表。逐个校验附件的 SHA-256，发布说明中省略校验值列表。将草稿公开为 Latest，检查下载链接，确认 `releases/latest/download/` 下四组清单和签名均可访问。每份清单应指向本次标签下同一版别、同一架构的 ZIP。Mac 和 Linux 用户从发布页手动更新。

## Windows 更新签名

| Windows | 清单 | 签名 | 更新包 |
| --- | --- | --- | --- |
| Lite x64 | `latest.json` | `latest.json.sig` | `PDF-Reader-X.Y.Z-windows-x86_64.zip` |
| Pro x64 | `latest-pro.json` | `latest-pro.json.sig` | `PDF-Reader-Pro-X.Y.Z-windows-x86_64.zip` |
| Lite ARM64 | `latest-arm64.json` | `latest-arm64.json.sig` | `PDF-Reader-X.Y.Z-windows-arm64.zip` |
| Pro ARM64 | `latest-pro-arm64.json` | `latest-pro-arm64.json.sig` | `PDF-Reader-Pro-X.Y.Z-windows-arm64.zip` |

### 差分更新

Windows 工作流从上一份公开发布下载对应清单、签名与 ZIP，在签名前执行 `sign-update.exe <发布目录> --prepare-delta`。本地复现时将旧版三个文件放在发布目录的 `previous/` 中。工具验证旧清单和 ZIP，以 NSH 的规范化文件树生成 Zstd 补丁并试还原。只有补丁小于 ZIP 时才写入清单的 `deltas`。签名后不要修改清单。发布时核对每个补丁的文件名、长度、SHA-256 和清单中的 URL，并始终附上完整 ZIP。

客户端只尝试签名清单中与当前版本匹配的补丁。旧版参考数据只包含 `nsh/app.json` 列出的程序文件。下载或还原失败、基准不同、缺少补丁时改用完整 ZIP。用户取消时停止下载。还原内容经过结果哈希与包结构检查，再走原来的安装流程。旧版 ARM64 需要先手动安装一次带更新源的版本。

### 签名密钥

两版沿用[仓库 Actions Secrets](https://github.com/Hunlongyu/PDF-Reader/settings/secrets/actions) 中的 `NSH_SIGNING_KEY`，仅在各自的签名步骤中将 Base64 编码的 Ed25519 种子传给预先编译的签名工具。公钥固定在 `assets/windows-update.pub`，由正式构建脚本和 Debug 查询共用。客户端还会核对应用 ID、平台、版本、包哈希、目录及程序名。该签名用于更新清单，与 Windows 安装程序的 Authenticode 签名及 Apple 签名无关。

保留独立的离线私钥备份。GitHub 不提供私钥回读。需要恢复时，在可信电脑上将原始密钥文件通过标准输入传给 `gh secret set NSH_SIGNING_KEY --repo Hunlongyu/PDF-Reader`。不要将密钥写入普通 Variables、日志或版本库。旧版客户端信任原公钥，不能直接改用新密钥。

如需本地构建，在具备 Visual Studio C++ 工具、Inno Setup 6 和 Python 依赖的 Windows x64 上运行 `./scripts/build-official.ps1 -Edition Pro -SigningKeyFile <仓库外的密钥文件>`。构建 Lite 时将 `Pro` 改为 `Lite`。两版的签名文件和更新源必须与表中的文件名对应。

## 在 Mac 本地构建

需要 macOS 14 或更新版本、Xcode 命令行工具、Rust 和 Python 3。在仓库根目录执行下列命令。

```sh
export MACOSX_DEPLOYMENT_TARGET=14.0
python3 scripts/prepare-pdfium-macos.py
target=$(rustc -vV | sed -n 's/^host: //p')
cargo build --locked --release --target "$target" --bin pdf-reader
bash scripts/package-macos.sh
```

在对应架构的 Mac 上分别执行，输出为 `dist/X.Y.Z/` 中带 `macos-arm64` 或 `macos-x86_64` 的 DMG 和 ZIP。脚本校验原生 PDFium 的 SHA-256 和许可证，使用 ad hoc 签名，未配置 Apple Developer ID 和公证。

要获取正式版界面截图，可手动运行 [macOS preview](https://github.com/Hunlongyu/PDF-Reader/actions/workflows/macos-preview.yml)。它会下载并校验最新发布的对应架构 ZIP，打开生成的中文样稿，等待首屏绘制完成，仅截取阅读器窗口。截图保存在 `macos-ui` 构建产物中。

## 在 Linux 本地构建

使用 Ubuntu 24.04 x86_64 或 aarch64、Rust 和 Python 3。在仓库根目录执行下列命令。

```sh
sudo apt install libgtk-4-dev xvfb xauth dbus-x11 desktop-file-utils dpkg-dev rpm rpm2cpio cpio squashfs-tools curl fonts-noto-cjk xdotool imagemagick
python3 scripts/prepare-pdfium-linux.py
export TARGET="$(uname -m)-unknown-linux-gnu"
cargo test --locked --release --target "$TARGET" --bin pdf-reader
cargo build --locked --release --target "$TARGET" --bin pdf-reader
bash scripts/package-linux.sh
```

打包脚本将 `.deb`、`.rpm` 和 `.AppImage` 写入 `dist/X.Y.Z/`。程序从可执行文件所在目录加载已校验的 `libpdfium.so`。桌面测试使用独立的 Xvfb、D-Bus 会话和临时用户目录。Linux 通过版本页手动更新，构建过程无需 Windows 签名密钥。
