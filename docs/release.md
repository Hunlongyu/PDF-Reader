# 构建与发布 PDF Reader

Windows 和 macOS 共用 `Cargo.toml` 中的版本号。正式标签采用 `v主版本.次版本.修订号`，例如 `v0.4.4`。推送分支或其他格式的标签不会启动 macOS 打包。

## 发布前验证

1. 更新 `Cargo.toml`、`Cargo.lock`、README 的下载链接和版本徽章。运行 `cargo fmt --all --check`。
2. 在 Windows x64 上运行 `./scripts/build-official.ps1`。正式构建需要本地的 NSH 签名密钥、Visual Studio C++ 工具、Inno Setup 6 和 Python。脚本会生成测试文档、运行测试、构建安装版和便携版、验证更新签名并试装便携包。密钥始终留在 Windows 发布机。
3. 在 [macOS 工作流](https://github.com/Hunlongyu/PDF-Reader/actions/workflows/macos.yml) 选择要验证的分支并手动运行。两个 Mac 运行器分别构建并测试原生程序。打包任务将两份程序和 PDFium 合并为通用包，检查签名，再从解压后的应用打开测试 PDF，确认页面完成绘制。手动运行仅生成 Actions 构建产物。

## 正式发布

1. 在已验证的提交上创建与版本号匹配的新标签，使用 `git push origin vX.Y.Z` 推送该标签。GitHub Actions 会重新构建通用包。版本不一致时工作流会停止。
2. 工作流将 ZIP 上传到同名 GitHub Release。若该版本尚不存在，会创建草稿。已有同名资产不会被覆盖。这样 Windows 客户端在签名清单准备好之前仍能检查上一版更新。
3. 在同一个草稿中上传 Windows 发布机 `dist/X.Y.Z/` 下的安装程序、Windows ZIP、`latest.json` 和 `latest.json.sig`。核对这四项及 Mac ZIP，附上版本说明和校验值，再将草稿公开为 Latest。
4. 检查公开下载链接与 SHA-256，并确认 `releases/latest/download/latest.json` 指向本次 Windows 便携包。

## 在 Mac 本地构建

需要 macOS 14 或更新版本、Xcode 命令行工具、Rust 和 Python 3。在仓库根目录执行下列命令。

```sh
export MACOSX_DEPLOYMENT_TARGET=14.0
rustup target add aarch64-apple-darwin x86_64-apple-darwin
python3 scripts/prepare-pdfium-macos.py
cargo build --locked --release --target aarch64-apple-darwin --bin pdf-reader
cargo build --locked --release --target x86_64-apple-darwin --bin pdf-reader
bash scripts/package-macos.sh
```

输出为 `dist/X.Y.Z/PDF-Reader-X.Y.Z-macos-universal.zip`。脚本校验两份 PDFium 的 SHA-256 和许可证，使用 ad hoc 签名，未配置 Apple Developer ID 和公证。Mac 用户从版本页手动下载更新。
