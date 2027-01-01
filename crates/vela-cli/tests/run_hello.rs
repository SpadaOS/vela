//! 集成验收（规格 9.2 / 9.3，Windows 专用）。
//! 每个用例只拉起一个 vela.exe 小进程 + 一颗 ~180 字节的 ELF，内存占用极小。

#![cfg(windows)]

use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};

static NEXT_TEST_DIR: AtomicU64 = AtomicU64::new(0);

struct TestDir(std::path::PathBuf);

impl TestDir {
    fn new(label: &str) -> Self {
        for _ in 0..128 {
            let id = NEXT_TEST_DIR.fetch_add(1, Ordering::Relaxed);
            let path =
                std::env::temp_dir().join(format!("vela-it-{label}-{}-{id}", std::process::id()));
            match std::fs::create_dir(&path) {
                Ok(()) => return Self(path),
                Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => continue,
                Err(error) => panic!("create test directory {}: {error}", path.display()),
            }
        }
        panic!("could not allocate a unique test directory for {label}");
    }

    fn path(&self) -> &std::path::Path {
        &self.0
    }
}

impl Drop for TestDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn generate_hello(path: &std::path::Path) {
    let gen = Command::new(env!("CARGO_BIN_EXE_vela-mkhello"))
        .arg(path)
        .output()
        .expect("spawn mkhello");
    assert!(gen.status.success(), "mkhello failed: {gen:?}");
}

fn generate_guest(name: &str, path: &std::path::Path) {
    let gen = Command::new(env!("CARGO_BIN_EXE_vela-mkguest"))
        .arg(name)
        .arg(path)
        .output()
        .expect("spawn mkguest");
    assert!(gen.status.success(), "mkguest {name} failed: {gen:?}");
}

fn vela() -> Command {
    Command::new(env!("CARGO_BIN_EXE_vela"))
}

#[test]
fn run_hello_prints_and_exits_zero() {
    let dir = TestDir::new("hello");
    let elf = dir.path().join("hello");
    generate_hello(&elf);

    let out = vela().arg("run").arg(&elf).output().expect("spawn vela");
    assert!(
        out.status.success(),
        "exit={:?} stderr={}",
        out.status.code(),
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(
        String::from_utf8_lossy(&out.stdout),
        "hello from linux elf\n"
    );
}

#[test]
fn verbose_log_goes_to_stderr() {
    let dir = TestDir::new("verbose-hello");
    let elf = dir.path().join("hello");
    generate_hello(&elf);
    let out = vela()
        .arg("run")
        .arg(&elf)
        .env("VELA_LOG", "1")
        .output()
        .expect("spawn vela");
    assert!(out.status.success());
    let err = String::from_utf8_lossy(&out.stderr);
    // strace 风格日志（PLAN T3.5）：name(args...) 与 name = ret
    assert!(err.contains("write("), "log missing: {err}");
    assert!(err.contains("= 21"), "log missing ret: {err}");
    assert!(err.contains("exit("), "log missing: {err}");
    // 客户 stdout 不被日志污染（规格 12）
    assert_eq!(
        String::from_utf8_lossy(&out.stdout),
        "hello from linux elf\n"
    );
}

#[test]
fn rejects_pe_binary() {
    let dir = TestDir::new("pe");
    let pe = dir.path().join("fake.exe");
    std::fs::write(&pe, b"MZ\x90\x00not an elf").unwrap();
    let out = vela().arg("run").arg(&pe).output().expect("spawn vela");
    assert_ne!(out.status.code(), Some(0));
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(err.contains("ELF"), "stderr={err}");
}

#[test]
fn missing_file_exits_127() {
    let out = vela()
        .arg("run")
        .arg("Z:/definitely/not/here.elf")
        .output()
        .expect("spawn vela");
    assert_eq!(out.status.code(), Some(127));
}

#[test]
fn version_and_help() {
    let v = vela().arg("--version").output().unwrap();
    // 动态断言：与 workspace 版本一致，升版不再破坏 CI
    assert_eq!(
        String::from_utf8_lossy(&v.stdout).trim(),
        concat!("vela ", env!("CARGO_PKG_VERSION"))
    );
    let h = vela().arg("--help").output().unwrap();
    assert!(String::from_utf8_lossy(&h.stdout).is_empty() || h.status.success());
    let help = String::from_utf8_lossy(&h.stderr);
    assert!(
        help.contains("K= 设为空值"),
        "--env empty-value help drifted: {help}"
    );
    assert!(
        help.contains("--env K 删除"),
        "--env deletion help drifted: {help}"
    );
}

#[test]
fn doctor_marks_soft_tls_as_an_explicit_choice() {
    let out = vela().arg("doctor").output().expect("spawn doctor");
    assert!(out.status.success());
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(
        stdout.contains("explicit --soft-tls emulates guest FS access"),
        "doctor soft-TLS wording drifted: {stdout}"
    );
}

/// 综合压测 guest：双段（RX+RW）加载 + brk/mmap/uname/getrandom/writev 全链路。
#[test]
fn run_torture_guest() {
    let dir = TestDir::new("torture");
    let elf = dir.path().join("torture");
    generate_guest("torture", &elf);

    let out = vela().arg("run").arg(&elf).output().expect("spawn vela");
    assert!(
        out.status.success(),
        "exit={:?} stderr={}",
        out.status.code(),
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(String::from_utf8_lossy(&out.stdout), "Linuxmmap 1g1 ok\n");
}

/// TLS guest：验证 arch_prctl(SET_FS) 后 FS 相对寻址真正生效（trampoline 路径）。
/// 仅在 CPU+OS 支持 FSGSBASE 时运行。
#[test]
fn run_tls_guest() {
    let dir = TestDir::new("tls");
    let elf = dir.path().join("tls");
    generate_guest("tls", &elf);

    let out = vela()
        .args(["run", "--soft-tls"])
        .arg(&elf)
        .output()
        .expect("spawn vela");
    assert!(
        out.status.success(),
        "exit={:?} stderr={}",
        out.status.code(),
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(String::from_utf8_lossy(&out.stdout), "mmap 1t1 ok\n");
}

/// musl 静态 PIE C hello（规格 8.2 加分项）。
/// 产物 guest/bin/hello-musl 由 zig cc 交叉编译（见 guest/README.md）。
///
/// 静态 musl 需要 TLS（arch_prctl SET_FS + FS 相对寻址），而 Vela 的 FS 切换
/// 依赖 CPU+OS 的 FSGSBASE 支持（见 docs/DESIGN.md「TLS/FS」）。在不支持的
/// 环境（典型：Hyper-V 虚拟机 CI runner）下 musl 无法运行，测试自动跳过；
/// v0 门禁仍是无需 TLS 的汇编 hello。
#[test]
fn run_musl_hello() {
    let elf = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../guest/bin/hello-musl");
    if !elf.exists() {
        eprintln!("skip: guest/bin/hello-musl not built (see guest/README.md)");
        return;
    }
    let mut last: Option<std::process::Output> = None;
    for attempt in 1..=3 {
        let out = vela()
            .args(["run", "--soft-tls"])
            .arg(&elf)
            .output()
            .expect("spawn vela");
        if out.status.success()
            && String::from_utf8_lossy(&out.stdout).starts_with("hello from musl")
        {
            return;
        }
        eprintln!("attempt {attempt} failed: {:?}", out.status.code());
        last = Some(out);
    }
    let out = last.expect("at least one attempt");
    panic!(
        "musl hello failed after 3 attempts: exit={:?} stderr={}",
        out.status.code(),
        String::from_utf8_lossy(&out.stderr)
    );
}

/// file-io guest（0.0.2 M1 出口）：musl C 程序验收
/// open/write/lseek/read/fstat/stat/fcntl/opendir(getdents64)/getcwd 全链路。
/// 产物 guest/bin/file-io 由 zig cc 交叉编译（见 guest/src/file-io.c 头注释）。
/// 使用 soft-TLS 和独立 root，不依赖 FSGSBASE 或宿主固定目录。
#[test]
fn run_file_io_guest() {
    let elf = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../guest/bin/file-io");
    if !elf.exists() {
        eprintln!("skip: guest/bin/file-io not built (see guest/src/file-io.c)");
        return;
    }
    let root = TestDir::new("file-io-root");
    std::fs::create_dir_all(root.path().join("mnt/c/Windows/Temp")).unwrap();
    let out = vela()
        .args(["run", "--soft-tls", "--root"])
        .arg(root.path())
        .arg(&elf)
        .output()
        .expect("spawn vela");
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(
        out.status.success(),
        "exit={:?} stdout={} stderr={}",
        out.status.code(),
        stdout,
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(stdout.starts_with("file-io all ok"), "stdout={stdout}");
}

#[test]
fn run_exec_and_fork_guests() {
    for (name, expected) in [
        ("fs-exec", "fs-exec ok: pipe-across-execve"),
        ("fork-test", "fork-test ok:"),
    ] {
        let elf = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../guest/bin")
            .join(name);
        if !elf.exists() {
            eprintln!("skip: {} not built", elf.display());
            continue;
        }
        let out = vela()
            .args(["run", "--soft-tls"])
            .arg(&elf)
            .output()
            .expect("spawn vela");
        assert!(out.status.success(), "{name}: {:?}", out.status.code());
        assert!(String::from_utf8_lossy(&out.stdout).contains(expected));
    }
}

#[test]
fn run_pipe_guests_end_to_end() {
    use std::process::Stdio;
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../guest/bin");
    let a_path = root.join("pipe-a");
    let b_path = root.join("pipe-b");
    if !a_path.exists() || !b_path.exists() {
        eprintln!("skip: pipe guests not built");
        return;
    }
    let mut a = vela()
        .args(["run", "--soft-tls"])
        .arg(&a_path)
        .stdout(Stdio::piped())
        .spawn()
        .expect("spawn pipe-a");
    let stdout = a.stdout.take().expect("pipe-a stdout");
    let out = vela()
        .args(["run", "--soft-tls"])
        .arg(&b_path)
        .stdin(stdout)
        .output()
        .expect("spawn pipe-b");
    assert!(a.wait().expect("wait pipe-a").success());
    assert!(
        out.status.success(),
        "stderr={}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(
        String::from_utf8_lossy(&out.stdout),
        "pipe-b ok: 29 bytes, 3 lines\n"
    );
}
