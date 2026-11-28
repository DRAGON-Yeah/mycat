# Mycat

跨平台桌面端多数据库管理工具（Phase 0 MVP + Redis / MongoDB Phase 1 MVP）。技术栈：**Tauri 2 + React + TypeScript + Rust**。

对标能力与分期见 [navicat-prd.md](./navicat-prd.md)；本迭代执行计划见 [.codebuddy/plans/phase0-desktop-mvp/](./.codebuddy/plans/phase0-desktop-mvp/)。

## 先决条件

| 工具 | 版本建议 |
| --- | --- |
| Node.js | 20+（当前开发机已验证 24.x） |
| npm | 随 Node 附带 |
| Rust | stable（`rustup` 安装） |
| 系统 | macOS：Xcode Command Line Tools / Xcode；Windows：MSVC Build Tools；Linux：见 [Tauri 文档](https://v2.tauri.app/start/prerequisites/) |

可选：Docker（用于本地 MySQL / PostgreSQL / Redis / MongoDB 验证）：

```bash
docker compose up -d
```

| 服务 | 主机端口 | 账号 |
| --- | --- | --- |
| MySQL | **3307**（避免与本机 3306 冲突） | `navicat` / `navicat`，库 `demo` |
| PostgreSQL | 5432 | `navicat` / `navicat`，库 `demo` |
| Redis | **6380**（避免与本机 6379 冲突） | 密码 `navicat`，DB `0`–`15` |
| MongoDB | **27018**（避免与本机 27017 冲突） | `navicat` / `navicat`（认证库 `admin`） |

## 快速开始

```bash
npm install
npm run tauri dev
```

生产构建：

```bash
npm run tauri build
```

仅前端 Vite：

```bash
npm run dev
```

## 脚本说明

| 脚本 | 作用 |
| --- | --- |
| `npm run dev` | 启动 Vite 前端 |
| `npm run build` | 类型检查 + 前端构建 |
| `npm run tauri` | Tauri CLI 入口 |
| `npm run tauri dev` | 桌面开发模式（推荐） |
| `npm run tauri build` | 打包桌面应用（当前平台） |
| `npm run build:mac` | macOS 通用包（Apple Silicon + Intel） |
| `npm run build:mac:arm` | macOS Apple Silicon 包 |
| `npm run build:mac:intel` | macOS Intel 包 |
| `npm run build:win` | Windows x64 安装包（需在 Windows 上执行） |
| `npm run version:sync` | 把 `package.json` 的版本同步到 Cargo / lock / Tauri 配置 |

## 版本号管理

版本号只在 **`package.json` 的 `version`** 字段维护，其他位置自动引用或同步：

| 位置 | 方式 |
| --- | --- |
| 前端 `APP_VERSION` | 直接 `import package.json` |
| `src-tauri/tauri.conf.json` | `"version": "../package.json"` 直接引用 |
| `src-tauri/Cargo.toml` / `Cargo.lock` | `npm run dev/build/tauri` 前由 `scripts/sync-version.mjs` 自动同步 |
| `package-lock.json` | 同上自动同步 |
| README 产物文件名 | 使用 `<version>` 占位 |

升级版本：

```bash
npm version patch   # 或 minor / major；会自动同步所有位置
# 也可以直接改 package.json 后执行：
npm run version:sync
```

## 打包发布

构建流程由 Tauri 驱动：`beforeBuildCommand` 会先执行 `npm run build`（`tsc` 类型检查 + Vite 构建到 `dist/`），随后编译 Rust 并生成安装包。配置见 [src-tauri/tauri.conf.json](./src-tauri/tauri.conf.json)，`bundle.targets` 为 `all`。

### 0. 一次性准备

```bash
npm install
rustup target add aarch64-apple-darwin x86_64-apple-darwin   # macOS 通用包所需
```

Windows 打包需在 Windows 机器上执行（MSVC 工具链 + WebView2 运行时），并安装对应 Rust target：

```bash
rustup target add x86_64-pc-windows-msvc
```

图标如需更新，准备 1024×1024 的 `app-icon.png` 后执行：

```bash
npm run tauri icon app-icon.png
```

### 1. macOS

```bash
npm run build:mac        # 通用包，推荐分发
npm run build:mac:arm    # 仅 Apple Silicon
npm run build:mac:intel  # 仅 Intel
```

产物（以通用包为例）：

```text
src-tauri/target/universal-apple-darwin/release/bundle/macos/Mycat.app
src-tauri/target/universal-apple-darwin/release/bundle/dmg/Mycat_<version>_universal.dmg
```

仅 Apple Silicon 时路径为 `src-tauri/target/aarch64-apple-darwin/release/bundle/`，Intel 为 `x86_64-apple-darwin`。

说明：

- 当前 `signingIdentity` 为 `-`（ad-hoc 签名），**未做 Apple 公证**。本机自用可直接打开；分发给他人时对方可能需要在「系统设置 → 隐私与安全性」中放行，或先执行 `xattr -dr com.apple.quarantine /Applications/Mycat.app`。
- 正式对外分发需替换为 Developer ID Application 证书，并配置公证（`APPLE_ID` / `APPLE_PASSWORD` / `APPLE_TEAM_ID` 环境变量后由 Tauri 自动 notarize）。

### 2. Windows

在 Windows 上执行：

```bash
npm run build:win
```

产物：

```text
src-tauri\target\x86_64-pc-windows-msvc\release\bundle\nsis\Mycat_<version>_x64-setup.exe
```

安装包为 NSIS、`currentUser` 安装模式，语言为简体中文 + English。

### 3. Linux

在对应发行版上执行（需先安装 Tauri 系统依赖）：

```bash
npm run tauri build
```

产物位于 `src-tauri/target/release/bundle/`（`appimage/`、`deb/`、`rpm/`）。

### 4. 只构建部分格式

```bash
npm run tauri build -- --bundles dmg              # 仅 macOS dmg
npm run tauri build -- --bundles app              # 仅 .app
npm run tauri build -- --bundles nsis             # 仅 Windows 安装器
npm run tauri build -- --bundles appimage,deb     # Linux
```

### 5. 发布前检查

```bash
cd src-tauri && cargo test --lib   # Rust 单元测试
npm run build                      # 类型检查 + 前端构建
```

再按 [docs/phase0-smoke.md](./docs/phase0-smoke.md)、[docs/redis-smoke.md](./docs/redis-smoke.md)、[docs/mongodb-smoke.md](./docs/mongodb-smoke.md) 对打包后的应用做一次手工烟测（SQL 连接、CSV 导入导出、Dump SQL、Redis 键空间、MongoDB 文档与命令控制台）。

### 常见问题

| 现象 | 处理 |
| --- | --- |
| `can't find crate for core` / target 缺失 | 补装对应 `rustup target add <triple>` |
| 通用包构建报缺少 `lipo` | 安装 Xcode Command Line Tools：`xcode-select --install` |
| 打包后白屏 | 确认 `npm run build` 单独可成功，且 `dist/` 已生成 |
| 想缩短构建时间 | 只打当前平台：`npm run tauri build`（不加 `--target`） |

## 首发引擎（Phase 0）

MySQL、PostgreSQL、SQLite。支持 SSL、SSH Tunnel（密码）、CSV 导入导出、Dump SQL、本地日志。

端到端手工烟测见 [docs/phase0-smoke.md](./docs/phase0-smoke.md)。自动化回归：

```bash
cd src-tauri && cargo test --lib
npm run build
```

## Redis（Phase 1 MVP）

支持 standalone Redis 6+：连接（密码 / ACL 用户名 / DB 编号 / SSL / SSH Tunnel）、键空间浏览（`SCAN` + glob pattern + 游标分页）、按类型查看（string / hash / list / set / zset / stream）、string 与 hash 编辑、TTL 设置、删除键、原生命令控制台。

端到端手工烟测见 [docs/redis-smoke.md](./docs/redis-smoke.md)。自动化回归：

```bash
docker compose up -d redis
MYCAT_REDIS_TEST=1 MYCAT_REDIS_PORT=6380 MYCAT_REDIS_PASSWORD=navicat cargo test --lib redis_
npm run build
```

> 本迭代不含 Cluster / Sentinel / Pub/Sub / 备份恢复，详见 `.codebuddy/plans/redis-support/tasks.md` 的 Backlog。

## MongoDB（Phase 1 MVP）

MongoDB 与 SQL 引擎、Redis 完全分开：连接（密码 / SSL / SSH Tunnel）、库与集合浏览、文档分页查询（JSON 筛选 / 排序）、文档插入 / 编辑 / 删除，以及 **MongoDB 原生命令控制台**（JSON 命令语法，不是 SQL）。

- 默认端口 `27017`；`数据库` 字段只作为默认库，**认证库固定为 `admin`**（与 Navicat / Atlas 默认一致），不会再因默认库不同导致 SCRAM 认证失败。
- 命令示例：`{ "find": "users", "filter": { "age": { "$gt": 18 } }, "limit": 20 }`、`{ "count": "users" }`、`show dbs`、`show collections`。
- SQL 控制台、查询页签、表/视图设计器对 MongoDB 连接不可用（界面会隐藏并给出提示）。

端到端手工烟测见 [docs/mongodb-smoke.md](./docs/mongodb-smoke.md)。自动化回归：

```bash
docker compose up -d mongodb
cd src-tauri
MYCAT_MONGO_TEST=1 MYCAT_MONGO_PORT=27018 \
  MYCAT_MONGO_USER=navicat MYCAT_MONGO_PASSWORD=navicat \
  cargo test --lib mongo_
cargo test --lib
cd .. && npm run build
```

> 暂不含 GridFS / 聚合管道可视化 / 副本集与分片管理。
