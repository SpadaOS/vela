//! vela：Windows 用户态 Linux x86_64 ELF 翻译运行时 CLI（规格 5.6）。
//!
//! 用法：
//!   vela run <linux-elf> [guest-args...]
//!   vela --version
//!   vela --help
//!
//! 退出码：客户 exit 的码；文件缺失 127；ELF 格式错误 1；CLI 用法错误 2。

mod fork;
mod guest_start;
mod wait;

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::sync::atomic::{AtomicPtr, Ordering};

use vela_loader as loader;
use vela_runtime::{write_guest, GuestProcess, InterpImage};
#[cfg(windows)]
use vela_sys::{GuestThreadContext, Host, HostMem, HostProc, HostTid, HostTrap, TrapFrame};

#[cfg(target_os = "linux")]
use vela_sys::linux_dev::LinuxDevHost;
#[cfg(windows)]
use vela_sys::windows::{set_console_utf8, WindowsHost};

#[cfg(windows)]
type PlatformHost = WindowsHost;
#[cfg(target_os = "linux")]
type PlatformHost = LinuxDevHost;

// 规格建议的映射提示基址（0x0000_4000_0000 附近空洞）；冲突时 host 回退让系统自选
const GUEST_HINT: u64 = 0x0000_4000_0000;

struct GuestState {
    proc: GuestProcess,
    host: PlatformHost,
    /// Initial executable identity used when a guest execve re-execs argv[0].
    exec_guest_path: String,
    exec_host_path: std::path::PathBuf,
    /// Old mappings are released on the first syscall after an exec context switch.
    exec_pending_release: Vec<vela_runtime::MemRange>,
    /// execve 重载时重建堆/栈所需（PLAN-0.0.4 T3.1）。
    stack_mb: u64,
    heap_mb: u64,
    /// soft-tls 开关（fork 子进程继承，0.0.6 M1）。
    soft_tls: bool,
    /// 存活子进程表（0.0.6 M1：pid → hProcess 常驻句柄，wait4/kill 用）。
    children: RefCell<BTreeMap<u32, isize>>,
    /// SIGCHLD 记账（0.1.0 T3.6）：已回收子进程计数。不投递 handler
    /// （NONGOALS）；ash 以 job control off 运行不依赖投递。
    sigchld_reaped: std::cell::Cell<u64>,
    /// 不可变区域 section 缓存（0.1.0 T4.1）：映像 X/R 段 + 岛页跨 fork
    /// 共享，首次填充后零拷贝复用。键 = 区间集合；mprotect 授 W 或
    /// execve 换图即失效。
    imm_cache: RefCell<Option<fork::ImmCache>>,
    /// 本次进程累计 fork 拷贝字节（copied_kib 观测，T4.6）。
    copied_bytes: std::cell::Cell<u64>,
    /// 陷阱后端选择（0.1.0 T2.6；execve 重载沿用）。
    trap: TrapBackend,
}

static GUEST: AtomicPtr<vela_runtime::ProcessShared<GuestState>> =
    AtomicPtr::new(std::ptr::null_mut());
static NEXT_GUEST_TID: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(1);
/// Serialize non-blocking trap work across native guest threads. Waiters do
/// not hold this guard, so futex/poll/pipe operations can make progress.
static CONSOLE_STOP: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Ctrl+C 清理回调（T5.3）：终止全部存活客户子进程（控制台进程组近似）。
fn on_console_ctrl() {
    CONSOLE_STOP.store(true, Ordering::Release);
}

/// execve 地址空间债（T4.5）：Reserve 块解除登记但不释放的累计字节。
/// 本进程内可观测（-v 日志）；进程退出由 OS 回收。
static EXECVE_LEAK: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// Start a Linux pthread-shaped clone.  The native host thread resumes at the
/// instruction after the intercepted syscall with `rax == 0`, preserving the
/// guest stack and TLS arguments supplied by musl.
#[cfg(windows)]
fn do_thread_clone(st: &mut GuestState, args: &[u64; 6], frame: &TrapFrame) -> Result<u32, i64> {
    let flags = args[0];
    let required = vela_abi::CLONE_VM
        | vela_abi::CLONE_FS
        | vela_abi::CLONE_FILES
        | vela_abi::CLONE_SIGHAND
        | vela_abi::CLONE_THREAD
        | vela_abi::CLONE_SYSVSEM;
    if flags & !vela_abi::CLONE_THREAD_FLAGS != 0 || flags & required != required {
        return Err(-(vela_abi::EINVAL as i64));
    }
    let newsp = if args[1] == 0 {
        frame.regs.rsp
    } else {
        args[1]
    };
    if newsp < 8 || !st.proc.mem.contains(newsp - 8, 8) {
        return Err(-(vela_abi::EFAULT as i64));
    }
    for (ptr, enabled) in [
        (args[2], flags & vela_abi::CLONE_PARENT_SETTID != 0),
        (args[3], flags & vela_abi::CLONE_CHILD_CLEARTID != 0),
    ] {
        if enabled && (ptr == 0 || !st.proc.mem.contains(ptr, 4)) {
            return Err(-(vela_abi::EFAULT as i64));
        }
    }
    let tid = NEXT_GUEST_TID.fetch_add(1, Ordering::Relaxed);
    let tid = if tid == 0 {
        NEXT_GUEST_TID.fetch_add(1, Ordering::Relaxed)
    } else {
        tid
    };
    if flags & vela_abi::CLONE_PARENT_SETTID != 0 {
        write_guest(&st.proc, args[2], &tid.to_le_bytes()).map_err(|e| -(e as i64))?;
    }
    let mut regs = *frame.regs;
    regs.rip = frame.regs.rip + 2;
    regs.rcx = regs.rip;
    regs.rax = 0;
    regs.rsp = newsp;
    regs.r11 = frame.e_flags;
    let thread = vela_runtime::GuestThread::new(tid, None, args[4]);
    thread
        .signals
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .blocked = st.proc.signals.blocked;
    if flags & vela_abi::CLONE_CHILD_CLEARTID != 0 {
        thread.clear_tid.store(args[3], Ordering::Release);
    }
    st.proc.threads.insert(tid, thread);
    st.host
        .spawn_guest_thread(GuestThreadContext {
            tid: HostTid(tid as u64),
            entry: regs.rip,
            stack: newsp,
            tls: args[4],
            clear_tid: if flags & vela_abi::CLONE_CHILD_CLEARTID != 0 {
                args[3]
            } else {
                0
            },
            regs,
        })
        .map_err(|e| {
            st.proc.threads.remove(&tid);
            -(vela_runtime::host_err_to_errno(&e) as i64)
        })?;
    if logx::enabled() {
        eprintln!(
            "[vela] clone -> tid {tid}, stack {newsp:#x}, tls {:#x}",
            args[4]
        );
    }
    Ok(tid)
}

fn main() {
    logx::init();
    let code = real_main();
    std::process::exit(code);
}

fn real_main() -> i32 {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args.first().map(String::as_str) {
        None => {
            print_usage();
            2
        }
        Some("--help" | "-h") => {
            print_usage();
            0
        }
        Some("--version" | "-V") => {
            println!("vela {}", env!("CARGO_PKG_VERSION"));
            0
        }
        // fork 子进程入口（0.0.6 M1）：父 spawn 自身并透传全部原始参数，
        // 本分支在正常解析前拦截元数据句柄，随后按原路径重放（fs 表等）
        Some("--internal-fork") => {
            let h: isize = args.get(1).and_then(|s| s.parse().ok()).unwrap_or(0);
            if h == 0 {
                eprintln!("vela: --internal-fork requires a handle (internal use only)");
                return 2;
            }
            cmd_run(&args[2..], Some(h))
        }
        Some("run") => cmd_run(&args[1..], None),
        Some("doctor") => cmd_doctor(),
        Some(other) => {
            eprintln!("vela: unknown command '{other}'");
            print_usage();
            2
        }
    }
}

fn print_usage() {
    eprintln!("usage: vela run [options] <linux-elf> [guest-args...]");
    eprintln!("       vela --version");
    eprintln!("       vela --help");
    eprintln!("options:");
    eprintln!("  --root <dir>       把宿主目录挂为客户根（guest / = <dir>）");
    eprintln!("  --map <g>=<host>   追加前缀映射（可多次；无 --root 时默认 /mnt/c -> C:\\，有 --root 时仅根映射+显式项）");
    eprintln!(
        "  --env K=V          传递/覆盖环境变量；K= 设为空值，--env K 删除（默认继承宿主全部）"
    );
    eprintln!("  --uid <n> --gid <n>  客户 uid/gid（默认 1000）");
    eprintln!("  --interp <host-path> 动态链接解释器（默认：fs 映射解析 PT_INTERP 路径，");
    eprintln!("                       回退到 guest ELF 同目录下的同名文件）");
    eprintln!("  --stack-mb <n>     客户栈大小 MiB（默认 8，1-512）");
    eprintln!("  --heap-mb <n>      客户堆大小 MiB（默认 8，1-1024）");
    eprintln!("  -v                 syscall 日志到 stderr（或 VELA_LOG=1）");
    eprintln!("  --soft-tls         实验开关：FSGSBASE 缺失环境下软件模拟客户 fs 段");
    eprintln!("                     访问（诊断/CI 可用，性能不承诺）");
    eprintln!("  --trap=<backend>   陷阱后端：island|veh|auto（默认 auto = 岛页跳板，");
    eprintln!("                     校验不过的点位混合 VEH；veh = 0.0.6 行为）");
    eprintln!("env:   VELA_LOG=1 或 -v 打印 syscall 日志到 stderr");
}

/// 陷阱后端选择（PLAN-0.1.0 T2.6）。auto = 岛页优先、校验不过的点混合 VEH。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum TrapBackend {
    Auto,
    Veh,
    Island,
}

/// run 子命令的选项（解析自 elf 路径之前）。
struct RunOpts {
    verbose: bool,
    root: Option<String>,
    maps: Vec<String>,
    envs: Vec<String>,
    uid: Option<u32>,
    gid: Option<u32>,
    stack_mb: u64,
    heap_mb: u64,
    interp: Option<String>,
    soft_tls: bool,
    trap: TrapBackend,
}

fn cmd_run(rest: &[String], internal_fork: Option<isize>) -> i32 {
    let mut opts = RunOpts {
        verbose: false,
        root: None,
        maps: Vec::new(),
        envs: Vec::new(),
        uid: None,
        gid: None,
        stack_mb: 8,
        heap_mb: 8,
        interp: None,
        soft_tls: false,
        trap: TrapBackend::Auto,
    };
    let mut pos: Vec<String> = Vec::new();
    let mut i = 0;
    // 选项只在 elf 路径之前；elf 之后的参数全部透传给客户
    while i < rest.len() {
        let a = rest[i].as_str();
        match a {
            "-v" => opts.verbose = true,
            "--root" => {
                let Some(v) = rest.get(i + 1) else {
                    return usage_err("--root 需要参数");
                };
                opts.root = Some(v.clone());
                i += 1;
            }
            "--map" => {
                let Some(v) = rest.get(i + 1) else {
                    return usage_err("--map 需要参数");
                };
                opts.maps.push(v.clone());
                i += 1;
            }
            "--env" => {
                let Some(v) = rest.get(i + 1) else {
                    return usage_err("--env 需要参数");
                };
                opts.envs.push(v.clone());
                i += 1;
            }
            "--interp" => {
                let Some(v) = rest.get(i + 1) else {
                    return usage_err("--interp 需要参数");
                };
                opts.interp = Some(v.clone());
                i += 1;
            }
            "--soft-tls" => {
                opts.soft_tls = true;
            }
            a if a == "--trap" || a.starts_with("--trap=") => {
                // --trap=veh|island|auto 与 --trap veh|island|auto 两种形式
                let (v, consumed) = match a.split_once('=') {
                    Some((_, v)) => (v, false),
                    None => match rest.get(i + 1) {
                        Some(v) => (v.as_str(), true),
                        None => return usage_err("--trap 需要参数"),
                    },
                };
                opts.trap = match v {
                    "veh" => TrapBackend::Veh,
                    "island" => TrapBackend::Island,
                    "auto" => TrapBackend::Auto,
                    other => {
                        return usage_err(&format!("--trap 未知后端 '{other}'（veh|island|auto）"))
                    }
                };
                if consumed {
                    i += 1;
                }
            }
            "--uid" | "--gid" | "--stack-mb" | "--heap-mb" => {
                let Some(v) = rest.get(i + 1) else {
                    return usage_err(&format!("{a} 需要参数"));
                };
                let n: u64 = match v.parse() {
                    Ok(n) => n,
                    Err(_) => return usage_err(&format!("{a} 需要非负整数")),
                };
                match a {
                    "--uid" => opts.uid = Some(n as u32),
                    "--gid" => opts.gid = Some(n as u32),
                    "--stack-mb" => opts.stack_mb = n.clamp(1, 512),
                    "--heap-mb" => opts.heap_mb = n.clamp(1, 1024),
                    _ => unreachable!(),
                }
                i += 1;
            }
            s if s.starts_with('-') && s != "-" => {
                eprintln!("vela: unknown option '{s}'");
                print_usage();
                return 2;
            }
            _ => {
                // elf 路径：从这里开始全部是位置参数
                while i < rest.len() {
                    pos.push(rest[i].clone());
                    i += 1;
                }
                break;
            }
        }
        i += 1;
    }
    if opts.verbose {
        logx::enable();
    }
    if let Some(root) = &opts.root {
        if !std::path::Path::new(root).is_absolute() {
            return usage_err("--root requires an absolute host path");
        }
    }
    // fork 子进程分支（0.0.6 M1）：跳过 ELF 读/装载，直接从快照恢复现场
    if let Some(h) = internal_fork {
        #[cfg(windows)]
        return fork::internal_fork_main(&opts, h);
        #[cfg(not(windows))]
        {
            let _ = h;
            eprintln!("vela: guest execution is only supported on Windows in v0");
            return 1;
        }
    }
    let Some(elf) = pos.first() else {
        print_usage();
        return 2;
    };
    // 客户 argv[0] = 传入的 ELF 路径，其余为附加参数（规格 4）
    let guest_argv: Vec<String> = pos.clone();
    match run_elf(elf, &guest_argv, &opts) {
        Ok(never) => match never {},
        Err(code) => code,
    }
}

fn usage_err(msg: &str) -> i32 {
    eprintln!("vela: {msg}");
    print_usage();
    2
}

/// 解释器宿主路径解析（PLAN-0.0.4 T2.2）：
/// 1. --interp 显式指定（最高优先）；
/// 2. fs 映射翻译 PT_INTERP 客户路径（如 --map /lib=D:\musl\lib）；
/// 3. 回退：guest ELF 同目录下的同名文件（guest/bin/hello-dyn + ld-musl-*.so.1）。
fn resolve_interp(
    fs: &vela_fs::FsMap,
    gpath: &str,
    elf_path: &str,
    explicit: &Option<String>,
) -> std::path::PathBuf {
    if let Some(p) = explicit {
        return std::path::PathBuf::from(p);
    }
    if let Some(hp) = fs.translate(gpath) {
        if hp.exists() {
            return hp;
        }
    }
    let base = std::path::Path::new(elf_path)
        .parent()
        .unwrap_or(std::path::Path::new("."));
    let name = gpath.rsplit('/').next().unwrap_or(gpath);
    base.join(name)
}

/// execve 的可执行文件路径解析（PLAN-0.0.4 T3.1）。vela 把宿主目录挂为
/// guest 根，argv[0] 常为宿主风格路径，故按三种形态依次尝试：
/// 1. POSIX 绝对路径 → fs 翻译；
/// 2. POSIX 相对路径 → cwd 拼接后 fs 翻译；
/// 3. 宿主风格路径（含 \ 或 :，或不带 / 的相对宿主路径）→ 直接按宿主路径。
fn resolve_exec_path(proc: &GuestProcess, path: &str) -> Option<std::path::PathBuf> {
    let normalized = path.replace('\\', "/");
    if normalized.starts_with('/') {
        let t = proc.fs.translate(&normalized);
        if logx::enabled() {
            eprintln!("[vela] exec resolve: translate({normalized:?}) = {t:?}");
        }
        return t;
    }
    let g = format!("{}/{}", proc.cwd.trim_end_matches('/'), normalized);
    if let Some(hp) = proc.fs.translate(&g) {
        if hp.exists() {
            return Some(hp);
        }
    }
    None
}

/// execve(59) 的进程内重载（PLAN-0.0.4 T3.1）。vela 无 fork，重载是唯一
/// 诚实路径：新映像装载成功后，卸载全部旧客户内存（含映像/堆/栈/解释器）、
/// 关闭 CLOEXEC fd（管道等跨重载保留）、重建堆/栈/auxv，返回新入口与新栈。
/// 失败返回 -errno，客户继续运行原映像（与 Linux execve 失败语义一致）。
#[cfg(windows)]
fn read_exec_vector(
    proc: &GuestProcess,
    ptr: u64,
    total_bytes: &mut usize,
) -> Result<Vec<String>, i64> {
    let mut values = Vec::new();
    let mut cursor = ptr;
    for _ in 0..=guest_start::MAX_ARG_ENV_ENTRIES {
        let ent = vela_runtime::read_guest(proc, cursor, 8).map_err(|e| -(e as i64))?;
        let value_ptr = u64::from_le_bytes(ent.try_into().map_err(|_| -(vela_abi::EFAULT as i64))?);
        if value_ptr == 0 {
            return Ok(values);
        }
        if values.len() >= guest_start::MAX_ARG_ENV_ENTRIES {
            return Err(-(vela_abi::E2BIG as i64));
        }
        let value = vela_runtime::read_cstr(proc, value_ptr).map_err(|e| -(e as i64))?;
        let value_bytes = value
            .len()
            .checked_add(1)
            .ok_or(-(vela_abi::E2BIG as i64))?;
        *total_bytes = total_bytes
            .checked_add(value_bytes)
            .ok_or(-(vela_abi::E2BIG as i64))?;
        if *total_bytes > guest_start::MAX_ARG_ENV_BYTES {
            return Err(-(vela_abi::E2BIG as i64));
        }
        values.push(value);
        cursor = cursor.checked_add(8).ok_or(-(vela_abi::EFAULT as i64))?;
    }
    Err(-(vela_abi::E2BIG as i64))
}

#[cfg(windows)]
fn do_execve(st: &mut GuestState, args: &[u64; 6]) -> Result<(u64, u64), i64> {
    let (path_ptr, argv_ptr, envp_ptr) = (args[0], args[1], args[2]);
    let err = |e: i32| -> i64 { -(e as i64) };

    // 1. 路径与参数读取（旧映像仍完整可读）
    let path = vela_runtime::read_cstr(&st.proc, path_ptr).map_err(err)?;
    if logx::enabled() {
        eprintln!("[vela] execve path: {path:?}");
    }
    let mut exec_string_bytes = 0usize;
    let mut argv = read_exec_vector(&st.proc, argv_ptr, &mut exec_string_bytes)?;
    if argv.is_empty() {
        argv.push(path.clone());
    }
    let envp = read_exec_vector(&st.proc, envp_ptr, &mut exec_string_bytes)?;

    // 2. 路径解析：绝对走 fs 翻译；POSIX 相对按 cwd 拼接；argv[0] 为
    //    宿主风格路径（vela 常见用法）时直接按宿主路径接受
    let host_path = if path == st.exec_guest_path && !st.exec_host_path.as_os_str().is_empty() {
        st.exec_host_path.clone()
    } else {
        resolve_exec_path(&st.proc, &path).ok_or(err(vela_abi::ENOENT))?
    };

    // 3. 读文件 + 装载新映像（失败即 execve 失败，旧映像不动）
    let bytes = std::fs::read(&host_path).map_err(|_| err(vela_abi::ENOENT))?;
    let info = loader::parse(&bytes).map_err(|_| err(vela_abi::ENOEXEC))?;
    let mut img = loader::load(&bytes, &st.host, 0).map_err(|_| err(vela_abi::ENOEXEC))?;
    if let Some(gipath) = &info.interp {
        // 解释器：fs 翻译优先，回退到新映像宿主目录下的同名文件
        let ipath = st
            .proc
            .fs
            .translate(gipath)
            .or_else(|| {
                let name = gipath.rsplit('/').next()?;
                host_path.parent()?.join(name).into()
            })
            .ok_or(err(vela_abi::ENOENT))?;
        let ibytes = std::fs::read(&ipath).map_err(|_| err(vela_abi::ENOENT))?;
        let iimg = loader::load(&ibytes, &st.host, 0).map_err(|_| err(vela_abi::ENOEXEC))?;
        // 解释器 syscall sites 并入主映像清单（build_islands_for 统一处理）
        img.syscall_sites.extend(iimg.syscall_sites.iter().copied());
        img.interp = Some(InterpImage {
            bias: iimg.bias,
            segments: iimg.segments,
            entry: iimg.entry,
            span: iimg.span,
            exec_ranges: iimg.exec_ranges,
            syscall_sites: iimg.syscall_sites,
        });
    }

    // 4. 卸载旧客户地址空间（新映像仍在 host 内存中，不受影响；
    //    exec-range 表由第 7 步 replace 原地重注册覆盖）
    let old: Vec<vela_runtime::MemRange> = st.proc.mem.ranges.values().copied().collect();
    st.exec_pending_release = old;
    st.proc.mem = vela_runtime::mem::MemRegistry::default();
    st.proc.heap = None;

    // 5. CLOEXEC fd 关闭（管道等跨重载保留，T3.2）
    let _ = st.proc.fds.close_cloexec(&st.host);

    // 6a. 新映像建岛（T2.6/T2.7）：旧岛地址空间随旧映像泄漏（T4.5 计债）
    let island_ranges = build_islands_for(&st.host, &img, st.trap);

    // 6. 换上新映像 + 重建堆/栈/auxv
    st.proc.load = img;
    st.proc.prot_ledger.clear();
    st.proc.mem.add(st.proc.load.span);
    if let Some(i) = &st.proc.load.interp {
        st.proc.mem.add(i.span);
    }
    for (s, e) in island_ranges {
        st.proc
            .mem
            .add(vela_runtime::mem::MemRange::island(s, e - s));
    }
    st.proc
        .init_heap(&st.host, 0, st.heap_mb * 1024 * 1024)
        .map_err(|_| err(vela_abi::ENOMEM))?;
    let (rsp, stack_range) = guest_start::build_stack(
        &st.host,
        &st.proc.load,
        &argv,
        &envp,
        st.stack_mb,
        st.proc.uid,
        st.proc.gid,
    )
    .map_err(|_| err(vela_abi::ENOMEM))?;
    st.proc.mem.add(stack_range);

    // execve 清空线程指针：新程序需重新 arch_prctl(SET_FS)
    st.proc.fs_base = 0;
    st.proc.gs_base = 0;
    st.proc.fs_apply_pending = None;
    st.proc.signals.reset_for_exec();
    st.proc.signal_frames.clear();
    st.proc.signal_restore = None;
    st.proc.alt_stack = None;
    st.host.set_soft_tls_base(0);
    st.exec_guest_path = argv.first().cloned().unwrap_or_else(|| path.clone());
    st.exec_host_path = host_path;

    // 7. 原地重注册新可执行范围，返回新入口
    let mut ranges = st.proc.load.exec_ranges.clone();
    if let Some(i) = &st.proc.load.interp {
        ranges.extend(i.exec_ranges.iter().copied());
    }
    st.host.replace_exec_ranges(&ranges);
    let entry = match &st.proc.load.interp {
        Some(i) => i.entry,
        None => st.proc.load.entry,
    };
    Ok((entry, rsp))
}

#[cfg(windows)]
fn release_pending_exec(st: &mut GuestState) {
    if st.exec_pending_release.is_empty() {
        return;
    }
    let pending = std::mem::take(&mut st.exec_pending_release);
    let mut failed = 0u64;
    for r in pending {
        let result = match r.backing {
            vela_runtime::mem::MemBacking::FileView => unsafe {
                st.host.unmap_view(r.start as usize)
            },
            vela_runtime::mem::MemBacking::ForkSectionView => {
                st.host.unmap_section_view(r.start as usize)
            }
            vela_runtime::mem::MemBacking::Reserve => unsafe {
                usize::try_from(r.len)
                    .map_err(|_| vela_sys::HostError::Invalid)
                    .and_then(|len| st.host.unmap(r.start as usize, len))
            },
        };
        if let Err(error) = result {
            failed = failed.saturating_add(r.len);
            if logx::enabled() {
                eprintln!(
                    "[vela] execve release failed: kind={:?} backing={:?} start={:#x} len={} KiB host={error:?}",
                    r.kind,
                    r.backing,
                    r.start,
                    r.len / 1024
                );
            }
        }
    }
    if failed != 0 {
        const MAX_EXECVE_DEBT: u64 = 1 << 30;
        let _ = EXECVE_LEAK.try_update(Ordering::Relaxed, Ordering::Relaxed, |v| {
            Some(v.saturating_add(failed).min(MAX_EXECVE_DEBT))
        });
        if logx::enabled() {
            eprintln!(
                "[vela] execve release failed for {} KiB (debt cap {} KiB)",
                failed / 1024,
                MAX_EXECVE_DEBT / 1024
            );
        }
    }
    if logx::enabled() {
        eprintln!(
            "[vela] execve release debt: {} KiB",
            EXECVE_LEAK.load(Ordering::Relaxed) / 1024
        );
    }
}

/// 环境自检（PLAN-0.0.2 T4.3）：排障入口，报告宿主能力与常见问题。
fn cmd_doctor() -> i32 {
    println!("vela doctor");
    println!("  version      : {}", env!("CARGO_PKG_VERSION"));
    println!(
        "  host         : {} ({})",
        std::env::consts::OS,
        std::env::consts::ARCH
    );

    // TLS 能力：musl/glibc 等依赖 FS 的程序的硬前提
    #[cfg(windows)]
    {
        let fs_ok = vela_sys::windows::probe_fs_base_support();
        println!(
            "  FSGSBASE     : {}",
            if fs_ok {
                "available (guest TLS works)"
            } else {
                "UNAVAILABLE — TLS-dependent guests (musl/glibc) cannot run here"
            }
        );
        if !fs_ok {
            println!("                 (typical on Hyper-V / cloud VMs / VBS; see docs/DESIGN.md TLS/FS)");
        }
    }

    // 路径映射约定
    println!("  path mapping : no --root => /mnt/c -> C:\\; --root => root-only unless --map adds prefixes");

    // 陷阱后端（0.1.0 T2.6/T5.2）：island 为默认 auto 的首选，混合模式是预期形态
    println!(
        "  trap         : island trampoline supported (default --trap=auto; mixed island/veh expected)"
    );
    #[cfg(windows)]
    {
        let host = WindowsHost::new();
        println!("  thread backend: Windows native threads (CLONE_THREAD baseline)");
        println!("  futex backend : registered interruptible waiters (Host WaitOnAddress also available)");
        println!("  TLS mode      : hardware FS when available; explicit --soft-tls emulates guest FS access");
        println!("  observations  : this doctor process only; guest runtime counts require run -v");
        let (islands, veh) = host.island_veh_counts();
        println!(
            "  trap counts  : island sites={islands}, VEH sites={veh}, registered ranges={}",
            vela_sys::windows::guest_exec_range_count()
        );
        println!("  socket backend: socket2/Winsock nonblocking (TCP, UDP, AF_UNIX socketpair)");
        println!("  signal backend: trap safe-point delivery (basic dispositions/pending)");
        println!("  epoll         : level-triggered, max 1024 watches");
    }

    // fork / 地址空间债（0.1.0 T5.2；doctor 是独立进程，只报机制与观测方法）
    println!("  fork         : snapshot via shared sections; immutable image regions shared across forks (copied KiB visible with -v)");
    println!("  execve debt  : failed old-image releases plus a short pending handoff window; count with -v");

    // Ctrl+C（0.1.0 T5.3）
    println!("  ctrl+c       : kills the guest child tree (console-group approximation, not SIGINT semantics)");

    // 杀软提示（README 安全节）：进程内改可执行内存可能被拦截
    println!("  antivirus    : if guests are blocked, exclude vela.exe (Vela patches syscall in-process; no packing/obfuscation)");

    // guest 产物
    let executable_dir = std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(std::path::Path::to_path_buf));
    let guest_dir = executable_dir
        .as_ref()
        .map(|p| p.join("guest/bin"))
        .filter(|p| p.is_dir())
        .or_else(|| {
            std::env::current_dir()
                .ok()
                .map(|p| p.join("guest/bin"))
                .filter(|p| p.is_dir())
        });
    for g in [
        "hello",
        "hello-musl",
        "torture",
        "tls",
        "file-io",
        "bench",
        "pthread-test",
        "signal-test",
        "socket-test",
        "socket-edge-test",
        "epoll-test",
        "network-concurrency-test",
        "signal-wait-test",
        "signal-lifecycle-test",
        "busybox",
    ] {
        let p = guest_dir.as_ref().map(|p| p.join(g)).unwrap_or_default();
        let mark = if p.exists() {
            "ok"
        } else {
            "missing (generators: vela-mkhello/vela-mkguest, see guest/README.md)"
        };
        println!("  guest/bin/{g:<9} : {mark}");
    }

    // 内存资源
    println!("  limits       : --stack-mb/--heap-mb adjustable (default 8/8 MiB)");
    0
}

/// 组装客户环境块：默认继承宿主全部环境变量，再应用 --env（K=V 覆盖/追加，K= 设空，K 删除）。
fn build_envp(envs: &[String]) -> Vec<String> {
    build_envp_from(std::env::vars(), envs)
}

fn build_envp_from(
    base: impl IntoIterator<Item = (String, String)>,
    envs: &[String],
) -> Vec<String> {
    let mut list: Vec<(String, String)> = base.into_iter().collect();
    for e in envs {
        match e.split_once('=') {
            Some((k, v)) => {
                if let Some(slot) = list.iter_mut().find(|(ek, _)| ek == k) {
                    slot.1 = v.to_string();
                } else {
                    list.push((k.to_string(), v.to_string()));
                }
            }
            None => {
                // --env K（无 =）：删除
                list.retain(|(ek, _)| ek != e);
            }
        }
    }
    list.into_iter().map(|(k, v)| format!("{k}={v}")).collect()
}

#[cfg(test)]
mod env_tests {
    use super::build_envp_from;

    #[test]
    fn env_option_distinguishes_empty_values_from_deletion() {
        let base = vec![
            ("KEEP".to_string(), "old".to_string()),
            ("REMOVE".to_string(), "value".to_string()),
        ];
        let options = vec![
            "KEEP=new".to_string(),
            "EMPTY=".to_string(),
            "REMOVE".to_string(),
        ];

        let mut result = build_envp_from(base, &options);
        result.sort();
        assert_eq!(result, vec!["EMPTY=", "KEEP=new"]);
    }
}

/// 岛页跳板构建（PLAN-0.1.0 T2.1/T2.6）：--trap=veh 时跳过（保持 0.0.6
/// 行为）。主映像 + 解释器的全部 syscall site 一次建岛；通过校验的点改写
/// E9 进岛页，其余留 UD2+VEH（混合模式）。返回岛页区间（调用方登记进
/// MemRegistry——fork 快照经此原样传递，T2.7：子进程同 VA 映射，E9 有效）。
#[cfg(windows)]
fn build_islands_for(
    host: &PlatformHost,
    img: &vela_runtime::mem::LoadedImage,
    trap: TrapBackend,
) -> Vec<(u64, u64)> {
    if trap == TrapBackend::Veh {
        return Vec::new();
    }
    let mut sites = img.syscall_sites.clone();
    if let Some(i) = &img.interp {
        sites.extend(i.syscall_sites.iter().copied());
    }
    if sites.is_empty() {
        return Vec::new();
    }
    // 可执行段（分支目标扫描域）：主映像逐段 + 解释器 exec_ranges
    // （解释器 span 含 PROT_NONE 捐赠页，不可整体扫描）
    let mut segs: Vec<(u64, u64)> = img
        .segments
        .iter()
        .filter(|s| s.prot & 4 != 0)
        .map(|s| (s.vaddr, s.vaddr + s.mem_size))
        .collect();
    if let Some(i) = &img.interp {
        segs.extend(i.exec_ranges.iter().copied());
    }
    match host.build_islands(&sites, &segs) {
        Ok((ni, nv, ranges)) => {
            if logx::enabled() {
                eprintln!(
                    "[vela] island trampoline: {ni} sites → island, {nv} sites → VEH (mixed mode expected)"
                );
            }
            ranges
        }
        Err(e) => {
            eprintln!("[vela] island build failed: {e} (continuing with VEH backend)");
            Vec::new()
        }
    }
}

fn run_elf(
    elf_path: &str,
    guest_argv: &[String],
    opts: &RunOpts,
) -> Result<std::convert::Infallible, i32> {
    let bytes = match std::fs::read(elf_path) {
        Ok(b) => b,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            eprintln!("vela: cannot open '{elf_path}': No such file or directory");
            return Err(127);
        }
        Err(e) => {
            eprintln!("vela: cannot read '{elf_path}': {e}");
            return Err(1);
        }
    };

    #[cfg(windows)]
    set_console_utf8();

    // 提前探测 wrfsbase（FSGSBASE），避免在 VEH 分发链里嵌套注册处理器
    #[cfg(windows)]
    {
        use vela_sys::windows::probe_fs_base_support;
        if !probe_fs_base_support() && logx::enabled() {
            eprintln!("[vela] FSGSBASE 不可用：arch_prctl(SET_FS) 仅记录，客户 TLS 不可用");
        }
    }

    let host = PlatformHost::new();

    // 先解析：格式错误尽早失败，同时取 PT_INTERP 路径（PLAN-0.0.4 T2.1）
    let info = match loader::parse(&bytes) {
        Ok(i) => i,
        Err(e) => {
            eprintln!("vela: {elf_path}: {e}");
            return Err(1);
        }
    };

    let mut img = match loader::load(&bytes, &host, GUEST_HINT) {
        Ok(i) => i,
        Err(e) => {
            eprintln!("vela: {elf_path}: {e}");
            return Err(1);
        }
    };

    // 路径映射提前构建：解释器解析（T2.2）与客户运行共用同一张表
    if let Some(root) = &opts.root {
        if !std::path::Path::new(root).is_absolute() {
            eprintln!("vela: --root must be an absolute host path");
            return Err(2);
        }
    }
    let mut fs = opts
        .root
        .as_deref()
        .map(std::path::Path::new)
        .map(vela_fs::FsMap::root)
        .unwrap_or_else(vela_fs::FsMap::legacy);
    for m in &opts.maps {
        let Some((g, h)) = m.split_once('=') else {
            eprintln!("vela: --map 需要 <guest>=<host> 形式，得到 '{m}'");
            return Err(2);
        };
        if let Err(e) = fs.add(g, std::path::Path::new(h)) {
            eprintln!("vela: --map: {e}");
            return Err(2);
        }
    }

    // 动态链接（T2.2/T2.3）：vela 只负责装载解释器与构造 auxv，重定位
    // 全部交给 ld-musl 自身（它是完整的 ELF 加载器）。
    if let Some(gpath) = &info.interp {
        let ipath = resolve_interp(&fs, gpath, elf_path, &opts.interp);
        let ibytes = match std::fs::read(&ipath) {
            Ok(b) => b,
            Err(e) => {
                eprintln!("vela: cannot read interpreter '{}': {e}", ipath.display());
                eprintln!("vela: hint: use --interp <host-path> or --map /lib=<host-dir>");
                return Err(127);
            }
        };
        match loader::load(&ibytes, &host, 0) {
            Ok(iimg) => {
                if logx::enabled() {
                    eprintln!(
                        "[vela] interp {gpath} → {} base {:#x} entry {:#x}",
                        ipath.display(),
                        iimg.bias,
                        iimg.entry
                    );
                }
                img.interp = Some(InterpImage {
                    bias: iimg.bias,
                    segments: iimg.segments,
                    entry: iimg.entry,
                    span: iimg.span,
                    exec_ranges: iimg.exec_ranges,
                    syscall_sites: iimg.syscall_sites,
                });
            }
            Err(e) => {
                eprintln!("vela: interpreter {}: {e}", ipath.display());
                return Err(1);
            }
        }
    }

    // 岛页跳板（T2.6）：在 proc 建立前构建（映像内存已就位），区间随后登记
    let island_ranges = build_islands_for(&host, &img, opts.trap);

    let mut proc = GuestProcess::new(host.current_pid(), img);
    host.set_guest_tid(proc.pid);
    proc.tid = proc.pid;
    NEXT_GUEST_TID.store(proc.tid.saturating_add(1), Ordering::Relaxed);
    proc.attach_stdio(&host);
    proc.fs = fs;
    if opts.root.is_some() {
        proc.cwd = "/".to_string();
    }
    for (s, e) in island_ranges {
        proc.mem.add(vela_runtime::mem::MemRange::island(s, e - s));
    }
    if let Some(u) = opts.uid {
        proc.uid = u;
    }
    if let Some(g) = opts.gid {
        proc.gid = g;
    }
    // 堆是 brk 的后端，失败即无法继续（T3.4：warn-继续改为 fatal）
    if proc
        .init_heap(&host, 0, opts.heap_mb * 1024 * 1024)
        .is_err()
    {
        eprintln!("vela: heap init failed");
        return Err(1);
    }

    let envp = build_envp(&opts.envs);
    let (rsp, stack_range) = match guest_start::build_stack(
        &host,
        &proc.load,
        guest_argv,
        &envp,
        opts.stack_mb,
        proc.uid,
        proc.gid,
    ) {
        Ok(x) => x,
        Err(e) => {
            eprintln!("vela: stack setup failed: {e}");
            return Err(1);
        }
    };
    proc.mem.add(stack_range);

    // 入口语义（T2.3）：动态映像跳解释器入口（_dlstart），静态跳自身入口
    let entry = match &proc.load.interp {
        Some(i) => i.entry,
        None => proc.load.entry,
    };
    let mut exec_ranges = proc.load.exec_ranges.clone();
    if let Some(i) = &proc.load.interp {
        exec_ranges.extend(i.exec_ranges.iter().copied());
    }
    let heap_start = proc.heap.map(|h| h.start);

    #[cfg(windows)]
    {
        // --soft-tls：FSGSBASE 缺失环境的实验回退（PLAN-0.0.4 T4.1/T4.2）
        if opts.soft_tls {
            host.enable_soft_tls();
            eprintln!(
                "[vela] soft-tls enabled: fs-prefixed guest accesses will be emulated (slow; diagnostics/CI only)"
            );
        }
        let state = Box::new(GuestState {
            proc,
            host,
            exec_guest_path: guest_argv.first().cloned().unwrap_or_default(),
            exec_host_path: std::path::PathBuf::from(elf_path),
            exec_pending_release: Vec::new(),
            stack_mb: opts.stack_mb,
            heap_mb: opts.heap_mb,
            soft_tls: opts.soft_tls,
            children: std::cell::RefCell::new(BTreeMap::new()),
            sigchld_reaped: std::cell::Cell::new(0),
            imm_cache: RefCell::new(None),
            copied_bytes: std::cell::Cell::new(0),
            trap: opts.trap,
        });
        let ptr = Box::into_raw(Box::new(vela_runtime::ProcessShared::new(*state)));
        GUEST.store(ptr, Ordering::Relaxed);
        let guard = unsafe { &*ptr }.lock().unwrap_or_else(|p| p.into_inner());
        let st = &*guard;
        vela_sys::windows::prepare_veh_scratch();
        // Ctrl+C（T5.3）：控制台事件先杀客户子进程树，再走默认终止。
        // 诚实边界：控制台进程组近似，非 SIGINT handler 语义。
        vela_sys::windows::set_console_ctrl_callback(on_console_ctrl);
        let _ = vela_sys::windows::install_console_ctrl_handler();
        // exec-range 原地注册（T1.1）：初始装载与后续 execve 重载共用同一路径
        st.host.replace_exec_ranges(&exec_ranges);
        if let Err(e) = st.host.install_trap(trap) {
            eprintln!("vela: failed to install exception trap: {e}");
            return Err(1);
        }
        // 预切 FS：进入客户前把当前线程 FS 基址切到一张**已映射**的客户占位页，
        // 让内核从进程一开始就保存/恢复「客户侧」基址（消除还原为陈旧宿主值
        // 的可能）。占位页取堆前 4KiB（已 RW 且登记），初始全零——即便内核在
        // arch_prctl 之前发生一次 fs 解引用也只是读到 0，不会 AV；arch_prctl
        // (SET_FS) 后由 trampoline 切到真实 TLS 区。
        if st.host.fs_base_supported() {
            if let Some(hs) = heap_start {
                let _ = st.host.preset_fs_base(hs);
                // 强制内核按已预切的基址重建保存值：此后偶发还原的也是客户侧
                // 基址，而非线程创建时保存的 0（CI 实测的崩溃根源）。
                // 注意必须在 VEH 安装之后调用（commit stub 依赖 VEH 吸收 UD2）。
                st.host.commit_fs_base();
                if logx::enabled() {
                    eprintln!("[vela] fs preset → {hs:#x} (committed)");
                }
            }
        }
        // SAFETY: 客户映像、堆、栈均已映射且登记；本调用不返回
        let enter_host = st.host.clone();
        drop(guard);
        unsafe { enter_host.enter_guest(entry, rsp) }
    }
    #[cfg(not(windows))]
    {
        let _ = (entry, rsp, proc);
        eprintln!("vela: guest execution is only supported on Windows in v0 (loader/runtime 逻辑可在 linux dev 上测试)");
        Err(1)
    }
}

/// 陷阱 → dispatch 的桥接（规格 5.3 方法 C）。与客户同线程执行。
/// 0.1.0 T1.1：签名改为宿主无关的 TrapFrame（M2 岛页路径无 VEH 上下文）。
#[cfg(windows)]
unsafe extern "system" fn trap(nr: u64, args: &[u64; 6], frame: &mut TrapFrame) -> i64 {
    let p = GUEST.load(Ordering::Relaxed);
    if p.is_null() {
        return -(vela_abi::ENOSYS as i64);
    }
    // The allocation remains alive until process exit. All mutable access is
    // confined to a guard, including paths that release it to wait.
    unsafe { wait::run(&*p, nr, args, frame) }
}

#[cfg(windows)]
unsafe fn trap_locked(
    st: &mut GuestState,
    nr: u64,
    args: &[u64; 6],
    frame: &mut TrapFrame,
    result: Option<i64>,
    deliver: bool,
) -> i64 {
    release_pending_exec(st);
    let rip = frame.regs.rip;
    // soft-tls：同步客户 TLS 基址到模拟器（arch_prctl 记录后即生效）
    if logx::enabled() {
        if st.host.soft_tls_stub_hit() {
            eprintln!("[vela] stub HIT ✓");
        }
        // strace 风格：name(args...) + rip，便于与 Linux 侧 strace 对照及
        // 定位 ldso 启动期问题（M2 排障）
        eprintln!(
            "[vela] {}({:#x}, {:#x}, {:#x}, {:#x}, {:#x}, {:#x}) [nr={}, rip={:#x}]",
            vela_abi::syscall_name(nr),
            args[0],
            args[1],
            args[2],
            args[3],
            args[4],
            args[5],
            nr,
            rip
        );
    }
    let r = if let Some(value) = result {
        value
    } else if nr == vela_abi::SYS_EXECVE {
        if st.host.current_tid() != st.proc.pid || st.host.active_guest_threads() > 1 {
            -(vela_abi::ENOSYS as i64)
        } else {
            // execve（PLAN-0.0.4 T3.1）：进程内重载，属控制流操作，由 CLI 层
            // 编排（loader/栈构建在此 crate）；成功路径直接改写上下文返回。
            match do_execve(st, args) {
                Ok((entry, rsp)) => {
                    frame.regs.rax = 0;
                    frame.regs.rip = entry;
                    frame.regs.rsp = rsp;
                    if logx::enabled() {
                        eprintln!("[vela] execve → reloaded, entry {entry:#x} rsp {rsp:#x}");
                    }
                    return 0;
                }
                Err(e) => {
                    // T3.1：fork 子进程内 execve 失败必须可诊断（ash 管道现场）
                    if logx::enabled() {
                        eprintln!("[vela] execve failed: {e}");
                    }
                    e
                }
            }
        }
    } else if nr == vela_abi::SYS_FORK
        || nr == vela_abi::SYS_VFORK
        || (nr == vela_abi::SYS_CLONE
            && args[0] == fork::SIGCHLD_FLAGS
            && st.host.active_guest_threads() == 1)
    {
        if st.host.active_guest_threads() > 1 {
            frame.regs.rax = -(vela_abi::EAGAIN as i64) as u64;
            frame.regs.rcx = rip + 2;
            frame.regs.r11 = frame.e_flags;
            frame.regs.rip = rip + 2;
            return 0;
        }
        // fork（0.0.6 M1）：musl x86_64 fork() 走 SYS_FORK(57)；线程类
        // clone（CLONE_VM 等 flags）维持拒绝（单线程契约，NONGOALS）。
        match fork::do_fork(st, args, frame) {
            Ok(pid) => {
                // 模拟 syscall 副作用：父返回子 pid
                frame.regs.rax = pid as u64;
                frame.regs.rcx = rip + 2;
                frame.regs.r11 = frame.e_flags;
                frame.regs.rip = rip + 2;
                if logx::enabled() {
                    eprintln!("[vela] fork → child pid {pid}");
                }
                return 0;
            }
            Err(e) => e,
        }
    } else if nr == vela_abi::SYS_CLONE {
        match do_thread_clone(st, args, frame) {
            Ok(tid) => {
                frame.regs.rax = tid as u64;
                frame.regs.rcx = rip + 2;
                frame.regs.r11 = frame.e_flags;
                frame.regs.rip = rip + 2;
                return 0;
            }
            Err(e) => e,
        }
    } else if nr == vela_abi::SYS_WAIT4 {
        // wait4（0.0.6 M2）：真实等待子进程句柄（CLI 层持有 children 表）
        fork::do_wait4(st, args)
    } else if nr == vela_abi::SYS_KILL {
        // kill（0.0.6 M3）：SIGKILL/SIGTERM 终止 + sig 0 探测
        if args[0] as u32 == st.proc.pid || args[0] == 0 {
            vela_runtime::dispatch(&mut st.proc, &st.host, nr, *args)
        } else {
            fork::do_kill(st, args[0], args[1])
        }
    } else {
        vela_runtime::dispatch(&mut st.proc, &st.host, nr, *args)
    };
    // SET_FS updates proc.fs_base during this dispatch. Publish it before the
    // guest resumes so soft-tls can handle the next fs-prefixed instruction.
    if logx::enabled() {
        eprintln!(
            "[vela] {} = {r} ({:#x})",
            vela_abi::syscall_name(nr),
            r as u64
        );
    }
    // 模拟硬件 syscall 固定副作用：Rax=返回值、Rcx=返回地址、R11=RFLAGS、Rip+=2
    if nr == vela_abi::SYS_RT_SIGRETURN {
        if let Some(saved) = st.proc.signal_restore.take() {
            st.host.restore_signal_fp(frame, &saved.fp_state);
            *frame.regs = saved.regs;
            frame.e_flags = saved.e_flags;
            return 0;
        }
    }
    if deliver {
        st.proc.discard_ignored_signals();
        let directed = st
            .proc
            .thread_pending
            .get(&st.proc.tid)
            .copied()
            .unwrap_or(0);
        let pending = (st.proc.signals.pending | directed) & !st.proc.signals.blocked;
        if pending != 0 {
            let sig = pending.trailing_zeros() as u64 + 1;
            let disposition = st.proc.signals.dispositions[sig as usize - 1];
            if directed & (1 << (sig - 1)) != 0 {
                if let Some(bits) = st.proc.thread_pending.get_mut(&st.proc.tid) {
                    *bits &= !(1u64 << (sig - 1));
                }
            } else {
                st.proc.signals.pending &= !(1u64 << (sig - 1));
            }
            if disposition.handler == vela_abi::SIG_DFL {
                if sig != vela_abi::SIGCHLD as u64 && sig != vela_abi::SIGCONT as u64 {
                    st.host.process_exit(128 + sig as i32);
                }
            } else if disposition.handler > vela_abi::SIG_IGN {
                let mut saved = *frame.regs;
                saved.rax = r as u64;
                saved.rcx = rip + 2;
                saved.r11 = frame.e_flags;
                saved.rip = rip + 2;
                let restartable = matches!(
                    nr,
                    vela_abi::SYS_READ
                        | vela_abi::SYS_READV
                        | vela_abi::SYS_WRITE
                        | vela_abi::SYS_WRITEV
                        | vela_abi::SYS_SENDTO
                        | vela_abi::SYS_RECVFROM
                        | vela_abi::SYS_SENDMSG
                        | vela_abi::SYS_RECVMSG
                        | vela_abi::SYS_ACCEPT
                        | vela_abi::SYS_ACCEPT4
                        | vela_abi::SYS_WAIT4
                );
                let no_timeout = match st.proc.fds.get(args[0] as i32) {
                    Some(vela_runtime::GuestFd::Host(vela_sys::HostFile(
                        vela_sys::HostFileKind::Socket(socket),
                    ))) => socket.timeout_us(true) == 0 && socket.timeout_us(false) == 0,
                    _ => nr == vela_abi::SYS_WAIT4,
                };
                if r == -(vela_abi::EINTR as i64)
                    && restartable
                    && no_timeout
                    && disposition.flags & vela_abi::SA_RESTART != 0
                {
                    saved = *frame.regs;
                }
                let prior_mask = st.proc.signals.blocked;
                let prior_alt = st.proc.alt_stack;
                st.proc.signal_frames.push(vela_runtime::SignalFrame {
                    regs: saved,
                    e_flags: frame.e_flags,
                    blocked: st.proc.signals.blocked,
                    rsp: frame.regs.rsp,
                    fp_state: st.host.save_signal_fp(frame),
                    alt_stack: prior_alt,
                });
                st.proc.signals.blocked |= disposition.mask;
                if disposition.flags & vela_abi::SA_NODEFER == 0 {
                    st.proc.signals.blocked |= 1u64 << (sig - 1);
                }
                st.proc.signals.blocked &=
                    !((1u64 << (vela_abi::SIGKILL - 1)) | (1u64 << (vela_abi::SIGSTOP - 1)));
                let top = if disposition.flags & vela_abi::SA_ONSTACK != 0 {
                    match prior_alt {
                        Some((base, size, flags)) if flags & 1 == 0 => {
                            st.proc.alt_stack = Some((base, size, 1));
                            base.checked_add(size)
                        }
                        _ => Some(frame.regs.rsp),
                    }
                } else {
                    Some(frame.regs.rsp)
                };
                if let Some(new_rsp) = top
                    .and_then(|sp| sp.checked_sub(128))
                    .map(|sp| sp & !15)
                    .and_then(|sp| sp.checked_sub(8))
                {
                    let return_pc = if disposition.restorer != 0 {
                        disposition.restorer
                    } else {
                        rip + 2
                    };
                    if st.proc.can_access(disposition.handler, 1, 4)
                        && st.proc.can_access(return_pc, 1, 4)
                        && st.proc.can_access(new_rsp, 8, 2)
                        && vela_runtime::write_guest(&st.proc, new_rsp, &return_pc.to_le_bytes())
                            .is_ok()
                    {
                        frame.regs.rsp = new_rsp;
                        frame.regs.rip = disposition.handler;
                        frame.regs.rdi = sig;
                        frame.regs.rax = 0;
                        frame.regs.rcx = rip + 2;
                        frame.regs.r11 = frame.e_flags;
                        if disposition.flags & vela_abi::SA_RESETHAND != 0 {
                            st.proc.signals.dispositions[sig as usize - 1] =
                                vela_runtime::SignalDisposition::default();
                        }
                        return 0;
                    }
                }
                let _ = st.proc.signal_frames.pop();
                st.proc.signals.blocked = prior_mask;
                st.proc.alt_stack = prior_alt;
                st.proc.signals.pending |= 1u64 << (sig - 1);
                st.host.process_exit(128 + vela_abi::SIGSEGV as i32);
            }
        }
    }
    frame.regs.rax = r as u64;
    frame.regs.rcx = rip + 2;
    frame.regs.r11 = frame.e_flags;
    frame.regs.rip = rip + 2;
    // SET_FS：FS 切换必须在异常返回后的用户态完成（宿主机制会还原处理器内
    // 的旧基址），改跳 trampoline：wrfsbase r10（新基址）; jmp rcx（客户返回地址）。
    // 自愈：内核在某些转换路径会把用户 fs 基址恢复为旧值——每次 syscall 返回时
    // 校验当前基址，不一致就再跳一次 trampoline 重设（rdfsbase 一条指令的成本）。
    if let Some(v) = st.proc.fs_apply_pending.take() {
        if logx::enabled() {
            eprintln!("[vela] fs trampoline → {v:#x}");
        }
        frame.regs.r10 = v;
        frame.regs.rip = st.host.fs_trampoline_addr() as u64;
    } else if st.proc.fs_base != 0 {
        if let Some(cur) = st.host.read_fs_base() {
            if cur != st.proc.fs_base {
                if logx::enabled() {
                    eprintln!("[vela] fs heal: {cur:#x} → {:#x}", st.proc.fs_base);
                }
                frame.regs.r10 = st.proc.fs_base;
                frame.regs.rip = st.host.fs_trampoline_addr() as u64;
            }
        }
    }
    r
}

// 内联日志模块：VELA_LOG=1 或 -v 时向 stderr 打印（不污染客户 stdout，规格 12）
mod logx {
    use std::sync::atomic::{AtomicBool, Ordering};

    static VERBOSE: AtomicBool = AtomicBool::new(false);

    pub fn init() {
        if let Some(v) = std::env::var_os("VELA_LOG") {
            let on = !v.is_empty() && v != "0";
            VERBOSE.store(on, Ordering::Relaxed);
        }
    }

    pub fn enable() {
        VERBOSE.store(true, Ordering::Relaxed);
    }

    pub fn enabled() -> bool {
        VERBOSE.load(Ordering::Relaxed)
    }
}
