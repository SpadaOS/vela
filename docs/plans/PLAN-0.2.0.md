# Vela 0.2.0 可验证的 Linux 命令行工作负载

**状态：0.2.0 发行候选完成，2027-01-02。** 规划基线为 `v0.1.4`，提交 `b2b3598`。用户已授权完成 PR #5 的 review 修复、合并、创建 `v0.2.0` tag，并由 release workflow 验收和发布 Windows x86_64 发行包。

## 当前实现状态

| 里程碑 | 状态 | 进度与证据 |
| --- | --- | --- |
| M0 可信测试基线 | 完成 | benchmark syscall site 漏登记已有回归；集成 fixture 已独立。fmt、Clippy 和 workspace tests 三轮通过；[M0 CI](https://github.com/SpadaOS/vela/actions/runs/53184375170) 的 BusyBox acceptance 通过 78 项。 |
| M1 时间与常用输出 | 完成 | `nanosleep`/`clock_nanosleep`、锁外等待、EINTR remainder 与 printf 回归通过。Windows CI run 53196384585 的源码和 ZIP 各通过 100 项，包含 sleep/printf auto/VEH 矩阵。证据见 [`docs/validation/0.2.0-m1.md`](../validation/0.2.0-m1.md)。 |
| M2 映像生命周期 | 完成 | fork 恢复区间分离 guest 映射类别与 Windows backing；exec/munmap 按 backing 释放。CI run 53196384585 的源码和 ZIP 各通过 100 项，六次 fork/exec pipeline 无释放失败日志。证据见 [`docs/validation/0.2.0-m2.md`](../validation/0.2.0-m2.md)。 |
| M3 BusyBox 工作流 | 完成 | `sched_getaffinity` 与 `/dev/null`、`/dev/zero` 路径映射已实现。111 项本地 acceptance 通过，GitHub CI run 53218821926 的源码与 ZIP 也各通过 111 项。ash sleep/pipe/gzip/tar 在 auto/VEH 下各三轮通过；硬/符号链接和 `df`/statfs 是明确限制。证据见 [`docs/validation/0.2.0-m3.md`](../validation/0.2.0-m3.md)。 |
| M4 回归与发行包 | 完成 | 版本/支持文档、accept 地址、`--env` 空值/删除、doctor soft-TLS 说明已复核并修正。提交 `3d1659f` 的 Windows CI run 53219837508 中，源码和解压 ZIP 各通过 111 项；PR review 后补充 fd 访问模式校验与回归。证据见 [`docs/validation/0.2.0-m4.md`](../validation/0.2.0-m4.md) 与 PR #5。 |

BusyBox `printf '%s' ok` 与 `printf '%s-%d' vela 4` 已在旧 guest 上复现相同 UD1/非法指令，崩溃点对应 BusyBox `coreutils/printf.c` 中对 NULL `have_width` 做指针减法。构建脚本已增加 NULL 守卫；GitHub CI run 53218821926 以固定 Zig 0.13.0 重建 BusyBox，并在源码构建与 ZIP 验收中验证 auto/VEH 两种格式均逐字节通过。

## 版本目标

把 Vela 从“能启动若干 Linux ELF，并通过单项 guest 验收”推进到“能稳定完成一类可复现的 Linux x86_64 批处理命令工作负载”。0.2.0 的主要成果应是可依赖的端到端行为和可信的验证证据，系统调用数量或性能数字不作为版本成功的替代指标。

| 维度 | v0.1.4 基线 | 0.2.0 目标 |
| --- | --- | --- |
| 验收颗粒度 | 以独立 guest 和 BusyBox applet 检查为主 | 用 ash 脚本组合进程、等待、管道和文件操作，检查最终字节与每个关键阶段 |
| 等待行为 | 复测发现 `nanosleep` 返回 ENOSYS，BusyBox `sleep` 会立即成功退出 | 真实经过时长可测量，超时和信号中断有明确结果 |
| 常见命令 | 个别格式会导致 BusyBox 异常退出，部分 applet 缺失能力会静默降级 | 每项纳入承诺的命令都有精确正向与失败用例，缺失能力明确报错 |
| 进程生命周期 | fork 后 exec 的旧映像释放诊断尚未解释 | 映射分配和释放可追踪，重复管道执行不会留下未解释的回收债务 |
| 性能证据 | getpid 基准调用站点未被登记，计时不可用于判断性能 | 未通过站点和调用计数检查前不生成性能结论 |
| 发行证据 | v0.1.4 已有源码与 ZIP 验收路径 | 0.2.0 新增工作负载与全部旧门禁使用同一 harness 验证源码构建和解压包 |

### 用户可见的 0.2.0 结果

Windows x86_64 用户可以运行可信的静态或 musl 动态 Linux x86_64 命令行程序，在临时 guest root 中完成一段包含 shell、进程替换、管道、文件读写、真实等待、常见格式化、压缩和归档的批处理。用例能验证每个关键结果，超时、错误输出、缺失数据和错误退出码都会使验收失败。相同门禁同时验证构建目录中的程序和源码目录之外解压的发行包。

第一条端到端流程以 BusyBox ash 和仓库已有 guest 为样本，并逐步组合以下行为。

1. 通过 `printf` 生成并检查预期文本。
2. 通过 `sleep 1` 等待可测量的实际时长。
3. 执行带管道、重定向和 BusyBox 子命令的脚本，单独检查产物和关键命令结果。
4. 在 root 映射下创建、读取、移动和清理测试文件，并验证 gzip/tar 产物可解码、可提取且内容逐字节一致。
5. 多次运行 fork、exec、wait 和 shell 管道路径，检查子进程、fd、映像资源与诊断记录的生命周期。

该流程是本版本承诺的兼容切片，不意味着支持完整 BusyBox、完整 POSIX 或完整 Linux。`--root` 继续是路径映射约定，不是安全沙箱。只运行可信 guest。

## 规划依据与证据分类

### 已复现的运行问题

| 发现 | 影响 | 0.2.0 处理方向 |
| --- | --- | --- |
| BusyBox `sleep 1` 返回成功但没有等待，重复样本均在 30 ms 内结束，trace 中 `nanosleep` 返回 `ENOSYS` | 定时、退避和脚本同步会静默失效 | 实现有界等待和中断语义，并以真实经过时间验收 |
| 常见 BusyBox `printf '%s' ok` 与 `printf '%s-%d' vela 4` 触发非法指令 | 常规脚本格式化不能工作 | 先区分 BusyBox 构建产物问题与 Vela 执行问题，再在相应层修复并保留精确回归 |
| fork 后 shell 管道中的 execve 重复出现约 17 MiB 旧映像释放失败诊断，直接 exec 对照没有该记录 | 资源回收状态不可解释，现有诊断可能被误读 | 追踪每种映射的分配来源和匹配释放接口，证明有限且正确的生命周期 |
| getpid 基准 guest 的调用站点没有被 loader 登记，计时不能代表 syscall 往返 | 现有性能数字不可信 | 修正 guest 或 loader 验收，先证明站点登记和调用计数，再采集基准 |
| `verbose_log_goes_to_stderr` 依赖另一个集成测试先生成固定路径 fixture | 并行或隔离执行会间歇性失败 | 每个测试独立创建和清理自己的 fixture |
| 取样 BusyBox `ln`、`df` 有 ENOSYS，`nproc` 的 `sched_getaffinity` 失败后静默降级到 1 | applet 可能失败或产生看似成功但不真实的结果 | `nproc` 通过只读 affinity mask 提供宿主可用并行度；硬/符号链接与 `df` 留在明确失败范围，并有 guest 负例 |

以上结果来自本地独立复测，具体命令、样本和日志见接手审查材料。实现时应在仓库内增加可重复用例，不能把外部审查记录本身当作持续集成门禁。

### 文档状态差异

README 与 SECURITY 已更新到 `v0.2.0`，CHANGELOG 已记录发行日期。M4 已把 syscall 矩阵改为描述 accept 地址/长度写回，把 CLI help 改为 `K=` 设空、`K` 删除，并将 doctor 的 soft-TLS 描述为显式选择。对应回归、本地质量门禁及源码/ZIP GitHub CI 均已通过。

## 范围与不变量

### 保持的基础边界

- 唯一可运行宿主仍是 Windows x86_64，guest 仍为 Linux x86_64 PIE ELF。
- 静态 PIE 和 musl 动态 PIE 延续现有支持。`--soft-tls` 仍是缺少 FSGSBASE 时的兼容路径，不附带性能承诺。
- 保持 v0.1.4 已验收的文件、线程、网络、epoll、信号及 trap 模式回归。
- LinuxDev 继续用于逻辑测试，SpadaOS 接口骨架不作为可运行宿主承诺。
- 诚实返回错误优先于忽略输入后报告成功。未支持 flags、地址和资源操作要有明确的 errno 与测试。
- guest 与 vela.exe 共享宿主进程权限和网络。root 路径映射不构成安全隔离，不新增沙箱宣传。

### 明确不承诺

完整 glibc、完整 Linux 发行版、Go/Python/Node 运行时、GUI、任意指令位置的异步信号抢占、完整 tty/job control、完整 procfs、MAP_SHARED、网络 fd 跨 fork 继承、实时信号队列、完整 AF_UNIX/SCM_RIGHTS、其他 CPU 架构、非 Windows 宿主和性能倍数目标都不作为 0.2.0 默认目标。若某一具体工作负载提出其中需求，必须先形成单独的设计和验收证据，再决定是否改变本提案。

## 兼容性承诺清单

每个条目在实现前登记为“本版本实现”“明确不支持”或“需证据后决定”。本清单禁止用沉默降级或成功退出码掩盖缺失能力。

| 能力 | 建议承诺 | 验收要求 |
| --- | --- | --- |
| `nanosleep` / `clock_nanosleep` | 本版本实现常用相对等待和有界错误处理 | 零时长、正常等待、无效指针、溢出和被信号中断均有 guest 检查。相对等待检查剩余时长，等待不长期持有阻止其他 guest 线程前进的共享锁 |
| BusyBox printf 常用格式 | 本版本修复 `%s`、整数格式、宽度和精度的选定用例 | 逐字节比较 stdout，非法格式按预期失败。测试使用构建产物的 hash 记录 |
| exec/fork 资源回收 | 本版本查明并修复已复现的旧映像释放诊断 | fork 后 exec 与直接 exec 对照，重复管道执行，记录分配类别、释放接口、失败原因和有界计数，不把逻辑计数误报为物理内存泄漏 |
| BusyBox `nproc` | 实现当前进程的 `sched_getaffinity` 查询，暴露宿主可用并行度 | guest 输出为正整数；runtime 单测验证 CPU mask、size 与 pid 错误。`sched_setaffinity` 不在本版本承诺内 |
| BusyBox `ln` | 硬链接和符号链接都明确不支持 | guest 验收两种命令均以 `ENOSYS` 失败且不创建目标。符号链接路径解析与 Windows 权限不进入本版本范围 |
| BusyBox `df` / `statfs` | 明确不支持 | guest 验收 `df /` 非零退出并报告缺少 mount point；不提供虚构的容量值。完整 mount table 与 statfs 映射延后 |
| 性能 benchmark | 先恢复可信测量，再决定优化项 | loader 登记目标 syscall site，guest 记录预期迭代结果，报告明确启动成本、重复样本和中位数。没有有效测量不写性能承诺 |

M3 冻结决定是支持 `nproc` 的真实 CPU mask 查询，并把硬/符号链接和 `df`/statfs 保持为可观察的明确限制。它们不进入 0.2.0 正向工作流承诺，除非后续提交补齐实现、语义说明和正反例门禁。

## 里程碑

### M0 建立可信的测试基线

- 每个集成测试独立创建 fixture、临时目录、端口和 guest root，不依赖测试顺序或另一个测试留下的文件。
- Rust 测试支持干净目录和并行执行。针对已发现 fixture 依赖重复运行，失败时保存完整日志。
- 修正 bench guest/loader 的站点识别问题。测试先断言预期站点已登记，再核对执行次数和 guest 结果。登记数或调用数缺失时，基准不得输出可用于比较的数字。
- 整理 0.1.4 全量验收入口，使失败报告包含命令、退出码、原始 stdout/stderr、guest hash、工具链、trap 模式和耗时。
- 在全新输出目录运行仓库验收，证明测试不会依赖本机遗留构建物。

**退出门槛** `cargo fmt --all -- --check`、workspace Clippy、workspace tests 和完整 acceptance 均通过。Rust workspace 测试在新目录并行重复三次通过，报告中的每条 guest 检查都具备结果断言。benchmark 在调用站点未登记时必须失败。

### M1 修复时间与常用输出语义

- 为 `nanosleep` 和选定的 `clock_nanosleep` 路径实现单调时钟 deadline、参数校验、线程等待和信号中断处理。
- 等待期间释放共享进程状态锁，醒来后重新检查 guest 状态、pending signal 和 deadline。不得持有 guest 裸切片跨越宿主等待。
- 对相对睡眠检查请求时长、实际下限、合理上限和子进程 deadline。建议一秒样例的成功范围为 0.8 到 10 秒，环境差异由宽松上限吸收，低于下限则必须失败。
- 为 BusyBox printf 故障保留精确的两个触发格式和成功对照。用构建脚本生成的同一 BusyBox hash 运行。若根因在补丁或构建选项，修补构建链。若在 Vela 指令执行，新增最小 guest 复现并在 runtime/loader 层修复。

**退出门槛** 睡眠和 printf 用例在 auto/VEH 下重复通过。等待中的线程不会饿死同进程其他 guest 线程。guest 被信号中断时按已声明的 EINTR 和剩余时间语义返回。

### M2 解释并封闭 fork/exec 生命周期

- 为 loader 的每个内存区域保留可核对的分配类别，释放时按原 API 配对。覆盖 reserve、view、岛页以及 fork 恢复后的各类映射。
- 将错误诊断拆分为可识别的阶段和具体宿主错误。若释放失败由合法延迟交接造成，记录该交接的开始和完成点，不能长期累计为“泄漏”。
- 复测 `echo hello | wc -c` 路径，并和不含 fork 的 execve 样例对照。增加有界重复运行，确认没有未解释的释放错误、fd 遗留或子进程未回收。
- 保留既有边界。多线程 fork 与 socket/epoll fd 的 fork 继承只有在另立设计和完整资源共享证明后才可扩展。

**退出门槛** fork/exec 对照在 auto/VEH 下重复通过。释放失败可定位到具体映射及宿主返回值。重复测试不产生增长中的未解释释放债务。若有有意保留的延迟释放，文档和计数必须准确区分它与失败。

**当前证据（2027-01-01）** fork 子进程通过 `MapViewOfFileEx` 恢复快照，因此恢复区间即使 guest 侧表现为匿名 reserve 或 island，宿主 backing 仍是 section view。旧映像回收曾按 guest 类别调用 `VirtualFree`，造成约 17 MiB 的释放失败诊断。当前实现将这两类信息分开，并对 fork section view 使用 `UnmapViewOfFile`；Windows 释放失败日志保留原生错误码。完整本地 acceptance 通过 100 项，shell `echo hello | wc -c` 在 auto/VEH 各重复三次且没有释放失败日志。CI 尚待本次推送后确认，因此 M2 暂不标记完成。

### M3 完成一个 BusyBox 批处理兼容切片

- 将 `nproc` 落地为 `sched_getaffinity` 的当前进程只读子集；对硬/符号链接与 `df/statfs` 增加明确失败验收，并从本版本正向承诺中排除。
- 加入仓库内的端到端脚本 fixture，运行在新建临时 root，测试完成后确认文件内容、退出码和清理结果。
- 每个可能成功但产物错误的操作都由 host harness 直接读取或解码结果。不得只看最终 shell 退出码。
- 对时间、格式化、压缩、tar、基础文件操作组成的流程至少运行三轮，包含错误输入和中间命令失败的反例。

**退出门槛** 完整脚本输出和落盘内容稳定匹配 golden 结果。每个声明支持的 applet 用法都有正向与错误路径。明确不支持的用法必须产生可观测错误，不允许降级成貌似正确的数据。

### M4 回归、发行包和文档闭环

- 保留 0.1.4 已发布程序的完整验收，包括静态/动态 musl、fork/exec、pthread/TLS/futex、信号、socket/epoll、BusyBox gzip/tar、HTTP wget 与 TCP nc。
- 新增门禁与现有 `scripts/quality.ps1`、`scripts/acceptance.py` 和打包入口对齐。PR、main 和 release 不得因为参数未开启而跳过 0.2.0 必需用例。
- 对 release ZIP 解压到源码树之外，执行包内 `vela.exe`、包内 guest 和相同 acceptance。核对源码/包内程序和 guest 的 hash。
- 同步 README、CHANGELOG、SECURITY、HOST、DESIGN、SYSCALLS、NONGOALS、guest README 和验证记录。只列入实际通过并随包验收的能力。
- 更新版本支持表和 doctor/help 文案，复核 `--env K=`、soft-TLS 提示、accept 地址等已知文档偏差。

**发布退出门槛** 源码构建与干净目录外 ZIP 使用相同完整门禁，所有必需项目通过。记录提交、工具链、重复次数、跳过原因、二进制和 guest hash。不得把环境不具备的必要用例标为跳过后继续发布。

## 验收矩阵

| 层次 | 证据 | 失败示例必须覆盖 |
| --- | --- | --- |
| Rust 单元/集成 | fmt、Clippy、workspace tests、source gate | 缺失 fixture、并行执行、失败清理 |
| ELF guest | 固定 guest 源码、hash、stdout/stderr、状态码 | 不支持 syscall、无效地址、错误 flags |
| 时间 | 宿主单调时钟测量和进程 deadline | 立即返回、超时、EINTR、坏 timespec |
| BusyBox 工作流 | root 内实际文件、归档内容和每条命令断言 | 丢字节、坏 gzip、producer 失败、异常退出 |
| fork/exec | 父子结果、fd 可见性、映像释放记录 | exec 失败、重复重载、子进程未回收 |
| 发布 ZIP | 解压目录外同一 acceptance 与 hash | 缺失 guest、版本不符、伪通过或不完整包 |
| 性能 | 站点登记、执行计数、重复测量报告 | 缺站点或计数时禁止生成比较数据 |

性能门禁只用于证明数字可信和避免明显回归。本版本不以固定 ns/op 目标或“快于某产品”作为发布条件，除非后续有可复现的稳定基线和明确机器条件。

## 开发顺序与变更管理

1. 先落地 M0 的失败用例和独立 fixture，再修测试环境假阳性。
2. M1 先建立时间行为，再处理 printf 根因。各自先有可失败的 guest 验收。
3. M2 按映射分配来源和释放路径逐项追踪，不以隐藏日志、清零计数器或扩大阈值结案。
4. M0 结束时冻结 M3 的 applet 范围和对应 syscall 行为。发现路径安全、ABI 或宿主 API 前提不成立时，缩小正向承诺并记录理由。
5. 完成 M3 后运行完整 0.1.4 与 0.2.0 回归，再收尾文档和源码外 ZIP。
6. 计划和开发提交持续推送到 `codex/0.2.0`。2027-01-02 用户授权在 review 与 PR CI 通过后合并，并创建 `v0.2.0` tag；release workflow 随 tag 运行质量门禁并发布带 SHA-256 的 ZIP。

每个里程碑结束时，计划中的状态表应列出已完成项、未完成项、证据路径和被移出范围的项目。任何失败或环境跳过都要保留原始报告。

## 风险与应对

| 风险 | 处理 |
| --- | --- |
| BusyBox printf 崩溃实际来自 guest 构建补丁，而不是 Vela syscall | 先哈希和复现固定 BusyBox，再按根因归属修复，避免把兼容层越修越宽 |
| Windows sleep 精度和 runner 负载差异 | 只设宽松下限与进程 deadline，记录实际时间，不宣称实时调度 |
| 符号链接创建权限或 root 路径语义不一致 | 在冻结 M3 范围前验证 CI 权限和目标解析。无法可靠验收就从正向承诺删除并明确报错 |
| `execve` 释放计数把合法延迟交接统计为释放失败 | 追踪分配与回收 API 的配对和生命周期，再决定修复或重定义指标 |
| 新增兼容工作挤占既有线程、网络和信号稳定性 | 完整保留 v0.1.4 regression suite，任何旧能力回归都阻止 M4 通过 |
| 以 syscall 数量或一次性能样本暗示整体兼容提升 | 只对明示工作流做行为承诺，性能数据必须满足站点和计数门槛 |

## 0.2.0 完成定义

只有同时满足以下条件，才可把 0.2.0 视为可发布候选。

- 上述批处理工作负载在 Windows x86_64 上真实完成，所有关键产物经内容校验。
- 已复现的 `sleep`、printf、bench 站点漏识别和 fork/exec 释放诊断均有闭环结果，不留未解释的成功假象。
- 新增的 applet/syscall 承诺均在支持矩阵中有行为描述和正反例验收。
- 0.1.4 全量线程、信号、网络与包内验收无回归。
- 新目录并行测试稳定，解压后的发行包通过同一套完整门禁。
- 文档、安全边界、版本记录和 release 元数据与实际产物一致。

如果 M3 的某个候选能力被移出范围，需相应收窄对外的工作流表述。不得用“跨代”作为替代验收条件。
