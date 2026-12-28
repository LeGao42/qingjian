#!/usr/bin/env bash
# //! Fork 专属增强回归验收脚本：每次同步上游 main 后执行，确认本分支的增强功能与安全门禁未回退。
set -euo pipefail

repo_root="$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$repo_root"

with_macos=false
while (($#)); do
  case "$1" in
    --with-macos) with_macos=true; shift ;;
    --help|-h)
      cat <<'USAGE'
用法：tools/verify-fork.sh [--with-macos]
  默认运行本 Fork 全部专属增强的定向单元测试与依赖安全门禁；
  --with-macos  额外对 apps/macos 执行 clippy 检查（Linux/Windows 需先装 aarch64-apple-darwin target）。
USAGE
      exit 0 ;;
    *) echo "未知参数：$1" >&2; exit 2 ;;
  esac
done

export CARGO_INCREMENTAL="${CARGO_INCREMENTAL:-0}"
export CARGO_PROFILE_DEV_DEBUG="${CARGO_PROFILE_DEV_DEBUG:-0}"
export CARGO_PROFILE_TEST_DEBUG="${CARGO_PROFILE_TEST_DEBUG:-0}"

step() {
  printf '\n==> %s\n' "$1"
}

# 防止过滤器写错或漏传 --features 导致静默跑出 0 条用例却返回成功。
run_tests_nonempty() {
  local tmp total
  tmp="$(mktemp)"
  if ! "$@" 2>&1 | tee "$tmp"; then
    rm -f "$tmp"
    exit 1
  fi
  total="$(awk '/^running [0-9]+ test/ { sum += $2 } END { print sum + 0 }' "$tmp")"
  rm -f "$tmp"
  if ((total == 0)); then
    echo "错误：命令未匹配到任何测试用例：$*" >&2
    exit 1
  fi
}

step "1/10 RustSec 豁免同步与 cargo-deny 检查"
audit_ignores="$(grep -oE 'RUSTSEC-[0-9]{4}-[0-9]{4}' .cargo/audit.toml | sort -u)"
deny_ignores="$(grep -oE 'RUSTSEC-[0-9]{4}-[0-9]{4}' deny.toml | sort -u)"
if [[ "$audit_ignores" != "$deny_ignores" ]]; then
  echo "deny.toml 与 .cargo/audit.toml 的 RustSec 豁免清单不一致" >&2
  diff <(printf '%s\n' "$audit_ignores") <(printf '%s\n' "$deny_ignores") >&2 || true
  exit 1
fi
if command -v cargo-deny >/dev/null 2>&1; then
  cargo deny check
else
  echo "跳过 cargo deny check（未安装 cargo-deny）"
fi

step "2/10 桌面候选窗摆位、四边避让、滞回锁宽与长译文折行"
run_tests_nonempty cargo test -p qingjian-platform --lib --locked placement
run_tests_nonempty cargo test -p qingjian-platform --lib --locked text_wrap
run_tests_nonempty cargo test -p qingjian-platform --lib --locked config::

step "3/10 液态玻璃主题、宽度滞回、差异细线与云联想微动效"
run_tests_nonempty cargo test -p qingjian-render --locked \
  --test material \
  --test width_constraint \
  --test diff \
  --test cloud_activity \
  --test overhang

step "4/10 在线词库订阅与知意上游直连模型源"
run_tests_nonempty cargo test -p qingjian-download --lib --locked subscriptions
run_tests_nonempty cargo test -p qingjian-download --lib --locked upstream

step "5/10 知意 v4 循环编码器与混合解码器"
run_tests_nonempty cargo test -p qingjian-neural --features zhiyi --lib --locked zhiyi

step "6/10 云服务预设、自适应思考强度与兼容性"
run_tests_nonempty cargo test -p qingjian-predict --locked

step "7/10 学习数据重置清理与短语互通"
run_tests_nonempty cargo test -p qingjian-learning --lib --locked cleanup
run_tests_nonempty cargo test -p qingjian-learning --lib --locked phrase_book

step "8/10 中英混输与英文长词两处编辑纠错"
run_tests_nonempty cargo test -p qingjian-core --lib --locked english_mix
run_tests_nonempty cargo test -p qingjian-core --lib --locked english::

step "9/10 移动端三段式连删加速与撤销"
run_tests_nonempty cargo test -p qingjian-mobile --lib --locked backspace

step "10/10 设置页（云预设 / 在线订阅 / 平台支持表同步）与 Linux 服务端"
run_tests_nonempty cargo test -p qingjian-settings --locked
run_tests_nonempty cargo test -p qingjian-linux-server --locked

if [[ "$with_macos" == true ]]; then
  step "附加：macOS 壳 Clippy 检查"
  if [[ "$(uname -s)" == Darwin ]]; then
    cargo clippy -p qingjian-macos --all-targets --locked -- -D warnings
  else
    onig="$PWD/target/darwin-check/onig"
    if [[ ! -f "$onig/oniguruma.pc" ]]; then
      mkdir -p "$onig/include"
      : > "$onig/include/oniguruma.h"
      printf 'prefix=%s\nincludedir=${prefix}/include\nName: oniguruma\nDescription: only for cargo check, never linked\nVersion: 6.9.9\nLibs: -lonig\nCflags: -I${includedir}\n' \
        "$onig" > "$onig/oniguruma.pc"
    fi
    PKG_CONFIG_PATH="$onig" PKG_CONFIG_ALLOW_CROSS=1 RUSTONIG_SYSTEM_LIBONIG=1 \
      cargo clippy --target aarch64-apple-darwin -p qingjian-macos --all-targets --locked -- -D warnings
  fi
fi

printf '\nFork 回归验收全部通过。\n'
