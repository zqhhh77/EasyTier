# Linux 远程升级

适用于原生 Linux、Ubuntu 和 Debian，要求 systemd 直接以 root 运行单个 easytier-core，使用 --config-server 连接本机用户体系的 Web 服务。当前支持小端 x86_64、AArch64 和 32 位 ARM。设备需具备 curl、timeout、systemd-run 和正确的系统时间。

## 管理端准备

以运行 easytier-web-embed 的系统用户创建专用可写目录和 Ed25519 密钥。目录应位于 Web 静态文件目录之外。已有签名密钥时保留原文件。

```bash
set -eu
umask 077
dir=/var/lib/easytier-web/ota
mkdir -p "$dir"
chmod 700 "$dir"
if [ ! -e "$dir/signing.der" ]; then
    openssl genpkey -algorithm ED25519 -outform DER -out "$dir/signing.der"
fi
openssl pkey -inform DER -in "$dir/signing.der" -pubout -outform DER | tail -c 32 > "$dir/public.key"
wc -c "$dir/public.key"
```

只将 32 字节的 public.key 通过可信渠道分发给设备。妥善备份 signing.der。持有私钥或管理账号的人能在设备上部署以 root 权限运行的程序。

在 Web 原服务中配置以下环境变量，重启 Web。示例中的数字 1 要换成设备所属账号在 users 表的实际 id。仅此账号能进行 OTA 操作。每个账号使用独立存储目录和密钥。

```ini
[Service]
Environment=ET_OTA_STORAGE=/var/lib/easytier-web/ota
Environment=ET_OTA_USER_ID=1
Environment=ET_OTA_DOWNLOAD_BASE=http://115.28.184.80:11211
Environment=ET_HEARTBEAT_MIN_RESPONSE_MS=15000
Environment=ET_HEARTBEAT_TIMEOUT_MS=45000
```

下载地址填写设备能访问的实际 HTTP 或 HTTPS 地址。若浏览器通过不同域名或端口访问，另设 ET_OTA_ORIGIN 为浏览器地址的协议、主机和端口，不带路径或末尾斜杠。推荐 HTTPS。反向代理需转发 /api/v1/ota 和 /ota-files/，允许所需的上传大小和 Range 请求。服务端单文件上限 128 MiB。

- 上传包存储在 ET_OTA_STORAGE 下，以 SHA256 为文件名。catalog.json 保存版本、任务、下载凭证和历史。一个目录仅供一个 Web 进程使用。
- Web 默认协商 15 秒周期和 45 秒 RPC 超时。显式配置优先，超时至少比周期大 5 秒。旧客户端沿用兼容响应策略。
- 设备首次上线和 OTA 状态变化时携带完整报告。无变化时沿用普通心跳，设备实例变化仍会提前上报。Web 仅在升级窗口可见且有任务时每 15 秒刷新。

## 设备首次启用

先按原部署方式安装本分支编译的基础版 easytier-core，确认服务正常上线。旧程序缺少 OTA 能力，首次安装需使用原有运维通道。确保没有多个服务共用同一个程序文件。脚本从现有服务主进程读取实际程序路径和参数，检查程序路径由 root 控制并直接运行自检。

```bash
sudo bash script/enable-ota.sh easytier.service /root/public.key
sudo systemctl restart easytier.service
sudo systemctl status easytier.service
```

将 easytier.service 换成实际服务名，包括可能的实例名。脚本为原服务写入 90-easytier-ota.conf，保留 ExecStart、设备身份和原有配置。设备程序若为 /opt/easytier/easytier-core，则工作目录为 /opt/easytier/easytier-core.ota，需允许执行文件、创建硬链接并与原程序处于同一文件系统。

| 文件 | 用途 |
| --- | --- |
| public.key | 验证管理端签名 |
| updater | 基础程序硬链接，供原服务 ExecStartPre 在中断后恢复 |
| part | 下载和自检使用的候选程序 |
| pending、state、switch | 本次任务、进度和未提交的切换标记 |
| backup、previous | 切换前备份和上一个可手动恢复的版本 |

## 执行升级

1. 在设备列表打开「远程升级」，进入「版本管理」。选择本地 Linux easytier-core 文件，填写程序实际版本。可信构建机器上可运行 `./easytier-core --ota-check --config-server udp://127.0.0.1:22020/test` 查看最后一项版本字符串。不要在服务器上执行来源不明的上传文件。
2. 核对文件架构和 SHA256 后发布。同一版本每种架构只允许一个已发布文件。
3. 选择目标版本和设备。每个架构先试一台，每批任务最多五台并发。失败后可取消等待中的任务，排除原因后重新发起。
4. 设备校验签名、大小、摘要和 ELF 架构，直接运行候选程序的 --ota-check 并传入原参数。检查程序能否加载、启动参数、配置服务器地址和版本。实际网络恢复在正式切换后检查。
5. 通过自检并收到签名切换确认后，用 systemd-run 临时执行旧程序，停止原服务并原子替换文件。没有额外常驻服务。切换期间网络会短暂中断。
6. 新进程需要以原设备身份重新连接、恢复原运行实例、收到签名心跳确认并稳定运行 30 秒。120 秒内未通过则恢复旧文件。断电后原服务在启动前检查未完成的切换。可在「升级记录」查看设备上报的状态及原因。
7. 升级成功后可从设备行选择手动回滚。回滚同样进行文件校验、自检和健康确认。

## 调试

将待测提交推送到 ota-debug 分支触发 OTA Linux debug。工作流进入仓库默认分支后，也可在 Actions 中选择 Run workflow 和待测分支。重新运行旧记录会测试旧提交。

Ubuntu x86_64 运行器用当前提交构建 Web 和目标 Core，用固定提交 f6d3dc34 的 Core 模拟已部署设备。首次运行或缓存失效时构建旧版，按完整提交哈希缓存。工作流检查错误版本拦截、跨版本升级、手动回滚和正式启动失败后的自动回滚，每次核对设备身份、上报版本、摘要、实际文件和服务状态。结果见运行记录的 Summary。仅在调整兼容性基准时更新工作流中的 OTA_BASELINE。ARM 设备需使用对应目标另行验证。
