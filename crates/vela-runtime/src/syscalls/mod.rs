//! Linux syscall dispatch for the platform-neutral runtime.

use crate::GuestProcess;
use vela_abi as abi;
use vela_sys::Host;

mod file;
mod mem;
mod proc;
mod signal;
mod socket;
mod time;

pub fn dispatch(proc: &mut GuestProcess, host: &dyn Host, nr: u64, a: [u64; 6]) -> i64 {
    match nr {
        abi::SYS_READ => file::sys_read(proc, host, a[0], a[1], a[2]),
        abi::SYS_WRITE => file::sys_write(proc, host, a[0], a[1], a[2]),
        abi::SYS_POLL => file::sys_poll(proc, host, a[0], a[1], a[2]),
        abi::SYS_PPOLL => file::sys_ppoll(proc, host, a),
        abi::SYS_SELECT => file::sys_select(proc, host, a),
        abi::SYS_PSELECT6 => file::sys_pselect6(proc, host, a),
        abi::SYS_WRITEV => file::sys_writev(proc, host, a[0], a[1], a[2]),
        abi::SYS_READV => file::sys_readv(proc, host, a[0], a[1], a[2]),
        abi::SYS_OPEN => file::sys_open(proc, host, a[0], a[1]),
        abi::SYS_OPENAT => file::sys_openat(proc, host, a),
        abi::SYS_CLOSE => file::sys_close(proc, host, a[0]),
        abi::SYS_LSEEK => file::sys_lseek(proc, host, a[0], a[1], a[2]),
        abi::SYS_STAT | abi::SYS_LSTAT => file::sys_stat(proc, host, a[0], a[1]),
        abi::SYS_FSTAT => file::sys_fstat(proc, host, a[0], a[1]),
        abi::SYS_NEWFSTATAT => file::sys_newfstatat(proc, host, a),
        abi::SYS_MMAP => mem::sys_mmap(proc, host, a),
        abi::SYS_MPROTECT => mem::sys_mprotect(proc, host, a[0], a[1], a[2]),
        abi::SYS_MUNMAP => mem::sys_munmap(proc, host, a[0], a[1]),
        abi::SYS_MSYNC => mem::sys_msync(proc, a[0], a[1]),
        abi::SYS_BRK => mem::sys_brk(proc, a[0]),
        abi::SYS_PIPE2 => file::sys_pipe2(proc, host, a[0], a[1]),
        abi::SYS_PIPE => file::sys_pipe2(proc, host, a[0], 0),
        abi::SYS_WAIT4 => proc::sys_wait4(a[0], a[1], a[2]),
        abi::SYS_KILL => signal::sys_kill(proc, a[0], a[1]),
        abi::SYS_TKILL => signal::sys_tgkill(proc, proc.pid as u64, a[0], a[1]),
        abi::SYS_TGKILL => signal::sys_tgkill(proc, a[0], a[1], a[2]),
        abi::SYS_GETPPID => proc::sys_getppid(proc),
        abi::SYS_GETPGRP | abi::SYS_GETPGID => proc.pid as i64,
        abi::SYS_SETPGID | abi::SYS_SETSID | abi::SYS_GETSID => proc.pid as i64,
        abi::SYS_UTIMENSAT => file::sys_utimensat(proc, host, a),
        abi::SYS_SYSINFO => file::sys_sysinfo(proc, host, a[0]),
        abi::SYS_FCHMOD => file::sys_fchmod(proc, host, a[0], a[1]),
        abi::SYS_READLINK | abi::SYS_READLINKAT => file::sys_readlinkat(0, a[0], a[1], a[2]),
        abi::SYS_FTRUNCATE => file::sys_ftruncate(proc, host, a[0], a[1]),
        abi::SYS_FCHOWN => file::sys_fchown(proc, a[0]),
        abi::SYS_FCHOWNAT => file::sys_fchown(proc, a[1]),
        abi::SYS_GETRLIMIT => file::sys_getrlimit(proc, a[1]),
        abi::SYS_SETRLIMIT => 0,
        abi::SYS_EXIT => proc::sys_exit(proc, host, a[0], false),
        abi::SYS_EXIT_GROUP => proc::sys_exit(proc, host, a[0], true),
        abi::SYS_UNAME => proc::sys_uname(proc, a[0]),
        abi::SYS_ARCH_PRCTL => proc::sys_arch_prctl(proc, host, a[0], a[1]),
        abi::SYS_GETRANDOM => proc::sys_getrandom(proc, host, a[0], a[1]),
        abi::SYS_GETPID => proc.pid as i64,
        abi::SYS_SCHED_YIELD => {
            std::thread::yield_now();
            0
        }
        abi::SYS_GETTID => host.current_tid() as i64,
        abi::SYS_GETUID | abi::SYS_GETEUID => proc.uid as i64,
        abi::SYS_GETGID | abi::SYS_GETEGID => proc.gid as i64,
        abi::SYS_GETCWD => file::sys_getcwd(proc, a[0], a[1]),
        abi::SYS_CHDIR => file::sys_chdir(proc, host, a[0]),
        abi::SYS_SET_TID_ADDRESS => proc::sys_set_tid_address(proc, host, a[0]),
        abi::SYS_SCHED_GETAFFINITY => proc::sys_sched_getaffinity(proc, host, a[0], a[1], a[2]),
        abi::SYS_FUTEX => proc::sys_futex(proc, host, a),
        abi::SYS_SET_ROBUST_LIST => 0,
        abi::SYS_CLOCK_GETTIME => time::sys_clock_gettime(proc, host, a[0], a[1]),
        abi::SYS_GETTIMEOFDAY => time::sys_gettimeofday(proc, host, a[0]),
        abi::SYS_GETDENTS64 => file::sys_getdents64(proc, host, a[0], a[1], a[2]),
        abi::SYS_FCNTL => file::sys_fcntl(proc, host, a[0], a[1], a[2]),
        abi::SYS_IOCTL => file::sys_ioctl(proc, host, a[0], a[1], a[2]),
        abi::SYS_PREAD64 => file::sys_pread64(proc, host, a[0], a[1], a[2], a[3]),
        abi::SYS_PWRITE64 => file::sys_pwrite64(proc, host, a[0], a[1], a[2], a[3]),
        abi::SYS_ACCESS => file::sys_access(proc, host, a[0], a[1]),
        abi::SYS_FACCESSAT => file::sys_faccessat(proc, host, a),
        abi::SYS_DUP => file::sys_dup(proc, host, a[0]),
        abi::SYS_DUP2 | abi::SYS_DUP3 => {
            file::sys_dup2(proc, host, a[0], a[1], a[2], nr == abi::SYS_DUP3)
        }
        abi::SYS_FSYNC | abi::SYS_FDATASYNC => {
            file::sys_fsync(proc, host, a[0], nr == abi::SYS_FDATASYNC)
        }
        abi::SYS_MKDIR => file::sys_mkdir(proc, host, abi::AT_FDCWD, a[0]),
        abi::SYS_MKDIRAT => file::sys_mkdir(proc, host, a[0] as u32 as i32, a[1]),
        abi::SYS_RMDIR => file::sys_unlink_path(proc, host, abi::AT_FDCWD, a[0], true),
        abi::SYS_UNLINK => file::sys_unlink_path(proc, host, abi::AT_FDCWD, a[0], false),
        abi::SYS_UNLINKAT => file::sys_unlink_path(
            proc,
            host,
            a[0] as u32 as i32,
            a[1],
            a[2] & abi::AT_REMOVEDIR != 0,
        ),
        abi::SYS_RENAME => file::sys_rename(proc, host, abi::AT_FDCWD, a[0], abi::AT_FDCWD, a[1]),
        abi::SYS_RENAMEAT => file::sys_rename(
            proc,
            host,
            a[0] as u32 as i32,
            a[1],
            a[2] as u32 as i32,
            a[3],
        ),
        abi::SYS_STATX => file::sys_statx(proc, host, a),
        abi::SYS_GETRUSAGE => file::sys_getrusage(proc, a[1]),
        abi::SYS_RT_SIGACTION => signal::sys_rt_sigaction(proc, a[0], a[1], a[2], a[3]),
        abi::SYS_RT_SIGPROCMASK => signal::sys_rt_sigprocmask(proc, a[0], a[1], a[2], a[3]),
        abi::SYS_RT_SIGRETURN => signal::sys_sigreturn(proc),
        abi::SYS_SIGALTSTACK => signal::sys_sigaltstack(proc, a[0], a[1]),
        abi::SYS_RESTART_SYSCALL => -(abi::EINTR as i64),
        abi::SYS_MADVISE => 0,
        abi::SYS_PRLIMIT64 => file::sys_prlimit64(proc, a[3]),
        abi::SYS_SOCKET => socket::sys_socket(proc, host, a[0], a[1], a[2]),
        abi::SYS_SOCKETPAIR => socket::sys_socketpair(proc, host, a[0], a[1], a[2], a[3]),
        abi::SYS_BIND => socket::sys_bind(proc, host, a[0], a[1], a[2]),
        abi::SYS_CONNECT => socket::sys_connect(proc, host, a[0], a[1], a[2]),
        abi::SYS_LISTEN => socket::sys_listen(proc, host, a[0], a[1]),
        abi::SYS_ACCEPT => socket::sys_accept(proc, host, a[0], a[1], a[2], 0),
        abi::SYS_ACCEPT4 => socket::sys_accept(proc, host, a[0], a[1], a[2], a[3]),
        abi::SYS_SHUTDOWN => socket::sys_shutdown(proc, host, a[0], a[1]),
        abi::SYS_SENDTO => socket::sys_sendto(proc, host, a),
        abi::SYS_RECVFROM => socket::sys_recvfrom(proc, host, a),
        abi::SYS_SENDMSG => socket::sys_sendmsg(proc, host, a[0], a[1], a[2]),
        abi::SYS_RECVMSG => socket::sys_recvmsg(proc, host, a[0], a[1], a[2]),
        abi::SYS_GETSOCKNAME => socket::sys_sockname(proc, host, a[0], a[1], a[2], false),
        abi::SYS_GETPEERNAME => socket::sys_sockname(proc, host, a[0], a[1], a[2], true),
        abi::SYS_SETSOCKOPT => socket::sys_setsockopt(proc, host, a),
        abi::SYS_GETSOCKOPT => socket::sys_getsockopt(proc, host, a),
        abi::SYS_EPOLL_CREATE1 => socket::sys_epoll_create1(proc, a[0]),
        abi::SYS_EPOLL_CTL => socket::sys_epoll_ctl(proc, a[1], a[0], a[2], a[3]),
        abi::SYS_EPOLL_WAIT => socket::sys_epoll_wait(proc, host, a[0], a[1], a[2], a[3]),
        abi::SYS_EPOLL_PWAIT => socket::sys_epoll_pwait(proc, host, a),
        _ => -(abi::ENOSYS as i64),
    }
}
