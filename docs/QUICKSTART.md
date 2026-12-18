# Guardian 快速上手（5 分钟）

## 这是什么

一个二进制文件。扔在你想盯着的那台机器上，改一行配置，它就替你盯着了。

## 三步

### 1. 放好

```
guardian.exe        (Windows)  或  guardian  (Linux/macOS)
guardian.ini        配置文件
```

### 2. 改配置

打开 `guardian.ini`，最少改这几行：

```ini
[general]
log_file     = ./data/guardian.log
snapshot_dir = ./data/snapshots

[[probe]]
name         = my-service
type         = http
url          = http://127.0.0.1:3000/healthz
interval_sec = 10
```

`url` 换成你要盯的东西。就这样。

### 3. 先诊断，再常驻

```bash
./guardian -c guardian.ini --once
```

看到一堆 `[OK]` 就对了。有 `[FAIL]` 说明那个服务本来就没起来，或者地址写错了。

常驻运行：

```bash
./guardian -c guardian.ini
```

## 然后呢

让它开机自启，然后**忘掉它**。

- Windows：跑 `install-win.ps1`（注册计划任务，SYSTEM 权限）
- Linux systemd：`systemd/guardian.service`
- OpenWrt：`guardian.init`

## 出问题了怎么看

```
data/guardian.log          日志，每行 [级别] 内容
data/snapshots/snap-*.txt  故障现场的快照
```

快照是最有价值的。看两处：

1. `---- probes ----` 段 —— 哪个探针挂了
2. `---- processes ----` 段 —— 所有进程的线程数

**如果大量进程 `threads=1` 且不增长**，说明新线程起不来，是系统层问题，重启机器比修服务有用。

## 完整文档

见 `docs/README.md`：全部配置项、探针类型说明、自愈机制、故障排查手册。

## 一句话

盯、修、证。三个字。

---

个人使用免费，MIT 协议。
