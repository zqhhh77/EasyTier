# EasyTier Linux OTA 部署与维护

**首次部署**先升级管理端、配置签名密钥和账号，再选一台设备安装支持 OTA 的 Core 并启用公钥。确认该设备可以升级和回滚后，再按架构分批接入其他设备。

**日常发版**在「设备管理 → 远程升级 → 版本管理」从电脑任意目录选择文件上传。**更新后台**只替换 Web 程序，保留原数据库、密钥、升级目录和服务配置。两种操作都不需要重新生成密钥。

| 位置 | 部署内容 | 需要保留 |
| --- | --- | --- |
| 管理服务器 | `easytier-web-embed`，包含管理页面 | 现有 Web 数据库、服务参数和整个 `ET_OTA_STORAGE` 目录 |
| Linux 设备 | 对应架构的 `easytier-core`、[启用脚本](../script/enable-ota.sh)、32 字节公钥 | 原服务、设备身份文件、配置和程序旁的 `.ota` 目录 |
| 管理员电脑 | 浏览器和待上传的 Linux 可执行文件 | 按架构区分文件，记录对应版本和 SHA256 |

## 1. 部署前核对

适用于原生 Linux、Ubuntu 和 Debian，要求 systemd 直接以 root 运行单个 easytier-core，使用 --config-server 连接本机用户体系的 Web 服务。当前支持小端 x86_64、AArch64 和 32 位 ARM。设备需具备 curl、timeout、systemd-run 和正确的系统时间。

| 配置项 | 本文示例 | 核对方式 |
| --- | --- | --- |
| 设备启动参数 | `--config-server udp://115.28.184.80:22020/tdt` | 沿用设备原参数，UDP 连接负责管理指令 |
| 下载地址 | `http://115.28.184.80:11211` | 11211 是默认示例，填写设备可访问的 Web 地址，文件通过 HTTP 或 HTTPS 下载 |
| Web 服务名 | `easytier-web-embed.service` | 替换为管理机上实际运行 Web 的单元名 |
| 设备服务名 | `tdt-sdwan.service` | 运行 `/opt/tdt-sdwan/tdt-sdwan` |
| OTA 用户 ID | `1` | 查询当前 Web 数据库，使用设备所属账号的数字 ID |

在两端分别用 `systemctl list-units --type=service --all '*easytier*' 'tdt-sdwan.service'` 查找服务，用 `systemctl cat 服务名` 核对启动路径、参数和工作目录。设备的 UDP 管理连接正常时，仍需单独确认下载地址可达。可从设备执行以下检查。

```bash
curl -fsS --connect-timeout 5 -o /dev/null http://115.28.184.80:11211/
command -v curl timeout systemd-run
uname -m
```

AMD64 和 Intel 64 对应 `x86_64`，ARM64 对应 `aarch64`。32 位 ARM 还需匹配设备 ABI 和运行库。32 位 x86 暂不支持。最终以运行中 Core 上报的架构及候选程序自检结果为准。

### 服务器安全组与设备防火墙

本文由 `115.28.184.80` 上的 `easytier-web-embed` 提供设备管理、内置接入点（Gateway）和 OTA。同机可选运行一个 Core 用于联调。使用默认监听端口、设备直连 Web 时，按下表放行。

| 服务器入站端口 | 访问来源 | 用途 |
| --- | --- | --- |
| UDP 22020 | 设备 | 注册、心跳、配置下发、OTA 指令和组网接入，启用中继后也复用此端口 |
| TCP 11211 | 设备和管理员电脑 | 设备下载升级包，管理员访问 Web 后台和 API |

### 没有公网 IP 的设备如何接入

**运行 `easytier-core` 无需公网 IP，也无需在设备路由器上手动映射 11010。** 使用 4G、5G 或内网宽带的设备可直接按第 3 节部署。

1. 设备主动访问 `115.28.184.80` 的 UDP 22020 注册并接收配置，升级时主动访问 TCP 11211 下载文件。防火墙需允许这些出站连接和返回流量。
2. 加入同一虚拟网络后，设备可尝试通过 NAT 打洞建立 P2P 直连。打洞和直连会访问其他地址和端口，设备出站规则需允许相应流量。若后台显示在线但虚拟 IP 不通，应检查直连和中继条件，参见第 2 节。

### 什么时候需要开放公网 11010？

**只有其他节点需要通过本机公网地址的 11010 端口接入时，才放行对应协议。** 判断依据是实际配置的组网入口。即使 Core 在本机监听 11010，也可以保持公网入站关闭。

| 本机部署方式 | 组网入口 | 本机公网 11010 |
| --- | --- | --- |
| Web 启用内置接入点，可选开启中继 | 本机 UDP 22020 | 无需开放 |
| Web 启用内置接入点，同机 Core 仅作联调成员 | 本机 UDP 22020 | 无需开放 |
| 仅运行 Core，作为普通成员连接其他节点 | 其他节点提供 | 无需开放 |
| Core 提供公网组网入口，无论是否同机部署 Web | 本机 `udp://公网地址:11010` 或 `tcp://公网地址:11010` | 按入口协议放行 UDP 或 TCP |

如果入口位于路由器后，还需将对应的公网端口转发到入口主机。使用其他公网端口时，按实际端口放行。

## 2. 首次配置管理端

将支持 OTA 的 `easytier-web-embed` 部署到原服务使用的位置。先核对现有数据库路径，避免因切换工作目录创建空库。若服务没有显式指定数据库，默认文件名为 `et.db`。在该数据库执行只读查询。

```sql
SELECT id, username FROM users WHERE username = 'tdt';
```

### 生成签名密钥

以运行 easytier-web-embed 的系统用户创建专用可写目录和 Ed25519 密钥。目录应位于 Web 静态文件目录之外。已有签名密钥时保留原文件。

```bash
set -euo pipefail
umask 077
dir=/var/lib/easytier-web/ota
mkdir -p "$dir"
chmod 700 "$dir"
if [ ! -e "$dir/signing.der" ]; then
    openssl genpkey -algorithm ED25519 -outform DER -out "$dir/signing.der"
fi
openssl pkey -inform DER -in "$dir/signing.der" -pubout -outform DER | tail -c 32 > "$dir/public.key"
test "$(wc -c < "$dir/public.key")" -eq 32
sha256sum "$dir/public.key"
```

只将 32 字节的 public.key 通过可信渠道分发给设备。妥善备份 signing.der。持有私钥或管理账号的人能在设备上部署以 root 权限运行的程序。

### 配置 Web 服务

运行 `sudo systemctl edit easytier-web-embed.service`，写入以下内容。将数字 1 换成上一步查询到的 ID。当前每个 Web 进程只允许一个指定账号管理 OTA。

```ini
[Service]
Environment=ET_GATEWAY_PEER_URL=udp://115.28.184.80:22020
Environment=ET_OTA_STORAGE=/var/lib/easytier-web/ota
Environment=ET_OTA_USER_ID=1
Environment=ET_OTA_DOWNLOAD_BASE=http://115.28.184.80:11211
Environment=ET_HEARTBEAT_MIN_RESPONSE_MS=15000
Environment=ET_HEARTBEAT_TIMEOUT_MS=45000
```

接入点地址填写设备可达的公网地址，不带账号路径 `/tdt`。命令行启动时，等效参数为 `--gateway-peer-url udp://115.28.184.80:22020`。内置接入点要求集中管理模式，不能同时指定外部 `--webhook-url`。仅做设备管理和 OTA 时可省略 `ET_GATEWAY_PEER_URL`。

**默认关闭业务数据中继**，可省略 `ET_GATEWAY_RELAY_DATA`。如果设备无法 P2P 直连且没有其他中继，两端可能无法互通。需要由本机中继时，在上述服务配置中增加 `Environment=ET_GATEWAY_RELAY_DATA=true` 并重启服务，视频等中继流量会占用服务器带宽。

若浏览器通过不同域名或端口访问，另设 `ET_OTA_ORIGIN` 为浏览器地址的协议、主机和端口，不带路径或末尾斜杠。推荐 HTTPS。反向代理需转发 `/api/v1/ota` 及其子路径和 `/ota-files/`，允许所需的上传大小和 Range 请求。服务端单文件上限 128 MiB。

```bash
sudo systemctl daemon-reload
sudo systemctl restart easytier-web-embed.service
sudo systemctl is-active easytier-web-embed.service
sudo ss -lunp 'sport = :22020'
sudo ss -ltnp 'sport = :11211'
```

确认 Web 进程监听上述两个端口。在 Web 后台创建网络时选择「接入点」（Gateway），将设备加入同一网络后，用两台设备的虚拟 IP 测试互通。现场设备仍使用 `--config-server udp://115.28.184.80:22020/tdt`。

### 可选：在管理服务器上运行 Core 联调

内置接入点不会给服务器操作系统创建 TUN 网卡。需要从服务器访问现场设备的虚拟 IP 时，可在同机前台启动一个普通成员。以下命令假设 Web 和 Core 共享主机网络，Web 的 UDP 22020 可通过本机回环地址访问。

```bash
sudo /opt/easytier/easytier-core --config-server udp://127.0.0.1:22020/tdt
```

在 Web 后台将测试节点加入现场设备所在的虚拟网络。另开终端，执行 `ping -c 3 10.126.126.2`，将示例 IP 换成允许 ICMP 的现场设备虚拟 IP。测试结束后在原终端按 Ctrl+C 停止测试 Core，Web 和内置接入点继续运行。

回环地址仅用于本机注册。若测试节点在线但无法加入网络，先确认服务器能访问下发的接入点地址 `udp://115.28.184.80:22020`。部分云网络不支持通过自身公网 IP 回连。

使用指定账号登录并打开「设备管理 → 远程升级」。确认能加载版本管理和升级记录。首次部署时列表可以为空。

- 上传包存储在 ET_OTA_STORAGE 下，以 SHA256 为文件名。catalog.json 保存版本、任务、下载凭证和历史。一个目录仅供一个 Web 进程使用。
- Web 默认协商 15 秒周期和 45 秒 RPC 超时。显式配置优先，超时至少比周期大 5 秒。旧客户端沿用兼容响应策略。
- 设备首次上线和 OTA 状态变化时携带完整报告。无变化时沿用普通心跳，设备实例变化仍会提前上报。Web 仅在升级窗口可见且有任务时每 15 秒刷新。

## 3. 在 /opt/tdt-sdwan 全新部署设备端

以下步骤在每台 Linux 设备上执行一次。使用一个 `tdt-sdwan.service` 运行 Core，升级时由 systemd 临时启动切换进程。首次配置会重启服务，建议保留独立运维通道。

### 3.1 安装程序、初始化脚本和公钥

先将对应设备架构的 `easytier-core`、仓库中的 [enable-ota.sh](../script/enable-ota.sh) 和第 2 节生成的 `public.key` 放到设备上的同一临时目录。进入该目录执行以下命令。管理端私钥 `signing.der` 始终留在管理服务器。

```bash
sudo install -d -o root -g root -m 0755 /opt/tdt-sdwan
sudo install -o root -g root -m 0755 easytier-core /opt/tdt-sdwan/tdt-sdwan
sudo install -o root -g root -m 0755 enable-ota.sh /opt/tdt-sdwan/
sudo install -o root -g root -m 0600 public.key /opt/tdt-sdwan/public.key
sudo sha256sum /opt/tdt-sdwan/public.key
/opt/tdt-sdwan/tdt-sdwan --ota-check --config-server udp://115.28.184.80:22020/tdt
```

确认公钥摘要与管理端一致，程序输出 `OTA1`、设备架构和完整版本号后再继续。`/opt/tdt-sdwan` 及上级目录须归 root 所有，组用户和其他用户不能写入。安装目录所在文件系统需允许执行程序和创建硬链接。

### 3.2 创建服务、指定设备上报名称并设置开机自启

以下命令创建 `/etc/systemd/system/tdt-sdwan.service`。执行前将 `ET_HOSTNAME` 的示例值 `TDT-001` 换成本机的设备编号。该设置不会修改 Linux 系统主机名。若要沿用系统主机名，删除整行 `Environment=ET_HOSTNAME=TDT-001`。使用其他配置服务器或账号时，请同步调整自检命令和 `ExecStart` 中的地址。

```bash
sudo tee /etc/systemd/system/tdt-sdwan.service >/dev/null <<'EOF'
[Unit]
Description=TDT SD-WAN
After=network-online.target
Wants=network-online.target

[Service]
Type=simple
User=root
WorkingDirectory=/opt/tdt-sdwan
Environment=ET_HOSTNAME=TDT-001
ExecStart=/opt/tdt-sdwan/tdt-sdwan --config-server udp://tdtwan.tdtchina.cn:22020/tdt
Restart=always
RestartSec=5
LimitNOFILE=1048576

[Install]
WantedBy=multi-user.target
EOF
sudo systemctl daemon-reload
sudo systemctl enable --now tdt-sdwan.service
sudo systemctl is-active tdt-sdwan.service
```

确认返回 `active` 且设备已出现在 Web 设备列表。初始化脚本会读取运行中主进程的路径和参数，因此需要先启动 Core。

**后续改名**时，修改 `/etc/systemd/system/tdt-sdwan.service` 中的 `ET_HOSTNAME` 值，然后执行以下命令。

```bash
sudo systemctl daemon-reload
sudo systemctl restart tdt-sdwan.service
```

设备重新上线后，在 Web 设备列表核对上报的主机名。若已设置设备别名，列表优先显示别名，主机名显示在别名下方。

### 3.3 启用 OTA 并验收

```bash
sudo bash /opt/tdt-sdwan/enable-ota.sh tdt-sdwan.service /opt/tdt-sdwan/public.key
sudo systemctl restart tdt-sdwan.service
sudo systemctl status tdt-sdwan.service --no-pager
sudo systemctl cat tdt-sdwan.service
sudo ls -lah /opt/tdt-sdwan/tdt-sdwan.ota/
```

脚本自动生成 `/etc/systemd/system/tdt-sdwan.service.d/90-easytier-ota.conf`。在 `systemctl cat` 输出中核对以下配置，无需手动再写一次。

```ini
[Service]
Environment=ET_OTA_DIR=/opt/tdt-sdwan/tdt-sdwan.ota
Environment=ET_OTA_UNIT=tdt-sdwan.service
Environment=ET_OTA_EXE=/opt/tdt-sdwan/tdt-sdwan
ExecStartPre=/opt/tdt-sdwan/tdt-sdwan.ota/updater --ota-recover
```

设备自动维护 `/opt/tdt-sdwan/tdt-sdwan.ota/`。首次启用后应看到 `public.key` 和 `updater`，任务文件和历史版本在升级时生成。后续仍上传构建产物 `easytier-core`，升级和回滚沿用设备上的 `tdt-sdwan` 文件名和服务名。

| 文件 | 用途 |
| --- | --- |
| public.key | 验证管理端签名 |
| updater | 基础程序硬链接，供原服务 ExecStartPre 在中断后恢复 |
| `part` | 下载和自检使用的候选程序，无扩展名 |
| `previous.new` | 更新 `previous` 时使用的临时文件 |
| `restore` | 回滚时用于恢复原程序的临时文件 |
| pending、state、switch | 本次任务、进度和未提交的切换标记 |
| backup、previous | 切换前备份和上一个可手动恢复的版本 |

设备将升级包下载到 `/opt/tdt-sdwan/tdt-sdwan.ota/part`。校验和自检通过后，切换程序将 `part` 原子重命名为 `/opt/tdt-sdwan/tdt-sdwan`，替换当前程序。回滚时，`restore` 也会替换到同一路径。切换期间请勿手动改名或删除这些文件。

**验收**在「设备升级」页刷新，确认原设备 ID、运行版本、架构和网络实例正常。首次上报需等待鉴权和心跳完成。设备显示「未上报 OTA 能力」时先排查，暂缓批量升级。

## 4. 日常升级与手动回滚

1. 在设备列表打开「远程升级 → 版本管理」，选择解压后的 Linux `easytier-core`。新版程序包含 `.easytier.ota` 区段，浏览器会显示编译目标、大小并自动填入只读版本号。点击「上传」后，后台会独立核对文件中的版本和架构。旧包没有该区段时，按提示填写完整版本号。可在架构匹配的可信构建机上运行 `./easytier-core --ota-check --config-server udp://127.0.0.1:22020/test` 查看输出的最后一项。不要在服务器上执行来源不明的上传文件。
2. 核对文件架构和 SHA256 后发布。同一版本每种架构只允许一个已发布文件。
3. 选择目标版本和设备。每个架构先试一台，每批任务最多五台并发。失败后可取消等待中的任务，排除原因后重新发起。
4. 设备校验签名、大小、摘要和 ELF 架构，直接运行候选程序的 --ota-check 并传入原参数。检查程序能否加载、启动参数、配置服务器地址和版本。实际网络恢复在正式切换后检查。
5. 通过自检并收到签名切换确认后，用 systemd-run 临时执行旧程序，停止原服务并原子替换文件。没有额外常驻服务。切换期间网络会短暂中断。
6. 新进程需要以原设备身份重新连接、恢复原运行实例、收到签名心跳确认并稳定运行 30 秒。120 秒内未通过则恢复旧文件。断电后原服务在启动前检查未完成的切换。可在「升级记录」查看设备上报的状态及原因。
7. 升级成功后可从设备行选择手动回滚。回滚同样进行文件校验、自检和健康确认。

## 5. 更新管理后台

1. 对待发布的提交运行下方跨版本回归。确认任务记录中没有正在切换或等待健康确认的设备，避免 Web 停机触发设备回滚。
2. 记录原 Web 服务的运行用户、工作目录、数据库路径和环境变量。停服后备份旧 Web 程序、数据库及其 SQLite 辅助文件、整个 OTA 目录和 systemd 配置。备份需限制访问。
3. 替换原路径下的 `easytier-web-embed`，保留原权限和参数，再启动服务。尤其要保留 `signing.der`，换用新私钥后旧设备将拒绝签名。
4. 登录确认设备重新上线、历史版本和任务可查。选一台旧设备验证升级与回滚。若后台启动异常，检查日志与数据库迁移情况，必要时停服后恢复配套备份。设备页的「回滚」只恢复设备 Core。

### 跨版本 CI

将待测提交推送到 ota-debug 分支触发 OTA Linux debug。工作流进入仓库默认分支后，也可在 Actions 中选择 Run workflow 和待测分支。重新运行旧记录会测试旧提交。

Ubuntu x86_64 运行器用当前提交构建 Web 和目标 Core，用固定提交 f6d3dc34 的 Core 模拟已部署设备。首次运行或缓存失效时构建旧版，按完整提交哈希缓存。工作流检查错误版本拦截、跨版本升级、手动回滚和正式启动失败后的自动回滚，每次核对设备身份、上报版本、摘要、实际文件和服务状态。结果见运行记录的 Summary。仅在调整兼容性基准时更新工作流中的 OTA_BASELINE。ARM 设备需使用对应目标另行验证。

查看[工作流配置](../.github/workflows/ota-debug.yml)、[联调脚本](../.github/ota-smoke.sh)和[已通过的跨版本测试记录](https://github.com/zqhhh77/EasyTier/actions/runs/49431534879)。调试产物为 Linux x86_64，保留 3 天。

## 6. 故障定位

| 现象 | 优先检查 |
| --- | --- |
| 提示无升级权限或 OTA 未启用 | 核对用户 ID、浏览器来源、Web 运行用户对目录的读写权限和签名私钥。修改配置后重启 Web |
| 设备在线但未上报 OTA 能力 | 核对实际服务名、基础版自检结果、原服务是否加载 `90-easytier-ota.conf`，并检查公钥与 `updater` 是否存在 |
| 文件下载失败 | 从设备检查下载地址、代理转发、证书和磁盘空间，确认任务仍有效 |
| 签名错误或任务过期 | 比对两端公钥 SHA256，检查两端时间，确认后台更新时沿用了原私钥 |
| 运行自检失败 | 对照完整版本字符串，包括提交号和日期。检查架构、动态加载器、运行库与目录执行权限 |
| 已自动回滚 | 查看「升级记录」里的失败原因，检查服务启动日志、原设备身份、管理连接及网络实例恢复情况 |
| 回滚失败或重启后仍离线 | 通过独立运维通道检查服务及 `.ota` 目录，保留状态文件和备份，避免覆盖正在恢复的任务 |

分别在管理服务器和设备上查看最近日志。对外分享前遮盖配置服务器令牌、下载凭证等敏感内容。

```bash
sudo journalctl -u easytier-web-embed.service -n 100 --no-pager
sudo journalctl -u tdt-sdwan.service -n 100 --no-pager
```
