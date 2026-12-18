# Guardian · 通用主机/服务器自愈守护器

> 一个二进制 + 一份配置，帮你盯住自己的机器，坏了自动修，死了留证据。

---

## 它解决什么问题

你有一台一直开着的机器：NAS、小服务器、软路由、树莓派、家里那台不关机的旧电脑。
某天它"半死"了——进程还在、服务不响应、或者整机冻住。你不在家，等你发现时已经过了六小时。

Guardian 做三件事：

1. **盯** —— 按你的配置持续探测：http / tcp / 进程 / 磁盘 / 文件 / 命令
2. **修** —— 探测连续失败超阈值，自动执行你指定的修复命令（重启服务、重启容器……）
3. **证** —— 每次故障前后留一份现场快照：内存、CPU、所有探针状态、完整进程列表

第 3 点是关键。普通监控只告诉你"挂了"。Guardian 告诉你**卡在哪一层**：
探针线程全部卡死 = 内核/调度层问题；探针正常但业务不响应 = 服务层问题。
这个区分决定了你是该重启机器，还是该查代码。

---

## 特性

| | |
|---|---|
| 单二进制 | 零依赖，不装运行时，Rust 编写 |
| 跨平台 | Windows / Linux / macOS，x86_64 与 ARM64 |
| 配置驱动 | 加探针、改阈值不用重新编译 |
| 六种探针 | http / tcp / process / disk / file / command |
| 卡死检测 | 探针线程超时未刷新会标记 `stuck`，区分"挂了"和"冻了" |
| 分级自愈 | 每个探针独立配 delay / cooldown / max_runs，不会疯狂重启 |
| Webhook 告警 | 失败与恢复都推送，可对接飞书 / 钉钉 / Slack |
| 现场取证 | 故障前后自动落盘快照，保留最近 50 份 |
| 心跳日志 | 定时记录内存 / CPU / 全部探针状态，日志自动轮转 |
| 极低开销 | 空载内存占用几 MB |

---

## 快速开始

### 1. 拿到二进制

从 Releases 下载对应平台的 `guardian`（或 `guardian.exe`）。

### 2. 写配置

复制 `guardian.example.ini`，按需修改。最简单的版本：

```ini
[general]
data_dir       = ./data
log_file       = ./data/guardian.log
snapshot_dir   = ./data/snapshots

[[probe]]
name        = my-api
type        = http
url         = http://127.0.0.1:3000/healthz
expect_status = 200
interval_sec = 10

[[heal]]
probe        = my-api
delay_sec    = 60
command      = systemctl restart my-api
```

### 3. 先诊断一次

```bash
./guardian -c guardian.ini --once
```

输出应该长这样：

```
[OK]   my-api (1ms)
[FAIL] other (connect:connection timed out)
```

全 OK 再进下一步。有 FAIL 说明配置或目标本身有问题。

### 4. 常驻运行

Linux（systemd）：

```ini
# /etc/systemd/system/guardian.service
[Unit]
Description=Guardian Watchdog
After=network.target

[Service]
ExecStart=/opt/guardian/guardian -c /opt/guardian/guardian.ini
Restart=always
RestartSec=10

[Install]
WantedBy=multi-user.target
```

```bash
systemctl enable --now guardian
```

Windows（计划任务，SYSTEM 权限开机启动）：

```powershell
$dir = 'C:\ProgramData\guardian'
$action  = New-ScheduledTaskAction -Execute "$dir\guardian.exe" -Argument "-c $dir\guardian.ini" -WorkingDirectory $dir
$trigger = New-ScheduledTaskTrigger -AtStartup
$set = New-ScheduledTaskSettingsSet -RestartCount 999 -RestartInterval (New-TimeSpan -Minutes 1) -ExecutionTimeLimit ([TimeSpan]::Zero) -MultipleInstances IgnoreNew
$prin = New-ScheduledTaskPrincipal -UserId 'SYSTEM' -LogonType ServiceAccount -RunLevel Highest
Register-ScheduledTask -TaskName 'Guardian' -Action $action -Trigger $trigger -Settings $set -Principal $prin
Start-ScheduledTask -TaskName 'Guardian'
```

OpenWrt：见 `guardian.init`。

---

## 配置参考

### `[general]`

| 键 | 默认 | 说明 |
|---|---|---|
| `data_dir` | `./data` | 数据目录 |
| `log_file` | `./data/guardian.log` | 日志文件 |
| `snapshot_dir` | `./data/snapshots` | 快照目录 |
| `heartbeat_sec` | `60` | 心跳间隔（秒） |
| `snapshot_interval_sec` | `300` | 定期快照间隔（秒） |
| `log_max_mb` | `8` | 日志超过此大小轮转 |
| `webhook` | 空 | 告警 webhook URL，POST JSON `{title, message}` |
| `snapshot_on_fail` | `true` | 探针失败时是否立即落快照 |

### `[[probe]]`

所有键通用：

| 键 | 默认 | 说明 |
|---|---|---|
| `name` | 自动生成 | 探针名，自愈规则靠它引用 |
| `type` | `http` | `http`/`tcp`/`process`/`disk`/`file`/`command` |
| `timeout_ms` | `1500` | 超时毫秒 |
| `interval_sec` | `5` | 探测间隔秒 |
| `fail_threshold` | `3` | 连续失败几次判故障 |

按类型追加：

- **http**：`url`（完整 URL）、`expect_status`（默认 `200`，可写 `200,204` 表示任一匹配）
- **tcp**：`host`、`port`
- **process**：`command` = 进程名（Windows 可写 `xxx.exe`；Linux 精确匹配进程名或命令行包含）
- **disk**：`path` = 目录绝对路径，执行真实写入 + fsync
- **file**：`path` = 文件或目录，检查存在与可读
- **command**：`command` = 一条 shell 命令，退出码 0 视为成功

### `[[heal]]`

| 键 | 默认 | 说明 |
|---|---|---|
| `probe` | 空 | 要看护的探针名 |
| `delay_sec` | `30` | 该探针连续失败多久后触发自愈 |
| `cooldown_sec` | `600` | 两次自愈最小间隔 |
| `max_runs` | `5` | 最多自愈几次，`0` = 不限 |
| `command` | 空 | 修复命令 |

---

## 探针怎么选

| 你想监控 | 用 |
|---|---|
| Web 服务 / API | `http` 打 `/healthz` |
| 数据库、Redis、SSH 等端口活没活 | `tcp` |
| 某程序还在不在 | `process` |
| 磁盘还写不写得进去（真坏道会挂在这） | `disk` |
| 某个目录/文件还在不在 | `file` |
| 任意自定义判断（温度、占用率、磁盘剩余） | `command` |

**建议至少配一个 `disk` 探针。** 磁盘写失败是很多"整机半死"的真实根因，只看服务层会误判。

---

## 故障排查

**日志在哪**
`guardian.log`。每行格式 `时间 | [级别] 内容`，级别：`BOOT` / `HB` / `EVENT` / `HEAL`。

**快照在哪**
`snapshot_dir` 下 `snap-<时间>-<原因>.txt`。原因取值：
- `probe-fail` — 探针失败瞬间
- `before-heal` — 自愈执行前
- `periodic` — 定期心跳快照
- `once` — `--once` 模式

**快照怎么读**

先看 `---- probes ----` 段：

```
api-health        type=http    status=fail  fails=3   lat=-1ms try_age=25s ok_age=300s stuck=false err=connect:connection timed out
```

- `status=fail` 但 `stuck=false` → 服务本身的问题，去看服务日志
- `stuck=true` → 探针线程本身卡住了，说明是系统层（磁盘 I/O 挂死、调度异常），重启机器可能比修服务有用
- `ok_age` 很大而 `status=ok` → 长时间没刷新过，警惕

再看 `---- processes ----` 段：卡死现场所有进程的线程数。**大量进程 `threads=1` 且迟迟不增长，就是"新线程起不来"的典型症状**——这类故障重启服务没用，只能重启机器。

**自愈没触发？**
依次检查：探针 `status` 是不是 `fail`（不是 `unknown`）、`delay_sec` 到了没、`cooldown_sec` 没在冷却期、`max_runs` 没用完。日志里搜 `[HEAL]` 看实际执行记录。

---

## 安全性

- Guardian 只读系统状态 + 执行**你自己在配置里写的**命令，不做任何远程控制
- 没有内置后门、没有对外监听端口
- webhook 只出不进（POST 到你指定的地址）
- Windows 版建议以 SYSTEM 运行；Linux 建议 root 但可自行降权
- **配置里的 `command` 是以守护进程权限执行的**，别把外部输入拼进去

---

## 许可

见 LICENSE。个人使用免费。
