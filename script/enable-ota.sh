#!/usr/bin/env bash
set -euo pipefail
umask 077

# 在运行 OTA 基础版本的设备上执行，沿用现有服务和启动参数。
if [[ $EUID != 0 || $# != 2 || ! $1 =~ ^[a-zA-Z0-9_.@-]+\.service$ || $1 == -* ]]; then
    echo "用法 sudo bash enable-ota.sh tdt-sdwan.service public.key" >&2
    exit 1
fi
unit=$1
[[ $(stat -Lc %s "$2") == 32 ]] || { echo "需要 32 字节的 Ed25519 公钥" >&2; exit 1; }
for tool in systemd-run curl timeout; do command -v "$tool" >/dev/null; done
pid=$(systemctl show -p MainPID --value "$unit")
[[ $pid -gt 1 && $(stat -c %u "/proc/$pid") == 0 ]] || { echo "需要运行中的 root 服务" >&2; exit 1; }
exe=$(readlink -e "/proc/$pid/exe")
[[ $exe =~ ^/[a-zA-Z0-9_./-]+$ && -f $exe ]] || exit 1
parent=$(dirname "$exe")
while true; do
    [[ $(stat -c %u "$parent") == 0 && -z $(find "$parent" -maxdepth 0 -perm /022 -print) ]] || { echo "$parent 必须由 root 独占写入" >&2; exit 1; }
    [[ $parent == / ]] && break
    parent=$(dirname "$parent")
done
mapfile -d '' -t args < "/proc/$pid/cmdline"
timeout -k 2 10 "$exe" --ota-check "${args[@]:1}" | grep -q '^OTA1 ' || { echo "请先安装支持 OTA 的基础版本" >&2; exit 1; }
for peer in /proc/[0-9]*/exe; do
    if [[ $peer != "/proc/$pid/exe" && $peer -ef $exe ]]; then
        echo "多个进程共用同一个程序，停止启用 OTA" >&2
        exit 1
    fi
done
root=$exe.ota
[[ ! -L $root && ! -e $root/pending ]] || exit 1
install -d -m 700 "$root"
install -m 600 "$2" "$root/public.key"
ln -f "$exe" "$root/updater"
drop=/etc/systemd/system/$unit.d
mkdir -p "$drop"
cat > "$drop/90-easytier-ota.conf" <<EOF
[Service]
Environment=ET_OTA_DIR=$root
Environment=ET_OTA_UNIT=$unit
Environment=ET_OTA_EXE=$exe
ExecStartPre=$root/updater --ota-recover
EOF
systemctl daemon-reload
echo "已配置 $unit ，重启原服务后生效。"
