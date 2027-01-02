# Vela syscall compatibility matrix (0.2.0 development)

> 状态约定（效仿 Gramine 的诚实标注）：
> - ✅ 完整翻译
> - 🟨 部分实现（限制见备注）
> - ⭕ 诚实 stub（记录后返回固定值，行为可预期）
> - ❌ 未实现（返回 `-ENOSYS`；客户 libc 通常有降级路径）
>
> 未列出的 x86_64 syscall 一律 ❌。

## 已实现

| # | syscall | 状态 | 备注 |
|---|---|---|---|
| 0 | read | ✅ | 管道读端：空且写端开 → EAGAIN（无阻塞调度）、写端关 → EOF |
| 1 | write | ✅ | 管道写端：读端全关 → EPIPE |
| 2 | open | 🟨 | 绝对路径经映射表翻译；相对路径基于 cwd；`/dev/null` 与 `/dev/zero` 提供虚拟字符设备语义 |
| 3 | close | ✅ | |
| 4 | stat | ✅ | ino 为路径哈希（同进程稳定，stat/getdents 一致） |
| 5 | fstat | ✅ | 目录 fd / FIFO（S_IFIFO）支持 |
| 6 | lstat | 🟨 | ≡ stat（无 symlink 语义） |
| 7 | poll | ✅ | 普通文件立即就绪；标准流、Vela pipe 与 socket 共用 readiness backend；支持 IN/OUT/ERR/HUP/NVAL；nfds ≤ 1024，超时遵循 -1/0/正数 |
| 8 | lseek | ✅ | 目录 fd 返回 ESPIPE |
| 9 | mmap | 🟨 | MAP_PRIVATE 匿名 + **文件映射**（fd 背书，COW 语义）；MAP_FIXED 落在已登记 Reserve 内就地覆盖（musl donate 模式）；MAP_SHARED = ENOSYS。文件视图条件：offset/hint 64K 对齐，否则退化为匿名映射 + 读入（EOF 后零填充）。⚠ 旧 Reserve 块内的"就地覆盖"保留原页内容（Linux 为匿名零页）——musl 仅对未写入的 brk 尾页这样做 |
| 10 | mprotect | ✅ | 文件视图区间剥离 WRITE（VirtualProtect RW 会关闭 COW 穿透宿主文件） |
| 11 | munmap | 🟨 | 仅释放完全覆盖的整块（Windows 限制）；按宿主 backing 选择 VirtualFree、文件视图释放或 fork section view 的 UnmapViewOfFile |
| 12 | brk | ✅ | 预映射堆块内移动 |
| 13/14/15 | rt_sigaction/rt_sigprocmask/rt_sigreturn | 🟨 | 每线程 mask/frame，安全点投递，恢复寄存器/flags/FP；ONSTACK/NODEFER/RESETHAND/有限 RESTART；拒绝 SIGINFO |
| 17 | pread64 | ✅ | seek→io→seek-back（单线程契约） |
| 18 | pwrite64 | ✅ | 同上 |
| 21 | access | 🟨 | W_OK 按宿主只读位；X_OK 语义简化 |
| 23 | select | ✅ | fd_set 转换到 socket-aware poll；nfds ≤ 1024 |
| 270/271 | pselect6/ppoll | 🟨 | 原子临时 8-byte mask、deadline、EINTR，sigreturn 恢复等待前 mask |
| 26 | msync | ⭕ | 参数校验后恒成功（MAP_PRIVATE 无回写语义） |
| 28 | madvise | ⭕ | no-op |
| 32 | dup | ✅ | 管道端复制共享缓冲 |
| 33 | dup2 | ✅ | |
| 35 | nanosleep | 🟨 | 相对 deadline；等待时释放共享状态锁；EINTR 返回剩余时间 |
| 41 | socket | 🟨 | Windows IPv4/IPv6 TCP/UDP；支持 NONBLOCK/CLOEXEC 标志；非 Windows Host 未实现 |
| 42/49/50 | connect/bind/listen | 🟨 | 真实原生 socket、保留显式 bind；EINPROGRESS/EALREADY/EISCONN、readiness/SO_ERROR 和错误清除 |
| 43/288 | accept/accept4 | 🟨 | TCP 接入及 NONBLOCK/CLOEXEC 标志；写回 peer sockaddr 和实际 addrlen，支持 NULL 地址及容量截断 |
| 44/45 | sendto/recvfrom | 🟨 | TCP/UDP 数据收发；按 Linux sockaddr 转换地址 |
| 46/47 | sendmsg/recvmsg | 🟨 | 普通 iovec 数据；不支持 SCM_RIGHTS 等 ancillary data |
| 48/51/52 | shutdown/getsockname/getpeername | 🟨 | Windows socket contract 子集 |
| 53 | socketpair | 🟨 | AF_UNIX/SOCK_STREAM 的本地双向后端；不是完整 Unix-domain socket 实现 |
| 54/55 | setsockopt/getsockopt | 🟨 | REUSEADDR、TCP_NODELAY、SO_ERROR、Linux timeval RCVTIMEO/SNDTIMEO；未知选项报错 |
| 59 | execve | 🟨 | **进程内重载**（CLI 层编排）：新映像装载成功后按宿主 backing 释放旧 Reserve/FileView/Island 与 fork section view，重建堆/栈/auxv；CLOEXEC fd 关闭，其余 fd 跨重载保留。释放失败记录映射类别、backing 和原生宿主错误，并计入有上限的诊断债务。失败路径返回 -errno，原映像继续 |
| 61 | wait4 | ✅ | **真实等待**（0.0.6）：WaitForSingleObject 阻塞 / WNOHANG 轮询；status 按 Linux 编码（退出码 <128 = WIFEXITED，≥128 = WIFSIGNALED）；孤儿无 init 收养 → -ECHILD；rusage 填零 |
| 74 | fsync | ✅ | stdio/伪设备 no-op |
| 75 | fdatasync | ✅ | |
| 76 | truncate | ❌ | 路径版未实现（ftruncate fd 版可用） |
| 77 | ftruncate | ✅ | File::set_len（截断/扩展） |
| 82 | rename | ✅ | |
| 83 | mkdir | ✅ | |
| 84 | rmdir | ✅ | |
| 87 | unlink | ✅ | |
| 89/267 | readlink/readlinkat | ⭕ | 恒 -ENOENT（vela 无 procfs、无 symlink） |
| 90/92 | chmod/fchmodat | ❌ | 路径版只读位近似未接（fchmod fd 版可用） |
| 91 | fchmod | 🟨 | Windows 只读位近似：mode & 0222 == 0 → 只读，其余位忽略 |
| 93/260 | fchown/fchownat | ⭕ | 校验 fd 后恒 0（Windows 无 per-file 属主） |
| 98 | getrusage | ⭕ | 填零结构（无记账） |
| 99 | sysinfo | 🟨 | uptime 真实（宿主时钟）；内存量固定近似；procs=1 |
| 16 | ioctl | 🟨 | 仅 TIOCGWINSZ（固定 80x25）；其余 ENOTTY（非终端语义） |
| 20 | writev | ✅ | 管道支持（容量内逐 iov 追加） |
| 39 | getpid | ✅ | 真实 Windows pid（0.0.6 起；fork 父子各自不同） |
| 60 | exit | ✅ | 退出前 flush stdio |
| 63 | uname | ✅ | Linux / vela / 6.6.0-vela |
| 72 | fcntl | 🟨 | F_GETFD/F_SETFD/F_GETFL/F_SETFL/F_DUPFD/F_DUPFD_CLOEXEC；其余 EINVAL |
| 79 | getcwd | ✅ | ERANGE 语义 |
| 80 | chdir | 🟨 | 记账式 cwd；宿主侧校验目录存在；`..` 拒绝 |
| 96 | gettimeofday | ✅ | |
| 102/104/107/108 | getuid/getgid/geteuid/getegid | ✅ | `--uid/--gid` 可配，默认 1000 |
| 110 | getppid | ✅ | fork 子进程 = 真实父 pid（0.0.6）；普通启动 = 宿主 pid 派生的稳定值 |
| 158 | arch_prctl | 🟨 | SET_FS 依赖 FSGSBASE；不支持时仅记录（`--soft-tls` 下 fs 访问由 VEH 软件模拟，见 DESIGN.md） |
| 160/161 | getrlimit/setrlimit | ⭕ | RLIM_INFINITY（与 prlimit64 一致） |
| 217 | getdents64 | ✅ | 快照式目录遍历（打开后不感知变化）；`..` 逃逸防护 |
| 186 | gettid | ✅ | 当前 guest 线程 tid；`getpid` 仍返回进程 pid |
| 202 | futex | ✅ | `FUTEX_WAIT`/`FUTEX_WAKE`、private flag；超时返回 `ETIMEDOUT` |
| 204 | sched_getaffinity | 🟨 | 只查询当前 guest 进程；按 Windows 进程可用并行度生成从 CPU 0 开始的连续 mask；其他 pid 返回 ESRCH；sched_setaffinity 未实现 |
| 218 | set_tid_address | ✅ | 每线程 clear-tid 地址；线程退出时清零并唤醒 joiner |
| 228 | clock_gettime | ✅ | REALTIME / MONOTONIC |
| 230 | clock_nanosleep | 🟨 | REALTIME / MONOTONIC；相对等待和 TIMER_ABSTIME；BOOTTIME/PROCESS_CPUTIME 报 EOPNOTSUPP，其他 clock/flags 报 EINVAL |
| 231 | exit_group | ✅ | |
| 257 | openat | 🟨 | dirfd 支持目录 fd 相对路径（`..` 拒绝）；O_EXCL/O_TRUNC/O_APPEND/O_CLOEXEC |
| 262 | newfstatat | 🟨 | AT_EMPTY_PATH；dirfd 相对路径同 openat |
| 273 | set_robust_list | ⭕ | 记录后返回 0（musl 启动路径） |
| 258 | mkdirat | ✅ | |
| 263 | unlinkat | ✅ | AT_REMOVEDIR 支持 |
| 264 | renameat | ✅ | |
| 269 | faccessat | 🟨 | 同 access |
| 292 | dup3 | ✅ | 仅接受 O_CLOEXEC flag |
| 293 | pipe2 | ✅ | **宿主匿名管道**（0.0.6 下沉）：真实阻塞读写、64 KiB 缓冲、fd 可跨 fork 继承；O_NONBLOCK 无效果（Linux 子集）；fstat = S_IFIFO\|0600 |
| 22 | pipe | ✅ | ≡ pipe2(flags=0)（musl pipe() 降级路径） |
| 56/57/58 | clone/fork/vfork | 🟨 | fork 使用用户态快照协议；线程类 clone 支持 pthread 所需 flags，`CLONE_DETACHED` 为兼容性 no-op。多线程 fork 返回 `EAGAIN`，worker exec 返回 `ENOSYS`。 |
| 280 | utimensat | 🟨 | **0.1.0 新增**：文件时间戳设置（AT_FDCWD 相对 / 绝对路径）；`SetFileTime` 落地。⚠ ctime 无 Windows 对应（不触碰）；`UTIME_NOW` 取当前时钟 |
| 62 | kill | 🟨 | 本进程 signal 进入 pending，handler 在 trap 安全点投递；外部 Windows 进程保留 SIGKILL/SIGTERM/signal 0 近似路径 |
| 200/234 | tkill/tgkill | 🟨 | 注册 guest tid 定向 pending；已退出 tid 返回 ESRCH |
| 131 | sigaltstack | 🟨 | 每线程备用栈，SA_ONSTACK 实际切换并恢复；在备用栈中禁止修改 |
| 219 | restart_syscall | ⭕ | 返回 EINTR；不实现完整 syscall restart 协议 |
| 232/233/291 | epoll_wait/epoll_ctl/epoll_create1 | 🟨 | level-triggered readiness，每实例最多 1024 个关注 fd；EPOLLET/EPOLLONESHOT 返回 EINVAL |
| 281 | epoll_pwait | 🟨 | level-triggered epoll、原子临时 mask、EINTR；恢复调用前 mask |
| 109/121/111 | setpgid/getpgid/getpgrp | 🟨 | 诚实近似（0.0.6）：pgid=sid=pid（单进程无会话）；setpgid 校验后返回 0 |
| 112/124 | setsid/getsid | 🟨 | 同上：返回 pid |
| 302 | prlimit64 | ⭕ | 上报 RLIM_INFINITY（无资源限制语义） |
| 318 | getrandom | ✅ | 上限 64MiB 防呆 |
| 332 | statx | 🟨 | 128B 布局，mask=STATX_BASIC_STATS；btime 恒 0 |

## 动态链接（0.0.4 新增能力）

- `PT_INTERP` 不再拒载：解析解释器路径，**仅接受 musl**（basename 前缀
  `ld-musl`），其余诚实拒绝（`UnsupportedInterp`）。
- 双映像装载：客户 ELF 与 `ld-musl` 各自装载；`AT_BASE`=解释器 bias、
  `AT_PHDR/AT_ENTRY/AT_EXECFN`=客户侧（与 Linux 内核 auxv 约定一致），
  入口跳解释器 `_dlstart`；重定位全部由 ld-musl 自身完成。
- 验收：`guest/bin/hello-dyn`（zig cc 动态 musl）在 `--soft-tls` 下端到端
  输出问候并干净退出（见 docs/DESIGN.md「动态加载」节）。

## 已知不做（NONGOALS，见 docs/NONGOALS.md）

完整异步信号、realtime queue、signalfd、job control、
完整 Unix-domain socket、SCM_RIGHTS、EPOLLET/EPOLLONESHOT、MAP_SHARED、
glibc 动态链接（非 musl interp 诚实拒绝）、32 位 / 其他架构、Go 运行时与非 Windows Host。

## 陷阱与热路径（0.1.0）

- **island trampoline（`--trap=auto` 默认）**：通过校验的 syscall 站点用
  5 字节 E9 跳转进附近 RX 岛页，岛内保存现场、切宿主栈、直调 dispatch——
  绕过内核异常往返。校验不过的站点（迁移指令 >3 字节 / 分支目标 /
  rip 相对窗口冲突）整图回退 VEH（混合模式，`island/veh` 计数见 run -v）。
- **UD2 + VEH（后备/真实故障）**：异常处理全程宿主栈（T2.4 red zone
  纪律）；裸 `syscall`（0F 05）#UD 作为漏 patch 点的兜底自愈。
- loader patch 为线性指令走查（最小长度解码器）——0.1.0 前的裸字节
  扫描会误伤指令内部字节（busybox ash makestrspace 现场，
  docs/plans/ash-ud1.md §7）。

## 诊断

- `vela doctor`：FSGSBASE、映射约定、trap 后端、fork 快照/地址空间债说明、guest 产物状态
- `VELA_LOG=1` / `-v`：strace 风格逐 syscall 日志（含 rip，stderr）；
  fork 打印 `copied/immutable KiB`；execve 打印 reserve debt（T4.5/T4.6）

## 0.1.4 等待、IO 与进程边界

readv 支持最多 1024 iovec；socket 消息及 owned IO 使用有界缓冲。接收前检查可写地址，mmap/mprotect 和 ELF 段权限参与校验。guest 内存不以 Rust 借用跨越等待。

socket accept/connect/recv/send、socketpair/pipe、poll/select/epoll、futex WAIT 和 wait4 可在等待时观察定向信号。SA_RESTART 只重放无超时 socket IO/accept 与 wait4；其他等待返回 EINTR。进程 SIGCHLD 在安全点检查子进程 handle 后生成，不要求先 wait4。

fork 继承 dispositions 和调用线程 mask，清空 child pending；exec 重置 caught handlers、frames 和 altstack，保留 ignored、mask 和 pending。任何 socket/socketpair/epoll fd 令 fork 在创建前返回 ENOSYS；其他 guest 线程存活时拒绝 exec。

stop/continue/realtime 语义返回 ENOSYS；不提供异步抢占、SA_SIGINFO、SCM_RIGHTS、ET/ONESHOT/嵌套 epoll。epoll watch 以注册 fd 和稳定资源 identity 为键；重复等待按 cursor 轮转。等待中的 fd 被关闭/复用不会把旧请求转交新资源。
