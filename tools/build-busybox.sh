#!/usr/bin/env bash
# busybox 静态子集构建（PLAN-0.0.5 M3）。
# 运行环境：msys2（make/gcc）+ zig（PATH）。产物 guest/bin/busybox。
# 构建树在 workspace 内（/d/... 形式路径可被 msys2 参数转换正确处理）。
set -euo pipefail

BB_VER=1.36.1
BB_SHA256=b8cc24c9574d809e7279c3be349795c5d5ceb6fdf19ca709f80cde50e47de314
WS="${GITHUB_WORKSPACE:-$(pwd)}"
# msys2：GITHUB_WORKSPACE 是 Windows 形式（D:\a\vela\vela），直接拼进 tar/mv
# 参数会被 msys2 转换搅坏（D\:\a\vela\vela），先显式转成 POSIX 形式
WS="$(cygpath -u "$WS")"
BB_SRC="$WS/.busybox-src"
BB_MARKER="$BB_SRC/.vela-source-sha256"

command -v make >/dev/null || { echo "make not in PATH"; exit 1; }
command -v gcc >/dev/null || { echo "gcc not in PATH (HOSTCC)"; exit 1; }
command -v zig >/dev/null || { echo "zig not in PATH"; exit 1; }
test "$(zig version)" = "0.13.0" || { echo "Zig 0.13.0 required" >&2; exit 1; }

# zig 命令行全是相对路径，排除 msys2 参数/环境变量转换的干扰面
export MSYS2_ARG_CONV_EXCL="*"
export MSYS2_ENV_CONV_EXCL="*"

if [ -d "$BB_SRC" ] && [ -f "$BB_MARKER" ] && [ "$(cat "$BB_MARKER")" = "$BB_SHA256" ]; then
  echo "using verified BusyBox source $BB_VER"
else
  rm -rf "$BB_SRC"
  curl -sSL -o /tmp/bb.tar.bz2 "https://busybox.net/downloads/busybox-$BB_VER.tar.bz2"
  actual="$(sha256sum /tmp/bb.tar.bz2 | awk '{print $1}')"
  if [ "$actual" != "$BB_SHA256" ]; then
    echo "FATAL: busybox checksum mismatch: $actual" >&2
    exit 1
  fi
  tar -xjf /tmp/bb.tar.bz2 -C "$WS"
  mv "$WS/busybox-$BB_VER" "$BB_SRC"
  printf '%s\n' "$BB_SHA256" > "$BB_MARKER"
fi
cd "$BB_SRC"

# 最小配置：allnoconfig（全部关闭）→ 白名单 applet + 静态。
# 0.0.6 M4 扩容：ash（job control/历史全关，MMU fork 路径）+ coreutils。
make -s allnoconfig HOSTCC=gcc </dev/null >/dev/null 2>&1
for f in ECHO LS CAT TRUE FALSE NPROC ENV PRINTF \
         ASH CP MV RM MKDIR RMDIR LN HEAD TAIL WC GREP SLEEP SEQ \
         XARGS TEST EXPR SORT UNIQ DATE DF DU BASENAME DIRNAME WHOAMI \
         FIND TAR GZIP GUNZIP WGET NC; do
  sed -i "s/^# CONFIG_${f} is not set/CONFIG_${f}=y/" .config
done
# TAR's implementation keeps the extraction callback in a feature-gated
# libarchive object. Enable the small feature set needed by `tar -cf` and by
# the long-option parser so the selected applet links consistently.
for f in LONG_OPTS FEATURE_TAR_LONG_OPTIONS FEATURE_TAR_CREATE FEATURE_TAR_TO_COMMAND FEATURE_GZIP_DECOMPRESS; do
  sed -i "s/^# CONFIG_${f} is not set/CONFIG_${f}=y/" .config
done
sed -i 's/^# CONFIG_STATIC is not set/CONFIG_STATIC=y/' .config
# 0.1.0 M3：applet 内建解析。guest 无 /bin 文件树（busybox 多调用二进制
# 无符号链接），宿主 PATH 是 Windows 形态——ash 必须经 applet 表直接
# 运行命令（PREFER_APPLETS + STANDALONE），`sh -c 'echo|wc'` 才可解析。
sed -i 's/^# CONFIG_FEATURE_PREFER_APPLETS is not set/CONFIG_FEATURE_PREFER_APPLETS=y/' .config
sed -i 's/^# CONFIG_FEATURE_SH_STANDALONE is not set/CONFIG_FEATURE_SH_STANDALONE=y/' .config
# STANDALONE 的 ash 经 bb_busybox_exec_path 重入 busybox 跑 applet，默认
# /proc/self/exe 在 vela 无 /proc——改指 /bin/busybox（CI --map /bin=guest/bin）。
sed -i 's|^CONFIG_BUSYBOX_EXEC_PATH=.*|CONFIG_BUSYBOX_EXEC_PATH="/bin/busybox"|' .config
grep -q 'CONFIG_BUSYBOX_EXEC_PATH="/bin/busybox"' .config || echo 'CONFIG_BUSYBOX_EXEC_PATH="/bin/busybox"' >> .config
# 固化 config（非交互应答全部默认）
make oldconfig HOSTCC=gcc </dev/null >/dev/null 2>&1

# 显式强制生成 include/autoconf.h（CI 主 make 会跳过生成规则，本地不复现）
rm -f include/autoconf.h
rm -rf include/config
make silentoldconfig HOSTCC=gcc </dev/null >/dev/null 2>&1
test -f include/autoconf.h || { echo "FATAL: include/autoconf.h not generated"; exit 1; }

# zig 0.13 Windows 下 -Wp,-MD,<depfile> 会瞬间 FileNotFound（zig 的 dep-file
# 缓存 bug，见 CI 二分日志：含 -Wp 必失败、去之立过）。CI 为一次性构建，
# 依赖追踪无意义：剥离 depfile 参数并禁用全部 fixdep 后处理（rule_cc_o_c
# 与 Kbuild.include 的 if_changed_dep 两处；宿主 gcc 工具链的 depfile 在
# Makefile.host 单独定义，但宿主工具已构建完成，同样禁用无害）。
sed -i 's/-Wp,-MD,\$(depfile) //' scripts/Makefile.lib
sed -i 's|scripts/basic/fixdep|: fixdep-disabled|' scripts/Makefile.build scripts/Kbuild.include
# T3.1（PLAN-0.1.0）：ash growjobtab 的 NULL 指针算术 UB——首次扩容时
# jobtab == NULL，`offset = jp - NULL` 非零进入 relocation 块，`NULL + len`
# 是 C UB；zig cc/LLVM 利用 UB 把该路径标 unreachable 并发射 ud1 陷阱
# （gcc 不利用此 UB，Linux 构建无恙——CI 现场证据 docs/plans/ash-ud1.md）。
# 修复：jq == NULL 时无指针可重定位，跳过 relocation 块。
sed -i 's/^\tif (offset) {/\tif (offset \&\& jq != NULL) {/' shell/ash.c
grep -q 'if (offset && jq != NULL) {' shell/ash.c || { echo "FATAL: growjobtab NULL guard patch failed"; exit 1; }
# printf's width/precision probe subtracts from a NULL pointer for formats
# without '*'. Zig exploits that undefined behavior and emits UD1 on ordinary
# formats such as %s. Keep the subtraction behind a non-NULL check.
sed -i 's/^\tif (have_width - 1 == have_prec)/\tif (have_width \&\& have_width - 1 == have_prec)/' coreutils/printf.c
grep -q 'if (have_width && have_width - 1 == have_prec)' coreutils/printf.c || { echo "FATAL: printf NULL guard patch failed"; exit 1; }
# BusyBox deliberately stores an unaligned ushort on x86. Use the equivalent
# byte copy so Zig's alignment sanitizer does not abort real gzip workloads.
sed -i 's/ush \*dst16 = (void\*) dst;/\/\* byte copy permits an unaligned destination \*\//; s/\*dst16 = w; \/\* unaligned LSB 16-bit store \*\//memcpy(dst, \&w, sizeof(w));/' archival/gzip.c
grep -q 'memcpy(dst, &w, sizeof(w));' archival/gzip.c || { echo "FATAL: gzip alignment patch failed"; exit 1; }
# Use BusyBox's portable memcpy helpers for decompression and other unaligned
# loads too; keep the sanitizer enabled so unrelated undefined behavior fails.
sed -i 's/^#if defined(i386) || defined(__x86_64__) || defined(__powerpc__)$/#if 0 \/\* Vela: portable unaligned access \*\//' include/platform.h
grep -q 'Vela: portable unaligned access' include/platform.h || { echo "FATAL: portable unaligned access patch failed"; exit 1; }
# zig 用 lld：GNU ld 专属链接参数（--sort-section/--sort-common/--warn-common/
# --verbose）不被支持，trylink 的 check_cc 探测在纯编译阶段无法发现，直接在
# 源头中和；CI 无 binutils，跳过 strip（未 strip 静态二进制对 vela 无影响）
sed -i 's|^SORT_SECTION=.*|SORT_SECTION=""|' scripts/trylink
sed -i 's|^SORT_COMMON=.*|SORT_COMMON=""|' scripts/trylink
sed -i 's|echo "-Wl,--warn-common -Wl,-Map,\$EXE.map -Wl,--verbose"|echo ""|' scripts/trylink
sed -i '/-Wl,--warn-common/d' scripts/trylink
sed -i '/-Wl,-Map,/d' scripts/trylink

# zig cc musl 默认静态；-fPIE -pie 生成 ET_DYN（vela 仅接受 PIE）。
# -j1：规避多 zig 进程共享缓存的 Windows 竞争；V=1：失败时日志有完整命令。
make V=1 -j1 SKIP_STRIP=y \
  CC="zig cc -target x86_64-linux-musl -fPIE -pie" \
  HOSTCC=gcc

file busybox || true
cp busybox "$WS/guest/bin/busybox"
echo "busybox built: $(ls -l "$WS/guest/bin/busybox")"
