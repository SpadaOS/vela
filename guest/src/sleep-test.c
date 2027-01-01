#define _GNU_SOURCE
#include <errno.h>
#include <pthread.h>
#include <sched.h>
#include <signal.h>
#include <stdatomic.h>
#include <stdint.h>
#include <stdio.h>
#include <sys/syscall.h>
#include <time.h>
#include <unistd.h>

#define CHECK(condition) do { \
    if (!(condition)) { \
        fprintf(stderr, "sleep-test:%d: %s errno=%d\n", __LINE__, #condition, errno); \
        return 1; \
    } \
} while (0)

static volatile sig_atomic_t signals_seen;
static atomic_int ready;
static atomic_int done;
static atomic_int worker_failed;
static atomic_int target_tid;

static void on_signal(int signal_number)
{
    (void)signal_number;
    signals_seen++;
}

static void *interruptible_sleep(void *unused)
{
    (void)unused;
    struct timespec request = { .tv_sec = 2, .tv_nsec = 0 };
    struct timespec remaining = { .tv_sec = -1, .tv_nsec = -1 };
    atomic_store(&target_tid, (int)syscall(SYS_gettid));
    atomic_store(&ready, 1);

    errno = 0;
    long result = syscall(SYS_nanosleep, &request, &remaining);
    long long remaining_ns = (long long)remaining.tv_sec * 1_000_000_000LL
                           + remaining.tv_nsec;
    if (result != -1 || errno != EINTR || !signals_seen
        || remaining.tv_sec < 0 || remaining.tv_sec >= request.tv_sec
        || remaining.tv_nsec < 0 || remaining.tv_nsec >= 1_000_000_000L
        || remaining_ns <= 0 || remaining_ns >= 2_000_000_000LL) {
        atomic_store(&worker_failed, 1);
    }
    atomic_store(&done, 1);
    return 0;
}

int main(void)
{
    struct timespec zero = { .tv_sec = 0, .tv_nsec = 0 };
    struct timespec invalid = { .tv_sec = 0, .tv_nsec = 1_000_000_000L };
    struct timespec short_sleep = { .tv_sec = 0, .tv_nsec = 1 };
    errno = 0;
    CHECK(syscall(SYS_nanosleep, &invalid, 0) == -1 && errno == EINVAL);
    errno = 0;
    CHECK(syscall(SYS_nanosleep, (void *)1, 0) == -1 && errno == EFAULT);
    errno = 0;
    CHECK(syscall(SYS_nanosleep, &short_sleep, (void *)1) == -1
          && errno == EFAULT);
    CHECK(syscall(SYS_nanosleep, &zero, 0) == 0);
    CHECK(syscall(SYS_clock_nanosleep, CLOCK_MONOTONIC, 0, &zero, 0) == 0);
    errno = 0;
    CHECK(syscall(SYS_clock_nanosleep, CLOCK_MONOTONIC, 0, &short_sleep,
                  (void *)1) == -1 && errno == EFAULT);

    struct timespec past = { .tv_sec = 0, .tv_nsec = 0 };
    CHECK(syscall(SYS_clock_nanosleep, CLOCK_REALTIME, TIMER_ABSTIME,
                  &past, 0) == 0);
    errno = 0;
    CHECK(syscall(SYS_clock_nanosleep, CLOCK_MONOTONIC, 2, &zero, 0) == -1
          && errno == EINVAL);
    errno = 0;
    CHECK(syscall(SYS_clock_nanosleep, 9999, 0, &zero, 0) == -1
          && errno == EINVAL);
    errno = 0;
    CHECK(syscall(SYS_clock_nanosleep, CLOCK_BOOTTIME, 0, &zero, 0) == -1
          && errno == EOPNOTSUPP);

    struct timespec before, deadline, after;
    CHECK(clock_gettime(CLOCK_MONOTONIC, &before) == 0);
    deadline = before;
    deadline.tv_nsec += 40_000_000L;
    if (deadline.tv_nsec >= 1_000_000_000L) {
        deadline.tv_sec++;
        deadline.tv_nsec -= 1_000_000_000L;
    }
    CHECK(syscall(SYS_clock_nanosleep, CLOCK_MONOTONIC, TIMER_ABSTIME,
                  &deadline, 0) == 0);
    CHECK(clock_gettime(CLOCK_MONOTONIC, &after) == 0);
    long long elapsed_ns = (long long)(after.tv_sec - before.tv_sec)
                         * 1_000_000_000LL + after.tv_nsec - before.tv_nsec;
    CHECK(elapsed_ns >= 30_000_000LL && elapsed_ns < 1_000_000_000LL);

    struct sigaction action = { 0 };
    action.sa_handler = on_signal;
    action.sa_flags = SA_RESTART;
    sigemptyset(&action.sa_mask);
    CHECK(sigaction(SIGUSR1, &action, 0) == 0);
    pthread_t thread;
    CHECK(pthread_create(&thread, 0, interruptible_sleep, 0) == 0);
    while (!atomic_load(&ready))
        sched_yield();
    while (!atomic_load(&done)) {
        int tid = atomic_load(&target_tid);
        if (tid != 0) {
            long sent = syscall(SYS_tgkill, getpid(), tid, SIGUSR1);
            CHECK(sent == 0 || errno == ESRCH);
        }
        sched_yield();
    }
    CHECK(pthread_join(thread, 0) == 0);
    CHECK(!atomic_load(&worker_failed));
    puts("sleep-test ok: validation, relative/absolute deadlines, EINTR and remainder");
    return 0;
}
