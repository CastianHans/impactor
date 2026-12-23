# Impactor 2.7.3 + local.4

[简体中文](README.zh-CN.md) · [Windows x64 release & patch](https://github.com/CastianHans/impactor/releases/tag/2.7.3-local.4) · [Review the code changes](https://github.com/CastianHans/impactor/commit/033acab0f76f79f80731e108d8ab679cfc071e41) · [Upstream README](.github/UPSTREAM.md)

This unofficial fork of [claration/impactor v2.7.3](https://github.com/claration/impactor/tree/v2.7.3) addresses three problems observed while installing SideStore on Windows. It keeps the original desktop interface. The patch was developed with AI assistance and has not been reviewed or endorsed by upstream.

| Symptom | What changes |
| --- | --- |
| `ExpectedEndOfEventStream` or intermittent `get_headers` errors | Check HTTP status before parsing Apple responses, reuse HTTPS connections and retry transient header failures once. Keep the existing registration until a replacement is verified. |
| The device receives a code well before the input field appears | Prompt after Apple confirms the push. Load SMS options on demand. Closing the window cancels the pending login. |
| Developer API error 35 during App Group registration | Resolve each group once per installation, share the result across extensions and recheck the team's exact identifier after a conflict. A genuine conflict still returns an error. |

> **Remote edition.** This Windows build uses remote Anisette v3. The optional Android loader is excluded. If Impactor detects an existing local provider library, it stops provider selection before it can switch to the network. Local provider users should keep their existing build. [Packaging change](https://github.com/CastianHans/impactor/commit/c9b1f31301041c07e88307d4ea1fb78a82ae6281)

## Run on Windows

1. Download `Impactor-2.7.3-local.4-remote-windows-x64.exe` and `SHA256SUMS.txt` from the [release](https://github.com/CastianHans/impactor/releases/tag/2.7.3-local.4). The executable is unsigned. Compare its SHA-256 with the published value. A matching hash checks the file contents, but cannot establish publisher identity.
2. Exit Impactor from the tray. Keep the old executable and a private backup of `%APPDATA%\PlumeImpactor`. The standalone executable uses the same data folder. You need Apple device drivers for USB.
3. Run the new executable and check for `+ local.4 (remote)` in the title. Sign in through the app if your session expired. Keep registration data, account files, credentials and pairing records private.

```powershell
Get-FileHash .\Impactor-2.7.3-local.4-remote-windows-x64.exe -Algorithm SHA256
```

## Optional compatibility mode for an existing registration

The default v3 service remains `mac-ani.jkcoxson.com`. Installing the EXE alone does **not** switch providers. The successful Windows test used a previously registered cache with the option below. Fresh registration can still fail when Apple's service is unavailable, including HTTP 503. Avoid resetting a working cache.

**Privacy choice.** With this option, the third-party service `https://ani.sidestore.io` receives the random identifier and registration blob from your existing `state.plist` to generate headers. The provider request does not include your Apple ID, password, verification code or Apple session token. Only proceed if you trust this service and agree to share that registration data.

Exit Impactor and run this in PowerShell only to opt in. It computes a local marker without sending anything. The app checks it on the next request.

```powershell
$dir = Join-Path $env:APPDATA 'PlumeImpactor'
$state = Join-Path $dir 'state.plist'
$marker = Join-Path $dir 'sidestore-v3.sha256'
if (!(Test-Path -LiteralPath $state -PathType Leaf)) { throw 'Missing state.plist' }
if (Test-Path -LiteralPath $marker) { throw 'Marker already exists. Check it before replacing.' }
$digest = (Get-FileHash -LiteralPath $state -Algorithm SHA256 -ErrorAction Stop).Hash.ToLowerInvariant()
[System.IO.File]::WriteAllText($marker, $digest, [System.Text.Encoding]::ASCII)
```

The marker applies only to the matching file and the default v3 configuration. If the file changes, the default provider is used again. To opt out, exit Impactor and rename `sidestore-v3.sha256` to `sidestore-v3.sha256.disabled` in that folder. This stops future use of the override. To roll back the program, reopen your previous executable.

## Build and verify

Use Rust stable for Windows x64 MSVC, Visual Studio 2022 C++ Build Tools, the Windows SDK and CMake on PATH. The output is `target\release\plumeimpactor.exe`.

```powershell
git clone --branch 2.7.3-local.4 --single-branch https://github.com/CastianHans/impactor.git
Set-Location impactor
cargo build --locked --release -p plumeimpactor --bin plumeimpactor
```

The release build used Rust 1.97.1, eight codegen units, no release LTO, no debug info, no incremental compilation and remapped build paths. Your local hash may differ.

The following 14 focused tests use local fixtures and loopback servers. Running the registration example separately contacts live services.

```powershell
cargo test --locked -p omnisette --features "remote-anisette-v3,chrono/clock,tokio/macros" --lib local_patch
cargo test --locked --release -p plumeimpactor --bin plumeimpactor local_login
cargo test --locked --release -p plume_utils --lib local_groups
```

### Apply just the patch

Download `Impactor-2.7.3-local.4-remote.patch` to the directory where you run the following commands. Use a clean copy of upstream v2.7.3. The fork already includes these changes.

```powershell
git clone --branch v2.7.3 --single-branch https://github.com/claration/impactor.git impactor-base
Set-Location impactor-base
git apply --check ../Impactor-2.7.3-local.4-remote.patch
git apply ../Impactor-2.7.3-local.4-remote.patch
```

**Test scope.** One Windows x64 setup completed Apple sign-in and SideStore installation using the original local.4 build on the remote v3 path. The public build was tested separately with local fixtures. Other platforms and fresh registrations have not been verified. The patch leaves Apple verification and team ownership checks in place.

## Credits and licenses

Thanks to [claration](https://github.com/claration), the Impactor contributors and the [projects credited upstream](.github/UPSTREAM.md#acknowledgements). The original notices remain in the tree. Changes to covered components follow their respective licenses.

[MIT](LICENSE) · [Omnisette (MPL 2.0)](3rdparty/omnisette/LICENSE) · [plume_core (MPL 2.0)](crates/plume_core/LICENSE) · [apple-codesign (MPL 2.0)](3rdparty/apple-codesign-0.29.0/LICENSE) · [decompress (Apache 2.0)](3rdparty/decompress/LICENSE)
