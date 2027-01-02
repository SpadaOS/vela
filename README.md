<div align="center">

<h1>Vela</h1>

<p><strong>在 Windows x86_64 上运行 Linux x86_64 PIE ELF</strong><br>
通过 Windows 宿主实现一组经过验收的 Linux syscall 兼容能力。</p>

<p>
  <a href="https://github.com/SpadaOS/vela/releases/latest"><img src="https://img.shields.io/github/v/release/SpadaOS/vela?display_name=tag&amp;sort=semver" alt="Latest release"></a>
  <a href="https://github.com/SpadaOS/vela/actions/workflows/ci.yml"><img src="https://github.com/SpadaOS/vela/actions/workflows/ci.yml/badge.svg?branch=main" alt="CI"></a>
  <a href="docs/HOST.md"><img src="https://img.shields.io/badge/host-Windows%20x64-0078D4" alt="Windows x64"></a>
  <a href="LICENSE"><img src="https://img.shields.io/github/license/SpadaOS/vela" alt="Apache-2.0 license"></a>
</p>

<p><a href="https://github.com/SpadaOS/vela/releases/latest">下载 Windows x64 版</a> · <a href="#快速上手">快速上手</a> · <a href="#支持范围">支持范围</a> · <a href="#构建与验收">构建与验收</a></p>

</div>

> **安全提示**　Vela 与 guest ELF 在同一宿主进程运行，共享地址空间和当前 Windows 用户权限。Vela 不提供安全沙箱，`--root` 只约定 guest 路径如何映射到宿主目录。请只运行可信二进制，详细边界见 [SECURITY.md](SECURITY.md)。

## 快速上手

从 [GitHub Releases](https://github.com/SpadaOS/vela/releases/latest) 下载 Windows x64 ZIP 并解压。发布包自带 `vela.exe`、示例 guest 和验收脚本，运行时不需要安装 Rust 或 Zig。

解压后在该目录的 PowerShell 中运行

```powershell
.\vela.exe --version
.\vela.exe doctor
.\vela.exe run guest/bin/hello
.\vela.exe run --soft-tls guest/bin/hello-musl
.\vela.exe run --soft-tls guest/bin/busybox echo 'hello from BusyBox'
```

想试 BusyBox ash、管道和归档工作流时，先创建 guest 根目录，并把 BusyBox 放到它的 `/bin`。ash 会从这里启动其他 applet。

```powershell
$root = Join-Path $env:TEMP ("vela-root-" + [guid]::NewGuid().ToString('N'))
New-Item -ItemType Directory -Force "$root\bin", "$root\data" | Out-Null
Copy-Item .\guest\bin\busybox "$root\bin\busybox" -Force

.\vela.exe run --soft-tls --root $root guest/bin/busybox sh -c 'set -e; printf "%s\n" "Vela" > /data/message.txt; sleep 1; cat /data/message.txt | gzip -c > /data/message.gz; gzip -t /data/message.gz; tar -cf /data/message.tar -C /data message.txt; echo complete'
```

工作流完成后，文本、gzip 和 tar 文件写入临时目录下的 `data` 子目录。

### 常用选项

| 选项 | 用途 |
| --- | --- |
| `--root <dir>` | 把宿主目录映射为 guest `/`。这是路径映射约定，不具备安全隔离能力。 |
| `--map <guest>=<host>` | 添加前缀映射，可重复指定。 |
| `--env K=V` | 设置 guest 环境变量。`--env K=` 设为空值，`--env K` 删除变量。 |
| `--soft-tls` | FSGSBASE 不可用时显式启用实验性 FS 访问模拟，用于诊断和验收，没有性能承诺。 |
| <code>--trap=auto</code>、<code>--trap=island</code>、<code>--trap=veh</code> | 选择 trap 后端。默认 `auto`，无法校验的站点回退到 VEH。 |
| `-v` | 把 syscall 诊断输出到 stderr。 |

运行 `vela --help` 查看完整参数。

## 支持范围

| 部分 | v0.2.0 已验收的能力 | 主要限制 |
| --- | --- | --- |
| ELF | Linux x86_64 静态 PIE 和 musl 动态 PIE | 不支持 glibc、32 位或其他 CPU 架构 |
| 文件与内存 | 文件、目录、pipe、路径映射、私有 mmap、poll/select、level-triggered epoll | 不支持 `MAP_SHARED`、硬链接、符号链接和 `df`/statfs |
| 进程与线程 | exec、wait4、受限的单线程 fork、pthread 形态 clone、每线程 TLS、futex WAIT/WAKE | 多线程 fork 返回 `EAGAIN`。worker 或其他 guest 线程存活时 exec 返回 `ENOSYS` |
| 网络 | Windows Winsock 上的 IPv4/IPv6 TCP/UDP、有界 socketpair、非阻塞 connect、socket-aware readiness | 不支持完整 AF_UNIX 路径 socket 和 `SCM_RIGHTS` |
| 信号 | 安全点投递、每线程 mask/frame/altstack、定向线程信号和有限 `SA_RESTART` | 不支持任意指令位置抢占、realtime queue、`SA_SIGINFO` 和完整 job control |
| BusyBox 工作流 | ash 的 `printf`、真实 `sleep`、管道、gzip、tar，验收会检查输出字节和落盘内容 | 只承诺仓库列出的 applet 与 syscall 子集 |

Vela 实现的是 Linux 用户态 ABI 的明确子集，不涵盖完整发行版或安全隔离。完整兼容矩阵和明确不支持项见 [syscall 矩阵](docs/SYSCALLS.md) 与 [支持边界](docs/NONGOALS.md)。

## 构建与验收

源码构建需要 Rust stable 和 Windows MSVC 工具链。只构建 Vela 不需要 Zig。重建 guest、BusyBox 并运行完整质量门禁还需要 Zig **0.13.0**，以及 MSYS2 的 `make`、`gcc`、`bzip2`、`diffutils` 和 `curl`。

```powershell
cargo build --workspace --release
.\scripts\quality.ps1 -BuildBusybox -Package
```

`quality.ps1` 会执行格式检查、Clippy、workspace 测试、release 构建、guest 重建、端到端验收和可选 ZIP 打包。发布 ZIP 会在源码目录之外解压，再由包内 `vela.exe` 重跑验收。

单独运行主要 guest 验收

```powershell
python scripts/acceptance.py --exe target/release/vela.exe --guests guest/bin --busybox --threads --signals --network
```

## 项目文档

| 主题 | 文档 |
| --- | --- |
| 安全模型与支持边界 | [安全策略](SECURITY.md) · [NONGOALS](docs/NONGOALS.md) |
| syscall 与运行时设计 | [syscall 矩阵](docs/SYSCALLS.md) · [设计说明](docs/DESIGN.md) · [宿主契约](docs/HOST.md) |
| guest 构建和验收 | [guest README](guest/README.md) · [0.2.0 计划与验收记录](docs/plans/PLAN-0.2.0.md) |
| 版本和贡献 | [CHANGELOG](CHANGELOG.md) · [贡献指南](CONTRIBUTING.md) · [许可证](LICENSE) |
