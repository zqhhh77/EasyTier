#!/usr/bin/env bash
# Only used inside an ephemeral GitHub-hosted Ubuntu runner.
set -euo pipefail
[[ $(id -u) == 0 && -f "$1/ota-test.json" && ! -e /run/systemd/system/ota-smoke.service ]]
base=http://127.0.0.1:11211
root=$(mktemp -d /root/ota-smoke.XXXXXX)
unit=ota-smoke.service
exe=$root/easytier-core
export ET_OTA_STORAGE=$root ET_OTA_DOWNLOAD_BASE=$base ET_WEB_DB=$1/ota-test.db
export ET_HEARTBEAT_MIN_RESPONSE_MS=3500 ET_HEARTBEAT_TIMEOUT_MS=15000
ET_OTA_USER_ID=$(jq -r .id "$1/ota-test.json")
export ET_OTA_USER_ID
openssl genpkey -algorithm ED25519 -outform DER -out "$root/signing.der"
openssl pkey -in "$root/signing.der" -inform DER -pubout -outform DER | tail -c 32 > "$root/public.key"
target/debug/easytier-web-embed >"$root/web.log" 2>&1 &
web=$!
cleanup() {
    if [[ $? != 0 ]]; then
        journalctl -u "$unit" --no-pager -n 30 || true
        tail -n 25 "$root/web.log"
        if [[ -e $root/catalog.json ]]; then jq '.tasks | map({stage,detail,history})' "$root/catalog.json"; fi
    fi
    systemctl stop "$unit" || true
    kill "$web" || true
}
trap cleanup EXIT
trap 'echo "OTA smoke failure on line $LINENO"' ERR
cp "$1/baseline-core" "$exe"
cat > "/run/systemd/system/$unit" <<EOF
[Service]
ExecStart=$exe --config-server udp://127.0.0.1:22020/ota-test
Restart=always
RestartSec=2
EOF
systemctl daemon-reload
systemctl start "$unit"
bash script/enable-ota.sh "$unit" "$root/public.key"
systemctl restart "$unit"
curl --retry-connrefused --retry 5 -fsS -c "$root/cookie" -H 'Content-Type: application/json' -d "$(jq -c 'del(.id)' "$1/ota-test.json")" "$base/api/v1/auth/login"
api() { curl -fsS -b "$root/cookie" -H 'X-OTA-Request: 1' -H 'Content-Type: application/json' "$base/api/v1/ota" "$@"; }
for _ in {1..40}; do
    machine=$(api | jq -r '.data.devices|keys[0]')
    [[ $machine != null ]] && break
    sleep 1
done
[[ $machine != null ]]
old=$(api | jq -er '.data.devices[].version')
[[ $old == *"${2:0:8}"* ]]
version=$(target/debug/easytier-core --ota-check --config-server udp://127.0.0.1:22020/test | awk '/^OTA1 x86_64 / {print $3}')
[[ -n $version && $version != "$old" ]]
echo "## OTA 跨版本回归 $old → $version"
original=$(sha256sum "$exe" | cut -d' ' -f1)
cp target/debug/easytier-core "$root/candidate"
verify_device() {
    local sha
    sha=$(sha256sum "$2" | cut -d' ' -f1)
    cmp "$exe" "$2"
    systemctl is-active --quiet "$unit"
    api | jq -e --arg m "$machine" --arg v "$1" --arg sha "$sha" '
        .data | (.devices|keys)==[$m] and .tasks[0].machine==$m and
        .devices[$m].version==$v and .devices[$m].report.sha256==$sha' >/dev/null
    echo "- $3通过，设备 $machine 运行 $1"
}
baseline=$1/baseline-core
response=$(curl -sS -b "$root/cookie" -H 'X-OTA-Request: 1' -H 'Content-Type: application/octet-stream' --data-binary "@$root/candidate" "$base/api/v1/ota/packages/wrong-version")
jq -e '.code == 400 and (.message | contains("内置版本"))' <<< "$response"
echo "- 上传阶段拦截伪造版本通过"
# 去掉新节，验证旧包仍能手动上传并由设备在切换前拒绝错误版本。
objcopy --remove-section=.easytier.ota "$root/candidate"
publish() {
    response=$(curl -sS -b "$root/cookie" -H 'X-OTA-Request: 1' -H 'Content-Type: application/octet-stream' --data-binary "@$root/candidate" "$base/api/v1/ota/packages/$1")
    echo "$response"
    sha=$(jq -er .data.sha256 <<< "$response")
    api -d "$(jq -nc --arg sha "$sha" '{action:"publish",sha256:$sha,notes:"CI"}')"
}
start() {
    api -d "$(jq -nc --arg m "$machine" --arg v "$1" --argjson rollback "$2" '{action:"start",machines:[$m],version:$v,rollback:$rollback}')"
}
wait_stage() {
    local last=
    for _ in {1..90}; do
        stage=$(api | jq -r '.data.tasks[0].stage')
        if [[ $stage != "$last" ]]; then echo "OTA $stage"; last=$stage; fi
        if [[ $stage == "$1" ]]; then return 0; fi
        case "$stage" in failed|rolled_back|rollback_failed|success) return 1;; esac
        sleep 2
    done
    return 1
}
publish wrong-version
start wrong-version false
wait_stage failed
[[ $(sha256sum "$exe" | cut -d' ' -f1) == "$original" ]]
api | jq -e '.data.tasks[0].detail | contains("运行自检失败")'
verify_device "$old" "$baseline" 错误版本拦截
cp target/debug/easytier-core "$root/candidate"
publish "$version"
start "$version" false
wait_stage success
verify_device "$version" "$root/candidate" 跨版本升级
start "$version" true
wait_stage success
[[ $(sha256sum "$exe" | cut -d' ' -f1) == "$original" ]]
verify_device "$old" "$baseline" 手动回滚
# 模拟候选文件通过自检后，正式服务无法启动。
cat > "/etc/systemd/system/$unit.d/95-simulate-start-failure.conf" <<EOF
[Service]
ExecStartPre=/bin/sh -c '! cmp -s $exe $root/candidate'
EOF
systemctl daemon-reload
start "$version" false
wait_stage rolled_back
[[ $(sha256sum "$exe" | cut -d' ' -f1) == "$original" ]]
verify_device "$old" "$baseline" 启动失败自动回滚
