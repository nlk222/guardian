#!/usr/bin/env bash
# Guardian 一键安装脚本 (Linux)
# 用法: sudo ./install-linux.sh [安装目录]
set -euo pipefail

DIR="${1:-/opt/guardian}"
BIN="$(cd "$(dirname "$0")" && pwd)/guardian"

echo "==> 安装到 $DIR"
mkdir -p "$DIR/data/snapshots"
install -m 0755 "$BIN" "$DIR/guardian"

if [ ! -f "$DIR/guardian.ini" ]; then
    if [ -f "$(cd "$(dirname "$0")" && pwd)/guardian.example.ini" ]; then
        cp "$(cd "$(dirname "$0")" && pwd)/guardian.example.ini" "$DIR/guardian.ini"
    else
        cat > "$DIR/guardian.ini" <<'EOF'
[general]
data_dir     = /opt/guardian/data
log_file     = /opt/guardian/data/guardian.log
snapshot_dir = /opt/guardian/data/snapshots

[[probe]]
name         = my-service
type         = http
url          = http://127.0.0.1:3000/healthz
interval_sec = 10
EOF
    fi
    echo "    已生成默认配置 $DIR/guardian.ini"
fi

echo "==> 诊断测试"
"$DIR/guardian" -c "$DIR/guardian.ini" --once || true

echo "==> 注册 systemd 服务"
cp "$(cd "$(dirname "$0")" && pwd)/guardian.service" /etc/systemd/system/guardian.service
systemctl daemon-reload
systemctl enable --now guardian

echo "==> 完成"
echo "    状态: systemctl status guardian"
echo "    日志: tail -f $DIR/data/guardian.log"
echo "    快照: ls $DIR/data/snapshots/"
