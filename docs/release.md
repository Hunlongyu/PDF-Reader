# 构建与发布 PDF Reader

Windows、macOS 和 Linux 共用 `Cargo.toml` 的版本号。三套 GitHub Actions 工作流分别构建，在同一个 Release 草稿中汇合。换电脑后只需有仓库发布权限，无需将 Windows 更新签名私钥复制到新电脑。

## 发布前验证

1. 更新 `Cargo.toml`、`Cargo.lock`、README 下载链接和版本徽章。运行 `cargo fmt --all --check`，将改动合入 `main`。
2. 在 [Windows 工作流](https://github.com/Hunlongyu/PDF-Reader/actions/workflows/windows.yml) 选择 `main`，点击 Run workflow。x64 与 ARM64 分别在原生环境测试并生成安装版和便携版。x64 签名后调用客户端更新程序验证并试装，ARM64 检查安装目录和便携包内的程序及 PDFium 架构，并打开测试 PDF。
3. 在 [macOS 工作流](https://github.com/Hunlongyu/PDF-Reader/actions/workflows/macos.yml) 验证同一提交。在 Apple 芯片和 Intel Mac 上分别运行原生测试，从解压的 ZIP 和挂载的 DMG 分别打开 PDF。
4. 在 [Linux 工作流](https://github.com/Hunlongyu/PDF-Reader/actions/workflows/linux.yml) 验证同一提交。两个架构都在 Ubuntu 24.04 上运行测试，检查三种包的首屏渲染、滚轮缩放和窗口复用。AppImage 在无 FUSE 模式下启动，DEB 和 RPM 还会分别在 Debian 13 和 Fedora 44 容器中安装并打开两份 PDF。手动运行后，可从 `linux-ui-x86_64` 和 `linux-ui-aarch64` 下载中文样稿的阅读和查找截图。

手动运行只生成 Actions 构建产物，不改动 GitHub Release。

## 正式发布

1. 在 `main` 上已验证的提交创建与版本号相符的新标签，使用 `git push origin vX.Y.Z` 推送标签。Windows 仅对已合入 `main` 的提交签名。
2. 三个平台串行补充同名草稿，每次根据实际上传成功的附件刷新下载表，保留标记之外的版本说明。工作流不会覆盖同名文件。公开前检查下表的 14 个包，以及 `latest.json` 和 `latest.json.sig` 两个更新文件。

   | 系统 | 架构 | 每个架构的格式 | 包数 |
   | --- | --- | --- | --- |
   | Windows | x64、ARM64 | EXE、ZIP | 4 |
   | macOS | Apple Silicon、Intel x64 | DMG、ZIP | 4 |
   | Linux | x64、ARM64 | AppImage、DEB、RPM | 6 |

3. 补充版本说明，核对 README 与草稿中的下载表。逐个校验附件的 SHA-256，发布说明中省略校验值列表。将草稿公开为 Latest，检查下载链接，确认 `releases/latest/download/latest.json` 指向本次 Windows x64 便携包。Windows ARM64、Mac 和 Linux 用户从发布页手动更新。

## Windows 更新签名

[仓库 Actions Secrets](https://github.com/Hunlongyu/PDF-Reader/settings/secrets/actions) 中的 `NSH_SIGNING_KEY` 保存 NSH 使用的 Base64 编码 Ed25519 种子，仅在 Windows 签名步骤中传给编译好的签名工具。公钥固定在 `scripts/build-official.ps1`，供客户端验证。该签名用于更新清单，与 Windows 安装程序的 Authenticode 签名及 Apple 签名无关。

保留独立的离线私钥备份。GitHub 不提供私钥回读。需要恢复时，在可信电脑上将原始密钥文件通过标准输入传给 `gh secret set NSH_SIGNING_KEY --repo Hunlongyu/PDF-Reader`。不要将密钥写入普通 Variables、日志或版本库。旧版客户端信任原公钥，不能直接改用新密钥。

如需本地构建，在具备 Visual Studio C++ 工具、Inno Setup 6 和 Python 依赖的 Windows x64 上运行 `./scripts/build-official.ps1 -SigningKeyFile <仓库外的密钥文件>`。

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
