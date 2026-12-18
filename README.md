# Guardian

> 一个二进制 + 一份配置，帮你盯住自己的机器，坏了自动修，死了留证据。

[![License: MIT](https://img.shields.io/badge/License-MIT-green.svg)](LICENSE)
[![Platforms](https://img.shields.io/badge/platform-Windows%20%7C%20Linux%20%7C%20macOS-blue.svg)]()
[![Rust](https://img.shields.io/badge/rust-stable-orange.svg)](src/guardian.rs)

盯 · 修 · 证。

## 解决什么问题

你有一台一直开着的机器：NAS、小服务器、软路由、树莓派、家里那台不关机的旧电脑。
某天它"半死"了——进程还在、服务不响应、或者整机冻住。你不在家，等发现时已过六小时。

Guardian 做三件事：

1. **盯** — 按配置持续探测：http / tcp / 进程 / 磁盘 / 文件 / 命令
2. **修** — 连续失败超阈值，自动执行你指定的修复命令
3. **证** — 故障前后留现场快照：内存、CPU、全部探针状态、完整进程与线程列表

第 3 点是关键。普通监控只说"挂了"。Guardian 告诉你**卡在哪一层**：
探针线程全部卡死 = 内核/调度层；探针正常但业务不响应 = 服务层。
这个区分决定你是该重启机器，还是该查代码。

## 特性

- 单二进制，零运行时依赖，Rust 编写
- 跨平台：Windows / Linux / macOS，x86_64 与 ARM64
- 配置驱动：加探针、改阈值无需重新编译
- 六种探针：http / tcp / process / disk / file / command
- 卡死检测（STUCK）：区分"挂了"和"冻了"
- 分级自愈：每个探针独立 delay / cooldown / max_runs，探针恢复后自动重置配额
- Webhook 告警：失败与恢复都推送，可对接飞书 / 钉钉 / Slack
- 现场取证：故障前后自动落盘快照，保留最近 50 份
- 心跳日志：定时记录内存 / CPU / 全部探针状态，日志自动轮转
- 空载内存占用几 MB

## 快速开始

```bash
cp guardian.example.ini guardian.ini
# 改几行：至少填一个 [[probe]]
./guardian -c guardian.ini --once    # 先诊断，全 OK 再往下
./guardian -c guardian.ini            # 常驻
```

安装：

```bash
sudo ./install-linux.sh              # Linux (systemd)
powershell -File install-win.ps1     # Windows (计划任务)
cp guardian.init /etc/init.d/guardian && /etc/init.d/guardian enable && /etc/init.d/guardian start
                                                # OpenWrt (procd)
```

## 配置示例

```ini
[general]
log_file     = ./data/guardian.log
snapshot_dir = ./data/snapshots

[[probe]]
name         = my-api
type         = http
url          = http://127.0.0.1:3000/healthz
expect_status = 200
interval_sec = 10
fail_threshold = 3

[[heal]]
probe        = my-api
delay_sec    = 60
cooldown_sec = 600
max_runs     = 5
command      = systemctl restart my-api
```

## 探针类型

| 类型 | 关键配置 | 用途 |
|---|---|---|
| `http` | url, expect_status | Web 服务 / API 健康检查 |
| `tcp` | host, port | 数据库、Redis、SSH 端口存活 |
| `process` | command | 某程序还在不在 |
| `disk` | path | 磁盘还能不能真写进去（坏道会挂在这） |
| `file` | path | 目录 / 文件还在不在 |
| `command` | command | 任意判断：温度、占用率、剩余空间 |

**建议至少配一个 `disk` 探针。** 磁盘写失败是很多"整机半死"的真实根因，只看服务层会误判。

## 文档

- [快速上手](docs/QUICKSTART.md) — 5 分钟
- [完整文档](docs/README.md) — 全部配置项、故障排查手册

## 实战部署

Guardian 目前实际运行在：
- 一台 OpenWrt 软路由（ARM64）— 11 个探针，监控面板、DNS、SSH、容器、磁盘、温度
- 一台 Windows 常驻服务器 — 5 个探针，监控 API 服务、文件服务、守护进程、磁盘、内存

## 许可

MIT。个人使用免费。

## 安全说明

Guardian 只读系统状态 + 执行**你自己写在配置里**的命令，不含远程控制、不对外监听端口。
配置中的 `command` 以守护进程权限执行，请勿拼接外部输入。
