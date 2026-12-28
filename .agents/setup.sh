#!/usr/bin/env bash
# //! 云端 / 协作者开发环境初始化：幂等安装系统开发包、Rust 交叉目标、Cargo 工具、Android NDK 与 Git 钩子。
set -euo pipefail

repo_root="$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$repo_root"

# 1. Linux 系统开发依赖（仅在 Debian / Ubuntu 且有 apt-get 时执行）
if [[ "$(uname -s)" == Linux ]] && command -v apt-get >/dev/null 2>&1; then
  pkgs=(
    pkg-config libssl-dev cmake g++
    libx11-dev libxres-dev nlohmann-json3-dev
    ibus fonts-noto-core shellcheck
    libwayland-dev libxkbcommon-dev libdbus-1-dev
    gcc-mingw-w64-x86-64
  )

  sudo_cmd=()
  if [[ "$(id -u)" -ne 0 ]] && command -v sudo >/dev/null 2>&1; then
    sudo_cmd=(sudo)
  fi
  apt_updated=false

  # Fcitx5 要求 >= 5.1.8（Ubuntu 24.04 自带 5.1.7 不满足，且与 fcitx-libs-dev 互斥），按发行版版本择一安装。
  if ! dpkg -s libfcitx5core-dev >/dev/null 2>&1 && ! dpkg -s fcitx-libs-dev >/dev/null 2>&1; then
    fcitx5_ver="$(apt-cache policy libfcitx5core-dev 2>/dev/null | awk '/Candidate:/ { print $2; exit }')"
    if [[ -z "$fcitx5_ver" || "$fcitx5_ver" == "(none)" ]]; then
      "${sudo_cmd[@]}" apt-get update -qq
      apt_updated=true
      fcitx5_ver="$(apt-cache policy libfcitx5core-dev 2>/dev/null | awk '/Candidate:/ { print $2; exit }')"
    fi
    if [[ -n "$fcitx5_ver" && "$fcitx5_ver" != "(none)" ]] \
      && dpkg --compare-versions "$fcitx5_ver" ge 5.1.8; then
      pkgs+=(libfcitx5core-dev libfcitx5config-dev libfcitx5utils-dev fcitx5)
    else
      pkgs+=(fcitx-libs-dev)
    fi
  fi

  missing_pkgs=()
  for pkg in "${pkgs[@]}"; do
    if ! dpkg -s "$pkg" >/dev/null 2>&1; then
      missing_pkgs+=("$pkg")
    fi
  done

  if ((${#missing_pkgs[@]} > 0)); then
    if [[ "$apt_updated" == false ]]; then
      "${sudo_cmd[@]}" apt-get update -qq
    fi
    "${sudo_cmd[@]}" env DEBIAN_FRONTEND=noninteractive apt-get install -y --no-install-recommends "${missing_pkgs[@]}"
  fi
fi

# 2. Rust 工具链（rust-toolchain.toml）、交叉检查/构建目标与 CI 同版本 Cargo 工具
if command -v rustup >/dev/null 2>&1; then
  # 触发按 rust-toolchain.toml 同步工具链与 rustfmt / clippy 组件
  rustc --version >/dev/null

  installed_targets="$(rustup target list --installed)"
  for target in aarch64-apple-darwin x86_64-pc-windows-gnu aarch64-linux-android; do
    if ! grep -qxF "$target" <<<"$installed_targets"; then
      rustup target add "$target"
    fi
  done
fi

if command -v cargo >/dev/null 2>&1; then
  deny_ver="0.20.2"
  if ! command -v cargo-deny >/dev/null 2>&1 || [[ "$(cargo deny --version 2>/dev/null || true)" != *"$deny_ver"* ]]; then
    CARGO_INCREMENTAL=0 cargo install cargo-deny --version "$deny_ver" --locked
  fi

  ndk_tool_ver="4.1.2"
  if ! command -v cargo-ndk >/dev/null 2>&1 || [[ "$(cargo ndk --version 2>/dev/null || true)" != *"$ndk_tool_ver"* ]]; then
    CARGO_INCREMENTAL=0 cargo install cargo-ndk --version "$ndk_tool_ver" --locked
  fi
fi

# 3. Android SDK / NDK 与 Gradle 镜像（检测到 Android SDK 时执行）
android_sdk="${ANDROID_HOME:-${ANDROID_SDK_ROOT:-}}"
if [[ -z "$android_sdk" && -d /opt/android-sdk ]]; then
  android_sdk=/opt/android-sdk
fi

if [[ -n "$android_sdk" && -d "$android_sdk" ]]; then
  gradle_file="$repo_root/apps/android/app/build.gradle.kts"
  ndk_ver="$(sed -n 's/.*ndkVersion = "\([^"]*\)".*/\1/p' "$gradle_file" 2>/dev/null | head -n 1)"
  ndk_ver="${ndk_ver:-29.0.13599879}"
  compile_sdk="$(sed -n 's/.*compileSdk = \([0-9][0-9]*\).*/\1/p' "$gradle_file" 2>/dev/null | head -n 1)"
  compile_sdk="${compile_sdk:-36}"

  sdkmanager="$android_sdk/cmdline-tools/latest/bin/sdkmanager"
  sdk_pkgs=()
  [[ -d "$android_sdk/ndk/$ndk_ver" ]] || sdk_pkgs+=("ndk;$ndk_ver")
  [[ -d "$android_sdk/platforms/android-$compile_sdk" ]] || sdk_pkgs+=("platforms;android-$compile_sdk")

  if ((${#sdk_pkgs[@]} > 0)) && [[ -x "$sdkmanager" ]]; then
    set +o pipefail
    yes | "$sdkmanager" --sdk_root="$android_sdk" --install "${sdk_pkgs[@]}" >/dev/null
    rc="${PIPESTATUS[1]}"
    set -o pipefail
    if [[ "$rc" -ne 0 ]]; then
      echo "sdkmanager 安装失败（退出码 $rc）" >&2
      exit "$rc"
    fi
  fi

  printf 'sdk.dir=%s\n' "$android_sdk" > "$repo_root/apps/android/local.properties"

  # 非交互 shell 持久化 ANDROID_NDK_HOME，去掉 ~/.bashrc 中的非交互提前返回判断
  bashrc="$HOME/.bashrc"
  touch "$bashrc"
  sed -i '/case \$- in/,/esac/d' "$bashrc" 2>/dev/null || true
  ndk_export="export ANDROID_NDK_HOME=$android_sdk/ndk/$ndk_ver"
  grep -qxF "$ndk_export" "$bashrc" || echo "$ndk_export" >> "$bashrc"

  # 云端共享出口容易触发 Maven Central 429，改走 Google 官方镜像
  mkdir -p "$HOME/.gradle/init.d"
  cat > "$HOME/.gradle/init.d/maven-central-mirror.gradle" <<'GRADLE'
// Route Maven Central requests through Google's official mirror to avoid
// HTTP 429 rate-limiting on shared cloud egress IPs.
def mirrorUrl = "https://maven-central.storage-download.googleapis.com/maven2"

gradle.beforeSettings { settings ->
    settings.pluginManagement.repositories.all { repo ->
        if (repo instanceof MavenArtifactRepository && repo.url.toString().startsWith("https://repo.maven.apache.org/maven2")) {
            repo.url = mirrorUrl
        }
    }
    settings.dependencyResolutionManagement.repositories.all { repo ->
        if (repo instanceof MavenArtifactRepository && repo.url.toString().startsWith("https://repo.maven.apache.org/maven2")) {
            repo.url = mirrorUrl
        }
    }
}

gradle.settingsEvaluated { settings ->
    settings.pluginManagement.repositories.all { repo ->
        if (repo instanceof MavenArtifactRepository && repo.url.toString().startsWith("https://repo.maven.apache.org/maven2")) {
            repo.url = mirrorUrl
        }
    }
    settings.dependencyResolutionManagement.repositories.all { repo ->
        if (repo instanceof MavenArtifactRepository && repo.url.toString().startsWith("https://repo.maven.apache.org/maven2")) {
            repo.url = mirrorUrl
        }
    }
}

allprojects {
    buildscript {
        repositories.all { repo ->
            if (repo instanceof MavenArtifactRepository && repo.url.toString().startsWith("https://repo.maven.apache.org/maven2")) {
                repo.url = mirrorUrl
            }
        }
    }
    repositories.all { repo ->
        if (repo instanceof MavenArtifactRepository && repo.url.toString().startsWith("https://repo.maven.apache.org/maven2")) {
            repo.url = mirrorUrl
        }
    }
}
GRADLE
fi

# 4. 启用仓库 Git 钩子
git config core.hooksPath .githooks
