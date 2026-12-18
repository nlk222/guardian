// Guardian - 通用服务器/主机自愈守护器
// 单文件、无第三方依赖、跨平台(Windows/Linux/macOS)。
// 特性：多探针(HTTP/TCP/进程/磁盘/文件/命令)、卡死检测(STUCK)、分级自愈、
//       webhook告警、心跳日志、死机现场快照取证。

use std::collections::HashMap;
use std::fs::{self, File, OpenOptions};
use std::io::{Read, Write};
use std::net::{SocketAddr, TcpStream};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

// ============================== 配置 ==============================

#[derive(Clone, Debug)]
struct ProbeCfg {
    name: String,
    ptype: String,   // http | tcp | process | disk | file | command
    url: String,
    host: String,
    port: u16,
    path: String,
    expect_status: String,
    timeout_ms: u64,
    interval_sec: u64,
    fail_threshold: u32,
    cmd: String,
}

#[derive(Clone, Debug)]
struct HealCfg {
    probe: String,
    delay_sec: u64,
    cmd: String,
    cooldown_sec: u64,
    max_runs: u32,
}

#[derive(Clone, Debug)]
struct General {
    data_dir: String,
    log_file: String,
    snapshot_dir: String,
    heartbeat_sec: u64,
    snapshot_interval_sec: u64,
    log_max_mb: u64,
    webhook: String,
    snapshot_on_fail: bool,
}

impl Default for General {
    fn default() -> Self {
        General {
            data_dir: "./data".into(),
            log_file: "./data/guardian.log".into(),
            snapshot_dir: "./data/snapshots".into(),
            heartbeat_sec: 60,
            snapshot_interval_sec: 300,
            log_max_mb: 8,
            webhook: String::new(),
            snapshot_on_fail: true,
        }
    }
}

#[derive(Clone, Debug)]
struct Config {
    general: General,
    probes: Vec<ProbeCfg>,
    heals: Vec<HealCfg>,
}

/// 极简 INI 解析。段名：`[general]` 普通段；`[[probe]]` / `[[heal]]` 为可重复数组段。
fn parse_ini(text: &str) -> Config {
    let mut general = General::default();
    let mut probes: Vec<ProbeCfg> = Vec::new();
    let mut heals: Vec<HealCfg> = Vec::new();

    #[derive(PartialEq)]
    enum Cur {
        General,
        Probe(usize),
        Heal(usize),
        None,
    }
    let mut cur = Cur::None;

    for raw in text.lines() {
        let line = raw.trim();
        if line.is_empty() || line.starts_with('#') || line.starts_with(';') {
            continue;
        }
        if line.starts_with("[[") && line.ends_with("]]") {
            let kind = &line[2..line.len() - 2];
            if kind.eq_ignore_ascii_case("probe") {
                probes.push(ProbeCfg {
                    name: format!("probe{}", probes.len() + 1),
                    ptype: "http".into(),
                    url: String::new(),
                    host: "127.0.0.1".into(),
                    port: 0,
                    path: String::new(),
                    expect_status: "200".into(),
                    timeout_ms: 1500,
                    interval_sec: 5,
                    fail_threshold: 3,
                    cmd: String::new(),
                });
                cur = Cur::Probe(probes.len() - 1);
            } else if kind.eq_ignore_ascii_case("heal") {
                heals.push(HealCfg {
                    probe: String::new(),
                    delay_sec: 30,
                    cmd: String::new(),
                    cooldown_sec: 600,
                    max_runs: 5,
                });
                cur = Cur::Heal(heals.len() - 1);
            } else {
                cur = Cur::None;
            }
            continue;
        }
        if line.starts_with('[') && line.ends_with(']') {
            cur = Cur::General;
            continue;
        }
        let idx = match line.find('=') {
            Some(p) => p,
            None => continue,
        };
        let key = line[..idx].trim().to_lowercase();
        let val = line[idx + 1..].trim().trim_matches('"').to_string();

        match cur {
            Cur::General => match key.as_str() {
                "data_dir" => general.data_dir = val,
                "log_file" => general.log_file = val,
                "snapshot_dir" => general.snapshot_dir = val,
                "heartbeat_sec" => general.heartbeat_sec = parse_num(&val, 60),
                "snapshot_interval_sec" => general.snapshot_interval_sec = parse_num(&val, 300),
                "log_max_mb" => general.log_max_mb = parse_num(&val, 8),
                "webhook" => general.webhook = val,
                "snapshot_on_fail" => general.snapshot_on_fail = val.eq_ignore_ascii_case("true") || val == "1",
                _ => {}
            },
            Cur::Probe(i) => {
                let p = &mut probes[i];
                match key.as_str() {
                    "name" => p.name = val,
                    "type" => p.ptype = val.to_lowercase(),
                    "url" => p.url = val,
                    "host" => p.host = val,
                    "port" => p.port = val.parse().unwrap_or(0),
                    "path" => p.path = val,
                    "expect_status" => p.expect_status = val,
                    "timeout_ms" => p.timeout_ms = parse_num(&val, 1500),
                    "interval_sec" => p.interval_sec = parse_num(&val, 5),
                    "fail_threshold" => p.fail_threshold = parse_num(&val, 3) as u32,
                    "command" | "cmd" => p.cmd = val,
                    _ => {}
                }
            }
            Cur::Heal(i) => {
                let h = &mut heals[i];
                match key.as_str() {
                    "probe" => h.probe = val,
                    "delay_sec" => h.delay_sec = parse_num(&val, 30),
                    "command" | "cmd" => h.cmd = val,
                    "cooldown_sec" => h.cooldown_sec = parse_num(&val, 600),
                    "max_runs" => h.max_runs = parse_num(&val, 5) as u32,
                    _ => {}
                }
            }
            Cur::None => {}
        }
    }
    Config { general, probes, heals }
}

fn parse_num(s: &str, def: u64) -> u64 {
    s.trim().parse::<u64>().unwrap_or(def)
}

// ============================== 探针运行时状态 ==============================

#[derive(Clone, Debug)]
struct ProbeState {
    name: String,
    ptype: String,
    last_try_ms: i64,
    last_ok_ms: i64,
    first_fail_ms: i64,
    lat_ms: i64,
    consecutive_fail: u32,
    status: String, // ok | fail | unknown
    last_error: String,
    stuck: bool,
}

struct Runtime {
    state: Mutex<HashMap<String, ProbeState>>,
    heal_runs: Mutex<HashMap<usize, u32>>,
    last_heal_ms: Mutex<HashMap<usize, i64>>,
    stop: AtomicBool,
    cfg: Config,
}

impl Runtime {
    fn state_of(&self, name: &str) -> ProbeState {
        self.state
            .lock()
            .unwrap()
            .get(name)
            .cloned()
            .unwrap_or(ProbeState {
                name: name.to_string(),
                ptype: String::new(),
                last_try_ms: 0,
                last_ok_ms: 0,
                first_fail_ms: 0,
                lat_ms: -1,
                consecutive_fail: 0,
                status: "unknown".into(),
                last_error: String::new(),
                stuck: false,
            })
    }

    fn record(&self, name: &str, ptype: &str, ok: bool, lat: i64, err: String, now: i64) {
        let mut m = self.state.lock().unwrap();
        let e = m.entry(name.to_string()).or_insert(ProbeState {
            name: name.to_string(),
            ptype: ptype.to_string(),
            last_try_ms: 0,
            last_ok_ms: 0,
            first_fail_ms: 0,
            lat_ms: -1,
            consecutive_fail: 0,
            status: "unknown".into(),
            last_error: String::new(),
            stuck: false,
        });
        e.ptype = ptype.to_string();
        e.last_try_ms = now;
        e.lat_ms = lat;
        if ok {
            e.last_ok_ms = now;
            e.first_fail_ms = 0;
            e.consecutive_fail = 0;
            e.status = "ok".into();
            e.last_error.clear();
        } else {
            // 记录"本次故障链"的起点：连续失败期间保持不变，恢复后清零。
            // 这样即使探针从未成功过(first_fail 起点=首次失败时间)，自愈计时也能正常工作。
            if e.consecutive_fail == 0 {
                e.first_fail_ms = now;
            }
            e.consecutive_fail += 1;
            e.status = "fail".into();
            e.last_error = err;
        }
    }
}

// ============================== 平台相关工具 ==============================

fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

fn local_time() -> String {
    let secs = now_ms() / 1000;
    let days = secs / 86400;
    let tod = secs % 86400;
    let (y, m, d) = civil_from_days(days);
    format!(
        "{:04}-{:02}-{:02} {:02}:{:02}:{:02}",
        y,
        m,
        d,
        tod / 3600,
        (tod % 3600) / 60,
        tod % 60
    )
}

fn civil_from_days(z: i64) -> (i64, u32, u32) {
    let z = z + 719468;
    let era = if z >= 0 { z } else { z - 146096 } / 146097;
    let doe = (z - era * 146097) as u64;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let y = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    (if m <= 2 { y + 1 } else { y }, m, d)
}

#[cfg(windows)]
fn memory_mb() -> (i64, i64, i64) {
    use std::os::windows::ffi::OsStringExt;
    let _ = std::mem::size_of::<u8>();
    // GlobalMemoryStatusEx via extern
    #[repr(C)]
    struct MSE {
        dwLength: u32,
        dwMemoryLoad: u32,
        ullTotalPhys: u64,
        ullAvailPhys: u64,
        ullTotalPageFile: u64,
        ullAvailPageFile: u64,
        ullTotalVirtual: u64,
        ullAvailVirtual: u64,
        ullAvailExtendedVirtual: u64,
    }
    #[link(name = "kernel32")]
    extern "system" {
        fn GlobalMemoryStatusEx(lpBuffer: *mut MSE) -> i32;
    }
    unsafe {
        let mut ms: MSE = std::mem::zeroed();
        ms.dwLength = std::mem::size_of::<MSE>() as u32;
        if GlobalMemoryStatusEx(&mut ms) == 0 {
            return (-1, -1, -1);
        }
        (
            (ms.ullAvailPhys / 1048576) as i64,
            (ms.ullTotalPhys / 1048576) as i64,
            ((ms.ullTotalPageFile.saturating_sub(ms.ullAvailPageFile)) / 1048576) as i64,
        )
    }
}

#[cfg(unix)]
fn memory_mb() -> (i64, i64, i64) {
    let mut txt = String::new();
    if let Ok(mut f) = File::open("/proc/meminfo") {
        let mut b = [0u8; 4096];
        if let Ok(n) = f.read(&mut b) {
            txt = String::from_utf8_lossy(&b[..n]).to_string();
        }
    }
    let g = |k: &str| -> i64 {
        for l in txt.lines() {
            if l.starts_with(k) {
                let v: Vec<&str> = l.split_whitespace().collect();
                if v.len() >= 2 {
                    // /proc/meminfo 的值单位是 kB
                    return v[1].parse::<i64>().unwrap_or(-1) / 1024;
                }
            }
        }
        -1
    };
    let total = g("MemTotal:");
    let avail = g("MemAvailable:");
    let cached = g("Cached:");
    let free = avail.max(0);
    (free, total, total - free + cached.max(0))
}

fn cpu_percent() -> i64 {
    #[cfg(unix)]
    {
        let mut txt = String::new();
        if let Ok(mut f) = File::open("/proc/stat") {
            let mut b = [0u8; 512];
            if let Ok(n) = f.read(&mut b) {
                txt = String::from_utf8_lossy(&b[..n]).to_string();
            }
        }
        let l = txt.lines().next().unwrap_or("");
        let v: Vec<i64> = l
            .split_whitespace()
            .skip(1)
            .filter_map(|x| x.parse::<i64>().ok())
            .collect();
        if v.len() >= 5 {
            let idle = v[3] + v[4];
            let total: i64 = v.iter().sum();
            let busy = total - idle;
            (busy * 100 / total.max(1)).min(100)
        } else {
            -1
        }
    }
    #[cfg(windows)]
    {
        0
    }
}

/// 列出 (pid, 进程名, 线程数)
fn list_processes() -> Vec<(u32, String, u32)> {
    let mut out = Vec::new();
    #[cfg(windows)]
    {
        #[repr(C)]
        struct PE {
            dwSize: u32,
            cntUsage: u32,
            th32ProcessID: u32,
            th32DefaultHeapID: usize,
            th32ModuleID: u32,
            cntThreads: u32,
            th32ParentProcessID: u32,
            pcPriClassBase: i32,
            dwFlags: u32,
            szExeFile: [u16; 260],
        }
        #[link(name = "kernel32")]
        extern "system" {
            fn CreateToolhelp32Snapshot(dwFlags: u32, th32ProcessID: u32) -> isize;
            fn Process32FirstW(h: isize, l: *mut PE) -> i32;
            fn Process32NextW(h: isize, l: *mut PE) -> i32;
            fn CloseHandle(h: isize) -> i32;
        }
        unsafe {
            let snap = CreateToolhelp32Snapshot(0x2, 0);
            if snap == -1 || snap == 0 {
                return out;
            }
            let mut pe: PE = std::mem::zeroed();
            pe.dwSize = std::mem::size_of::<PE>() as u32;
            if Process32FirstW(snap, &mut pe) != 0 {
                loop {
                    let mut end = 0;
                    while end < 260 && pe.szExeFile[end] != 0 {
                        end += 1;
                    }
                    out.push((
                        pe.th32ProcessID,
                        String::from_utf16_lossy(&pe.szExeFile[..end]),
                        pe.cntThreads,
                    ));
                    if Process32NextW(snap, &mut pe) == 0 {
                        break;
                    }
                }
            }
            CloseHandle(snap);
        }
    }
    #[cfg(unix)]
    {
        if let Ok(rd) = fs::read_dir("/proc") {
            for e in rd.flatten() {
                let fname = e.file_name().to_string_lossy().to_string();
                if !fname.chars().all(|c| c.is_ascii_digit()) {
                    continue;
                }
                let pid: u32 = fname.parse().unwrap_or(0);
                let mut name = String::new();
                if let Ok(c) = fs::read_to_string(e.path().join("comm")) {
                    name = c.trim().to_string();
                }
                let mut threads = 0u32;
                if let Ok(td) = fs::read_dir(e.path().join("task")) {
                    threads = td.count() as u32;
                }
                out.push((pid, name, threads));
            }
        }
    }
    out
}

// ============================== 日志 ==============================

fn append_log(path: &str, max_mb: u64, line: &str) {
    if let Ok(m) = fs::metadata(path) {
        if m.len() > max_mb * 1024 * 1024 {
            let _ = fs::rename(path, format!("{}.1", path));
        }
    }
    if let Some(parent) = std::path::Path::new(path).parent() {
        let _ = fs::create_dir_all(parent);
    }
    if let Ok(mut f) = OpenOptions::new().create(true).append(true).open(path) {
        let _ = writeln!(f, "{}", line);
        let _ = f.flush();
    }
}

fn log_line(rt: &Runtime, kind: &str, msg: &str) {
    let line = format!("{} | [{}] {}", local_time(), kind, msg);
    append_log(
        &rt.cfg.general.log_file,
        rt.cfg.general.log_max_mb,
        &line,
    );
}

// ============================== 探针实现 ==============================

fn http_probe(url: &str, expect: &str, timeout_ms: u64) -> Result<(i64, String), String> {
    let rest = url
        .strip_prefix("http://")
        .or_else(|| url.strip_prefix("https://"))
        .ok_or_else(|| "bad-url".to_string())?;
    let (hostport, path) = match rest.find('/') {
        Some(p) => (&rest[..p], &rest[p..]),
        None => (rest, "/"),
    };
    let (host, port) = match hostport.rfind(':') {
        Some(p) => (&hostport[..p], hostport[p + 1..].parse::<u16>().unwrap_or(80)),
        None => (hostport, 80u16),
    };
    let t0 = now_ms();
    let addr: SocketAddr = format!("{}:{}", host, port)
        .parse()
        .map_err(|e| format!("addr:{}", e))?;
    let mut s = TcpStream::connect_timeout(&addr, Duration::from_millis(timeout_ms))
        .map_err(|e| format!("connect:{}", e))?;
    let _ = s.set_read_timeout(Some(Duration::from_millis(timeout_ms)));
    let _ = s.set_write_timeout(Some(Duration::from_millis(timeout_ms)));
    let req = format!(
        "GET {} HTTP/1.0\r\nHost: {}\r\nUser-Agent: Guardian/1.0\r\nConnection: close\r\n\r\n",
        path, host
    );
    s.write_all(req.as_bytes())
        .map_err(|e| format!("write:{}", e))?;
    let mut buf: Vec<u8> = Vec::new();
    let mut tmp = [0u8; 1024];
    loop {
        match s.read(&mut tmp) {
            Ok(0) => break,
            Ok(n) => {
                buf.extend_from_slice(&tmp[..n]);
                if buf.len() > 8192 {
                    break;
                }
            }
            Err(e) => {
                if buf.is_empty() {
                    return Err(format!("read:{}", e));
                }
                break;
            }
        }
    }
    let text = String::from_utf8_lossy(&buf).to_string();
    let first = text.lines().next().unwrap_or("").to_string();
    let code = first.split_whitespace().nth(1).unwrap_or("").to_string();
    if code.is_empty() {
        return Err("no-response".into());
    }
    if !expect.is_empty() && !expect.contains(&code) {
        return Err(format!("status={}", code));
    }
    Ok((now_ms() - t0, code))
}

fn tcp_probe(host: &str, port: u16, timeout_ms: u64) -> Result<i64, String> {
    let t0 = now_ms();
    let addr: SocketAddr = format!("{}:{}", host, port)
        .parse()
        .map_err(|e| format!("addr:{}", e))?;
    let mut s = TcpStream::connect_timeout(&addr, Duration::from_millis(timeout_ms))
        .map_err(|e| format!("connect:{}", e))?;
    let _ = s.set_read_timeout(Some(Duration::from_millis(timeout_ms)));
    let _ = s.write_all(b"ping\n").ok();
    Ok(now_ms() - t0)
}

fn disk_probe(path: &str) -> Result<i64, String> {
    let t0 = now_ms();
    let p = if path.is_empty() { "." } else { path };
    let mut f = File::create(format!("{}/.guardian_probe.tmp", p))
        .map_err(|e| format!("create:{}", e))?;
    f.write_all(&[b'x'; 16384]).map_err(|e| format!("write:{}", e))?;
    f.sync_all().map_err(|e| format!("fsync:{}", e))?;
    let _ = fs::remove_file(format!("{}/.guardian_probe.tmp", p));
    Ok(now_ms() - t0)
}

fn file_probe(path: &str) -> Result<i64, String> {
    let t0 = now_ms();
    let md = fs::metadata(path).map_err(|e| format!("stat:{}", e))?;
    if md.is_dir() {
        let mut n = 0;
        if let Ok(rd) = fs::read_dir(path) {
            n = rd.count();
        }
        let _ = n;
    }
    Ok(now_ms() - t0)
}

fn process_probe(name: &str) -> Result<i64, String> {
    let t0 = now_ms();
    let target = name.to_lowercase();
    let procs = list_processes();
    // 精确匹配进程名（含 .exe 后缀差异）
    let exact = |pn: &str| {
        let pl = pn.to_lowercase();
        pl == target || pl == format!("{}.exe", target)
    };
    if procs.iter().any(|(_, pn, _)| exact(pn)) {
        return Ok(now_ms() - t0);
    }
    // 回退：命令行包含（覆盖 python3 /app/xxx.py 这类）
    for (_, _, cmd) in proc_cmdlines() {
        if cmd.to_lowercase().contains(&target) {
            return Ok(now_ms() - t0);
        }
    }
    Err(format!("not-found:{}", name))
}

/// 读取每个进程的完整命令行
fn proc_cmdlines() -> Vec<(u32, String, String)> {
    let mut out = Vec::new();
    #[cfg(unix)]
    {
        if let Ok(rd) = fs::read_dir("/proc") {
            for e in rd.flatten() {
                let fname = e.file_name().to_string_lossy().to_string();
                if !fname.chars().all(|c| c.is_ascii_digit()) {
                    continue;
                }
                let pid: u32 = fname.parse().unwrap_or(0);
                let cmd = fs::read_to_string(e.path().join("cmdline"))
                    .unwrap_or_default()
                    .replace('\0', " ");
                out.push((pid, String::new(), cmd));
            }
        }
    }
    #[cfg(windows)]
    {
        // Windows 下退化为进程名匹配 + 映像路径匹配
        for (pid, name, _) in list_processes() {
            out.push((pid, name.clone(), name));
        }
    }
    out
}

fn command_probe(cmd: &str, timeout_ms: u64) -> Result<i64, String> {
    let t0 = now_ms();
    let mut c = if cfg!(windows) {
        Command::new("cmd.exe")
    } else {
        Command::new("sh")
    };
    if cfg!(windows) {
        c.args(&["/c", cmd]);
    } else {
        c.args(&["-c", cmd]);
    }
    let mut child = c
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| format!("spawn:{}", e))?;
    let deadline = Instant::now() + Duration::from_millis(timeout_ms);
    loop {
        match child.try_wait() {
            Ok(Some(st)) => {
                if st.success() {
                    return Ok(now_ms() - t0);
                } else {
                    return Err(format!("exit:{}", st.code().unwrap_or(-1)));
                }
            }
            Ok(None) => {
                if Instant::now() > deadline {
                    let _ = child.kill();
                    return Err("timeout".into());
                }
                thread::sleep(Duration::from_millis(80));
            }
            Err(e) => return Err(format!("wait:{}", e)),
        }
    }
}

fn run_probe(p: &ProbeCfg) -> Result<i64, String> {
    match p.ptype.as_str() {
        "http" => http_probe(&p.url, &p.expect_status, p.timeout_ms).map(|(l, _)| l),
        "tcp" => tcp_probe(&p.host, p.port, p.timeout_ms),
        "disk" => disk_probe(&p.path),
        "file" => file_probe(&p.path),
        "process" => process_probe(&p.cmd),
        "command" => command_probe(&p.cmd, p.timeout_ms),
        other => Err(format!("unknown-type:{}", other)),
    }
}

// ============================== 自愈与告警 ==============================

fn run_shell(cmd: &str) -> (bool, String) {
    let mut c = if cfg!(windows) {
        Command::new("cmd.exe")
    } else {
        Command::new("sh")
    };
    if cfg!(windows) {
        c.args(&["/c", cmd]);
    } else {
        c.args(&["-c", cmd]);
    }
    match c.output() {
        Ok(o) => (
            o.status.success(),
            format!(
                "rc={} out={:?} err={:?}",
                o.status.code().unwrap_or(-1),
                String::from_utf8_lossy(&o.stdout).trim(),
                String::from_utf8_lossy(&o.stderr).trim()
            ),
        ),
        Err(e) => (false, format!("spawn:{}", e)),
    }
}

fn send_webhook(url: &str, title: &str, body: &str) {
    if url.is_empty() {
        return;
    }
    let rest = url.strip_prefix("http://").unwrap_or(url);
    let (hostport, path) = match rest.find('/') {
        Some(p) => (&rest[..p], &rest[p..]),
        None => (rest, "/"),
    };
    let (host, port) = match hostport.rfind(':') {
        Some(p) => (&hostport[..p], hostport[p + 1..].parse::<u16>().unwrap_or(80)),
        None => (hostport, 80u16),
    };
    let payload = format!(
        "{{\"title\":{},\"message\":{}}}",
        json_escape(title),
        json_escape(body)
    );
    let req = format!(
        "POST {} HTTP/1.1\r\nHost: {}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
        path,
        host,
        payload.len(),
        payload
    );
    if let Ok(addr) = format!("{}:{}", host, port).parse::<SocketAddr>() {
        if let Ok(mut s) = TcpStream::connect_timeout(&addr, Duration::from_millis(3000)) {
            let _ = s.set_write_timeout(Some(Duration::from_millis(3000)));
            let _ = s.write_all(req.as_bytes());
        }
    }
}

fn json_escape(s: &str) -> String {
    let mut o = String::with_capacity(s.len() + 8);
    for c in s.chars() {
        match c {
            '"' => o.push_str("\\\""),
            '\\' => o.push_str("\\\\"),
            '\n' => o.push_str("\\n"),
            '\r' => o.push_str("\\r"),
            '\t' => o.push_str("\\t"),
            c if (c as u32) < 0x20 => o.push_str(&format!("\\u{:04x}", c as u32)),
            c => o.push(c),
        }
    }
    format!("\"{}\"", o)
}

// ============================== 快照取证 ==============================

fn write_snapshot(rt: &Runtime, reason: &str) {
    let dir = &rt.cfg.general.snapshot_dir;
    let _ = fs::create_dir_all(dir);
    let now = now_ms();
    let stamp = local_time().replace(' ', "-").replace(':', "");
    let fname = format!("{}/snap-{}-{}.txt", dir, stamp, reason);
    let mut s = String::new();
    s.push_str(&format!(
        "==== SNAPSHOT {} reason={} pid={} ====\n",
        local_time(),
        reason,
        std::process::id()
    ));
    let (free, total, commit) = memory_mb();
    s.push_str(&format!(
        "mem free={}MB total={}MB commit={}MB cpu={}%\n",
        free,
        total,
        commit,
        cpu_percent()
    ));
    s.push_str("---- probes ----\n");
    let st = rt.state.lock().unwrap();
    let mut names: Vec<&String> = st.keys().collect();
    names.sort();
    for n in names {
        let p = &st[n];
        s.push_str(&format!(
            "{:<20} type={:<8} status={:<7} fails={:<4} lat={}ms try_age={}s ok_age={}s stuck={} err={}\n",
            p.name,
            p.ptype,
            p.status,
            p.consecutive_fail,
            p.lat_ms,
            age(now, p.last_try_ms),
            age(now, p.last_ok_ms),
            p.stuck,
            p.last_error
        ));
    }
    drop(st);
    s.push_str("---- processes ----\n");
    for (pid, name, th) in list_processes() {
        s.push_str(&format!("pid={:<7} threads={:<4} {}\n", pid, th, name));
    }
    s.push_str("---- system ----\n");
    s.push_str(&format!("uptime_note=see OS tools\n"));
    let _ = fs::write(&fname, s);
    // 只保留最近 50 份
    if let Ok(rd) = fs::read_dir(dir) {
        let mut files: Vec<_> = rd
            .flatten()
            .filter_map(|e| e.file_name().to_str().map(|n| n.to_string()))
            .filter(|n| n.starts_with("snap-"))
            .collect();
        files.sort();
        while files.len() > 50 {
            let old = files.remove(0);
            let _ = fs::remove_file(format!("{}/{}", dir, old));
        }
    }
}

fn age(now: i64, t: i64) -> String {
    if t <= 0 {
        "-".to_string()
    } else {
        format!("{}", (now - t) / 1000)
    }
}

// ============================== 主循环 ==============================

fn spawn_probe_thread(rt: Arc<Runtime>, p: ProbeCfg) {
    thread::spawn(move || {
        // 首次延迟，避免所有探针同时启动造成瞬时负载尖峰
        thread::sleep(Duration::from_millis(150 * (rt.cfg.general.heartbeat_sec % 7) as u64));
        let mut last_status = String::from("unknown");
        loop {
            if rt.stop.load(Ordering::Relaxed) {
                break;
            }
            let t0 = Instant::now();
            let res = run_probe(&p);
            let lat = t0.elapsed().as_millis() as i64;
            let now = now_ms();
            match res {
                Ok(_) => {
                    rt.record(&p.name, &p.ptype, true, lat, String::new(), now);
                    if last_status == "fail" {
                        log_line(&rt, "EVENT", &format!("probe {} recovered", p.name));
                        send_webhook(
                            &rt.cfg.general.webhook,
                            "Guardian 恢复",
                            &format!("探针 {} 已恢复", p.name),
                        );
                        // 探针恢复 => 重置关联自愈规则的次数配额，允许下次故障重新自愈
                        reset_heal_runs(&rt, &p.name);
                    }
                    last_status = "ok".into();
                }
                Err(e) => {
                    let before = rt.state_of(&p.name).status;
                    rt.record(&p.name, &p.ptype, false, lat, e.clone(), now);
                    if before != "fail" {
                        log_line(&rt, "EVENT", &format!("probe {} FAILED: {}", p.name, e));
                        send_webhook(
                            &rt.cfg.general.webhook,
                            "Guardian 告警",
                            &format!("探针 {} 失败: {}", p.name, e),
                        );
                        if rt.cfg.general.snapshot_on_fail {
                            write_snapshot(&rt, "probe-fail");
                        }
                    }
                    last_status = "fail".into();
                }
            }
            // 卡死检测：本线程本轮耗时异常（阻塞在 syscall）
            let elapsed = t0.elapsed().as_millis() as u64;
            let stuck = elapsed > p.timeout_ms * 3 + 5000;
            {
                let mut m = rt.state.lock().unwrap();
                if let Some(e) = m.get_mut(&p.name) {
                    e.stuck = stuck;
                }
            }
            thread::sleep(Duration::from_millis(p.interval_sec * 1000));
        }
    });
}

/// 探针恢复时，重置所有引用它的自愈规则的次数配额
fn reset_heal_runs(rt: &Arc<Runtime>, probe_name: &str) {
    let idxs: Vec<usize> = rt
        .cfg
        .heals
        .iter()
        .enumerate()
        .filter(|(_, h)| h.probe == probe_name)
        .map(|(i, _)| i)
        .collect();
    if idxs.is_empty() {
        return;
    }
    let mut runs = rt.heal_runs.lock().unwrap();
    for i in idxs {
        runs.insert(i, 0);
    }
}

fn heal_tick(rt: &Arc<Runtime>) {
    let now = now_ms();
    let heals = rt.cfg.heals.clone();
    for (idx, h) in heals.iter().enumerate() {
        if h.probe.is_empty() {
            continue;
        }
        let st = rt.state_of(&h.probe);
        // 故障已持续多久：
        // - 若本次故障链有起点(first_fail_ms)，用它 —— 覆盖"探针从未成功过"的情况
        // - 否则退回 last_ok_ms
        let failed_for_ms = if st.first_fail_ms > 0 {
            now - st.first_fail_ms
        } else if st.last_ok_ms > 0 {
            now - st.last_ok_ms
        } else {
            0
        };
        // 首次失败时间可能刚被写入 —— 重新读取一次确保拿到最新值
        let st = {
            let mut s = st;
            if s.first_fail_ms == 0 && s.status == "fail" {
                s.first_fail_ms = s.last_try_ms;
            }
            s
        };
        if st.status != "fail" || failed_for_ms < (h.delay_sec as i64) * 1000 {
            if std::env::var("GUARDIAN_DEBUG").is_ok() {
                log_line(
                    rt,
                    "DEBUG",
                    &format!(
                        "heal#{} skip probe={} status={} failed_for={}s consecutive_fail={} delay={}s",
                        idx,
                        h.probe,
                        st.status,
                        failed_for_ms / 1000,
                        st.consecutive_fail,
                        h.delay_sec
                    ),
                );
            }
            continue;
        }
        // 连续失败次数需达到该探针的 fail_threshold 才允许自愈，
        // 避免偶发抖动触发修复动作。
        let thr = rt
            .cfg
            .probes
            .iter()
            .find(|p| p.name == h.probe)
            .map(|p| p.fail_threshold)
            .unwrap_or(1);
        if thr > 0 && st.consecutive_fail < thr {
            if std::env::var("GUARDIAN_DEBUG").is_ok() {
                log_line(
                    rt,
                    "DEBUG",
                    &format!(
                        "heal#{} skip (threshold) probe={} consecutive_fail={} thr={}",
                        idx, h.probe, st.consecutive_fail, thr
                    ),
                );
            }
            continue;
        }
        // 冷却
        {
            let last = *rt.last_heal_ms.lock().unwrap().get(&idx).unwrap_or(&0);
            if now - last < (h.cooldown_sec as i64) * 1000 {
                continue;
            }
        }
        // 最大次数（原子地自增并判断，避免竞态）
        {
            let mut runs_map = rt.heal_runs.lock().unwrap();
            let runs = runs_map.get(&idx).copied().unwrap_or(0);
            if h.max_runs > 0 && runs >= h.max_runs {
                continue;
            }
            runs_map.insert(idx, runs + 1);
        }
        rt.last_heal_ms.lock().unwrap().insert(idx, now);
        log_line(
            rt,
            "HEAL",
            &format!(
                "heal#{} for probe {} after {}s: {}",
                idx,
                h.probe,
                failed_for_ms / 1000,
                h.cmd
            ),
        );
        write_snapshot(rt, "before-heal");
        let (ok, out) = run_shell(&h.cmd);
        log_line(
            rt,
            "HEAL",
            &format!("heal#{} result ok={} {}", idx, ok, out),
        );
        send_webhook(
            &rt.cfg.general.webhook,
            "Guardian 自愈",
            &format!("对 {} 执行自愈: {} -> ok={}", h.probe, h.cmd, ok),
        );
    }
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let mut cfg_path = "guardian.ini".to_string();
    let mut once = false;
    for a in args.iter().skip(1) {
        if a == "-c" || a == "--config" {
            // 下一个参数由索引循环处理
        }
        if a == "--once" {
            once = true;
        }
    }
    let mut i = 1;
    while i < args.len() {
        if args[i] == "-c" || args[i] == "--config" {
            if i + 1 < args.len() {
                cfg_path = args[i + 1].clone();
                i += 2;
                continue;
            }
        }
        if args[i] == "--help" || args[i] == "-h" {
            println!("Guardian - 通用主机/服务器自愈守护器");
            println!("用法: guardian [-c <配置文件>] [--once]");
            println!("  --once   执行一次探测与快照后退出（用于诊断/测试）");
            return;
        }
        i += 1;
    }

    let text = match fs::read_to_string(&cfg_path) {
        Ok(t) => t,
        Err(e) => {
            eprintln!("[guardian] 无法读取配置文件 {}: {}", cfg_path, e);
            std::process::exit(2);
        }
    };
    let cfg = parse_ini(&text);
    let _ = fs::create_dir_all(&cfg.general.data_dir);
    let _ = fs::create_dir_all(&cfg.general.snapshot_dir);
    if let Some(p) = std::path::Path::new(&cfg.general.log_file).parent() {
        let _ = fs::create_dir_all(p);
    }

    let rt = Arc::new(Runtime {
        state: Mutex::new(HashMap::new()),
        heal_runs: Mutex::new(HashMap::new()),
        last_heal_ms: Mutex::new(HashMap::new()),
        stop: AtomicBool::new(false),
        cfg: cfg.clone(),
    });

    log_line(
        &rt,
        "BOOT",
        &format!(
            "guardian start pid={} config={} probes={} heals={}",
            std::process::id(),
            cfg_path,
            cfg.probes.len(),
            cfg.heals.len()
        ),
    );

    if once {
        for p in &cfg.probes {
            let t0 = Instant::now();
            let r = run_probe(p);
            let lat = t0.elapsed().as_millis() as i64;
            match r {
                Ok(_) => println!("[OK]   {} ({}ms)", p.name, lat),
                Err(e) => println!("[FAIL] {} ({})", p.name, e),
            }
        }
        write_snapshot(&rt, "once");
        return;
    }

    let probes = cfg.probes.clone();
    for p in probes {
        spawn_probe_thread(Arc::clone(&rt), p);
    }

    // 主采样循环：心跳 + 定期快照 + 自愈评估
    let mut last_hb = Instant::now() - Duration::from_secs(cfg.general.heartbeat_sec + 1);
    let mut last_snap = Instant::now() - Duration::from_secs(cfg.general.snapshot_interval_sec + 1);
    loop {
        thread::sleep(Duration::from_secs(1));
        if last_hb.elapsed().as_secs() >= cfg.general.heartbeat_sec {
            last_hb = Instant::now();
            let (free, total, commit) = memory_mb();
            let mut summary = String::new();
            let st = rt.state.lock().unwrap();
            let mut names: Vec<&String> = st.keys().collect();
            names.sort();
            for n in names {
                let p = &st[n];
                summary.push_str(&format!("{}={}", p.name, p.status));
                if p.status == "fail" {
                    summary.push_str("(FAIL)");
                }
                summary.push(' ');
            }
            drop(st);
            log_line(
                &rt,
                "HB",
                &format!(
                    "mem_free={}MB mem_total={}MB commit={}MB cpu={}% | {}",
                    free,
                    total,
                    commit,
                    cpu_percent(),
                    summary.trim()
                ),
            );
        }
        if last_snap.elapsed().as_secs() >= cfg.general.snapshot_interval_sec {
            last_snap = Instant::now();
            write_snapshot(&rt, "periodic");
        }
        heal_tick(&rt);
    }
}
