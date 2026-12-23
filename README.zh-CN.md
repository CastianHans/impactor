# Impactor 2.7.3 + local.4

[English](README.md) · [下载 Windows x64 版和补丁](https://github.com/CastianHans/impactor/releases/tag/2.7.3-local.4) · [查看代码改动](https://github.com/CastianHans/impactor/commit/033acab0f76f79f80731e108d8ab679cfc071e41) · [上游说明](.github/UPSTREAM.md)

这是基于 [claration/impactor v2.7.3](https://github.com/claration/impactor/tree/v2.7.3) 的非官方分支。保留原来的桌面界面，修复在 Windows 上安装 SideStore 时遇到的三个问题。补丁开发使用了 AI 辅助，未经上游审核或背书。

| 遇到的问题 | 处理方式 |
| --- | --- |
| 报 `ExpectedEndOfEventStream`，或 `get_headers` 间歇性连接失败 | 先检查苹果接口的 HTTP 状态，再解析返回值。复用 HTTPS 连接，取验证数据遇到短暂故障时重试一次。新注册通过验证后才替换原缓存。 |
| 手机已经收到验证码，电脑迟迟没有输入框 | 苹果确认推送后立即显示输入框，选择短信时才查询备用号码。关闭窗口会取消等待中的登录。 |
| 注册 App Group 时遇到苹果开发者接口错误 35 | 同一次安装中，主应用和扩展共用分组查询结果。冲突后只回查当前团队中完全匹配的标识。真正的冲突仍会报错。 |

> **远程验证版**使用 Anisette v3 远程服务，未包含可选的 Android 加载器。检测到本地验证库时会停止选择验证服务，不会自动切到联网验证。使用本地验证库的用户请继续用原有版本。[查看打包改动](https://github.com/CastianHans/impactor/commit/c9b1f31301041c07e88307d4ea1fb78a82ae6281)

## 在 Windows 上使用

1. 在 [发布页](https://github.com/CastianHans/impactor/releases/tag/2.7.3-local.4) 下载 `Impactor-2.7.3-local.4-remote-windows-x64.exe` 和 `SHA256SUMS.txt`。EXE 未做数字签名。用下面的命令核对文件哈希。哈希一致只能说明文件内容一致，不能证明发布者身份。
2. 从系统托盘退出 Impactor，保留旧程序，私下备份 `%APPDATA%\PlumeImpactor`。便携版沿用这个目录。USB 连接需要电脑已安装苹果设备驱动。
3. 打开新程序，确认标题里有 `+ local.4 (remote)`。会话过期时在程序内重新登录。不要公开账号文件、注册缓存、密码、验证码或配对文件。

```powershell
Get-FileHash .\Impactor-2.7.3-local.4-remote-windows-x64.exe -Algorithm SHA256
```

## 可选的旧注册缓存兼容模式

默认 v3 服务仍是 `mac-ani.jkcoxson.com`。**只下载或启动程序不会自动切到 SideStore 服务。** 本次成功安装用到了已有的注册缓存和下面的可选设置。苹果接口返回 HTTP 503 时，新注册仍可能失败。请保留可用的缓存。

**启用前请了解数据去向。** 开启后，第三方服务 `https://ani.sidestore.io` 会收到现有 `state.plist` 里的随机标识和注册数据，用于生成验证请求头。发给该服务的请求不包含 Apple ID、密码、验证码或苹果会话令牌。只有在你信任这家服务并同意分享这些注册数据时才继续。

从系统托盘退出 Impactor 后，在 PowerShell 中运行下列命令即可选择启用。命令只在本机生成标记文件，程序下次请求时才会使用。

```powershell
$dir = Join-Path $env:APPDATA 'PlumeImpactor'
$state = Join-Path $dir 'state.plist'
$marker = Join-Path $dir 'sidestore-v3.sha256'
if (!(Test-Path -LiteralPath $state -PathType Leaf)) { throw 'Missing state.plist' }
if (Test-Path -LiteralPath $marker) { throw 'Marker already exists. Check it before replacing.' }
$digest = (Get-FileHash -LiteralPath $state -Algorithm SHA256 -ErrorAction Stop).Hash.ToLowerInvariant()
[System.IO.File]::WriteAllText($marker, $digest, [System.Text.Encoding]::ASCII)
```

标记只对当前这份缓存和默认 v3 配置生效。缓存内容变化后会恢复默认服务。要关闭这个选项，退出程序，把同一目录中的 `sidestore-v3.sha256` 改名为 `sidestore-v3.sha256.disabled`。要退回原版，退出后打开之前保留的程序。

## 编译和验证

需要 Rust 稳定版的 Windows x64 MSVC 工具链、Visual Studio 2022 C++ 生成工具、Windows SDK 和已加入 PATH 的 CMake。生成的文件位于 `target\release\plumeimpactor.exe`。

```powershell
git clone --branch 2.7.3-local.4 --single-branch https://github.com/CastianHans/impactor.git
Set-Location impactor
cargo build --locked --release -p plumeimpactor --bin plumeimpactor
```

发布版使用 Rust 1.97.1 和 8 个代码生成单元，关闭了 LTO、调试信息和增量编译，并映射了编译目录。本地编译的哈希值可能不同。

下面的 14 项专项测试使用本地样本和本机回环服务。另行运行注册示例会访问真实服务。

```powershell
cargo test --locked -p omnisette --features "remote-anisette-v3,chrono/clock,tokio/macros" --lib local_patch
cargo test --locked --release -p plumeimpactor --bin plumeimpactor local_login
cargo test --locked --release -p plume_utils --lib local_groups
```

### 只使用补丁

把 `Impactor-2.7.3-local.4-remote.patch` 下载到执行下列命令的目录，从干净的上游 v2.7.3 开始。直接下载本分支源码时无需再打补丁。

```powershell
git clone --branch v2.7.3 --single-branch https://github.com/claration/impactor.git impactor-base
Set-Location impactor-base
git apply --check ../Impactor-2.7.3-local.4-remote.patch
git apply ../Impactor-2.7.3-local.4-remote.patch
```

**验证范围**为一台 Windows x64 电脑，原 local.4 使用远程验证完成苹果登录和 SideStore 安装。公开版另做了本地测试，未重复登录及安装。其他平台和全新注册尚未验证。苹果双重认证和团队归属检查仍然生效。

## 致谢与许可

感谢 [claration](https://github.com/claration)、Impactor 贡献者以及[上游列出的依赖项目](.github/UPSTREAM.md#acknowledgements)。保留原许可声明，各组件的改动沿用对应许可。

[MIT](LICENSE) · [Omnisette (MPL 2.0)](3rdparty/omnisette/LICENSE) · [plume_core (MPL 2.0)](crates/plume_core/LICENSE) · [apple-codesign (MPL 2.0)](3rdparty/apple-codesign-0.29.0/LICENSE) · [decompress (Apache 2.0)](3rdparty/decompress/LICENSE)
