# 编译 Guardian

## 前置

Rust 1.70+（stable）。

```bash
rustc --version
```

## 直接用 rustc 编译（无需 cargo）

本项目是**单文件、零依赖**，不需要 cargo：

```bash
rustc -O --edition 2018 -o guardian src/guardian.rs
```

### 交叉编译

| 目标 | 命令 |
|---|---|
| Windows x64 | `rustc -O --edition 2018 --target x86_64-pc-windows-gnu -o guardian.exe src/guardian.rs` |
| Linux x64 | `rustc -O --edition 2018 --target x86_64-unknown-linux-gnu -o guardian src/guardian.rs` |
| Linux ARM64 | `rustc -O --edition 2018 --target aarch64-unknown-linux-gnu -o guardian src/guardian.rs` |
| macOS x64 | `rustc -O --edition 2018 --target x86_64-apple-darwin -o guardian src/guardian.rs` |
| macOS ARM64 | `rustc -O --edition 2018 --target aarch64-apple-darwin -o guardian src/guardian.rs` |

需要先 `rustup target add <target>`。

> Windows 目标需要 MinGW 工具链（`rustup target add` 会自动装）。
> 若不想折腾交叉编译，把 `src/guardian.rs` 传到目标机器上用那里的 rustc 编译即可。

## 发布

```bash
rustc -O --edition 2018 -o guardian src/guardian.rs
strip guardian          # 可选，减小体积
```

建议至少提供这些构建：

- `guardian-windows-x64.exe`
- `guardian-linux-x64`
- `guardian-linux-aarch64`
- `guardian-macos-aarch64`

## 代码结构

单文件，按区块划分：

| 区块 | 内容 |
|---|---|
| 配置 | `Config` / `ProbeCfg` / `HealCfg` / `General`，INI 解析器 `parse_ini` |
| 运行时 | `Runtime` / `ProbeState`，原子计数 + 互斥锁 |
| 探针 | `run_probe` 分发到 http / tcp / disk / file / process / command |
| 自愈 | `heal_tick` 判定 + `run_shell` 执行 + `reset_heal_runs` 配额重置 |
| 告警 | `send_webhook`（POST JSON） |
| 取证 | `write_snapshot` 落盘现场快照 |
| 主循环 | 心跳采样 + 定期快照 + 自愈评估 |

## 设计要点

**为什么用 `first_fail_ms` 而不是 `last_ok_ms` 计时故障时长**
探针可能从未成功过（如服务本来就没起）。此时 `last_ok_ms = 0`，
若用 `now - last_ok_ms` 计算会得到一个巨大的值，导致自愈立刻触发。
`first_fail_ms` 记录的是"本次连续失败链的起点"，语义正确。

**为什么探针恢复要重置 `max_runs` 配额**
否则一次故障烧光 `max_runs` 后，后续每次故障都不再自愈——这在长期运行中很致命。

**为什么 STUCK 判定要独立于探测结果**
探针返回错误 = 服务层问题；探针线程本身超时未返回 = 系统层问题。
两者需要的处置完全不同：前者修服务，后者重启机器。

## 调试

开启调试日志（会输出自愈判定的每一步）：

```bash
GUARDIAN_DEBUG=1 ./guardian -c guardian.ini
```

单次诊断：

```bash
./guardian -c guardian.ini --once
```
