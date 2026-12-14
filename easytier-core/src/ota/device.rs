use super::*;
use crate::proto::web::HeartbeatRequest;
use anyhow::{Context, anyhow};
use std::{
    env, fs,
    io::Write,
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
    process::Command as Process,
    sync::OnceLock,
    thread,
    time::{Duration, Instant},
};

#[derive(Serialize, Deserialize)]
struct Job {
    command: Command,
    original: Package,
    networks: Vec<Uuid>,
    args: Vec<String>,
}

fn dir() -> Option<PathBuf> {
    env::var_os("ET_OTA_DIR")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
}
fn read<T: serde::de::DeserializeOwned>(path: &Path) -> Result<T> {
    Ok(serde_json::from_slice(&fs::read(path)?)?)
}
fn save(path: &Path, value: &impl Serialize) -> Result<()> {
    let tmp = path.with_extension("tmp");
    let mut f = fs::File::create(&tmp)?;
    f.write_all(&serde_json::to_vec(value)?)?;
    f.sync_all()?;
    fs::rename(tmp, path)?;
    sync_parent(path)
}

static CURRENT: OnceLock<String> = OnceLock::new();
static NETWORKS: std::sync::Mutex<Vec<Uuid>> = std::sync::Mutex::new(Vec::new());
static VERSION: OnceLock<String> = OnceLock::new();

pub fn report(req: &mut HeartbeatRequest) {
    let Some(root) = dir() else { return };
    if !root.join("public.key").is_file() || !root.join("updater").is_file() {
        return;
    }
    let sha = CURRENT.get_or_init(|| {
        fs::read("/proc/self/exe")
            .map(|b| digest(&b))
            .unwrap_or_default()
    });
    if sha.is_empty() {
        return;
    }
    VERSION.get_or_init(|| req.easytier_version.clone());
    let networks = req
        .running_network_instances
        .iter()
        .copied()
        .map(Uuid::from)
        .collect();
    *NETWORKS.lock().unwrap() = networks;
    let mut state: Report = read(&root.join("state")).unwrap_or_default();
    state.arch = env::consts::ARCH.into();
    state.sha256 = sha.clone();
    state.previous = read(&root.join("previous.json")).ok();
    if state.stage == "downloading" {
        state.bytes = fs::metadata(root.join("part"))
            .map(|m| m.len())
            .unwrap_or(0);
    }
    req.ota_report = serde_json::to_string(&state).ok();
}

pub fn receive(wire: &str, machine: Uuid, runtime: Uuid) {
    let Some(root) = dir() else { return };
    if let Err(e) = accept(&root, wire, machine, runtime) {
        tracing::warn!(%e,"OTA 指令处理失败");
    }
}
fn accept(root: &Path, wire: &str, machine: Uuid, runtime: Uuid) -> Result<()> {
    let cmd = verify(&fs::read(root.join("public.key"))?, wire, machine, runtime)?;
    ensure!(
        cmd.package.arch == env::consts::ARCH && cmd.package.size <= MAX_SIZE as u64,
        "升级包不兼容"
    );
    let state: Report = read(&root.join("state")).unwrap_or_default();
    if matches!(cmd.action.as_str(), "install" | "rollback") {
        if state.id == Some(cmd.id) || root.join("pending").exists() {
            return Ok(());
        }
        let sha = CURRENT.get().context("缺少运行程序摘要")?;
        let original = Package {
            version: VERSION.get().context("缺少版本")?.clone(),
            arch: env::consts::ARCH.into(),
            sha256: sha.clone(),
            size: fs::metadata("/proc/self/exe")?.len(),
        };
        let job = Job {
            command: cmd,
            original,
            networks: NETWORKS.lock().unwrap().clone(),
            args: env::args().skip(1).collect(),
        };
        save(&root.join("pending"), &job)?;
        let root = root.to_owned();
        thread::spawn(move || {
            if let Err(e) = prepare(&job, &root) {
                let cancelled = read::<Uuid>(&root.join("cancel")).ok() == Some(job.command.id);
                let _ = save(
                    &root.join("state"),
                    &Report {
                        id: Some(job.command.id),
                        stage: if cancelled { "cancelled" } else { "failed" }.into(),
                        detail: format!("{e:#}"),
                        ..Default::default()
                    },
                );
                let _ = fs::remove_file(root.join("part"));
                let _ = fs::remove_file(root.join("pending"));
            }
        });
    } else if state.id == Some(cmd.id) && root.join("pending").exists() {
        let job: Job = read(&root.join("pending"))?;
        ensure!(
            job.command.id == cmd.id && job.command.package.sha256 == cmd.package.sha256,
            "任务不一致"
        );
        match cmd.action.as_str() {
            "healthy"
                if state.stage == "health_checking"
                    && CURRENT.get() == Some(&cmd.package.sha256) =>
            {
                let running = NETWORKS.lock().unwrap();
                if job.networks.iter().all(|id| running.contains(id)) {
                    save(
                        &root.join("healthy"),
                        &(cmd.id, std::process::id(), runtime),
                    )?;
                }
            }
            "activate" if state.stage == "ready" => save(&root.join("activate"), &cmd.id)?,
            "cancel" => save(&root.join("cancel"), &cmd.id)?,
            _ => (),
        }
    }
    Ok(())
}

fn systemctl(action: &str, unit: &str) -> Result<()> {
    ensure!(
        Process::new("systemctl")
            .args([action, unit])
            .status()?
            .success(),
        "服务操作失败 {action}"
    );
    Ok(())
}
fn marker(name: &str, id: Uuid) -> bool {
    read::<Uuid>(Path::new(name)).ok() == Some(id)
}
fn state(job: &Job, stage: &str, detail: &str) -> Result<()> {
    save(
        &dir().context("未设置升级目录")?.join("state"),
        &Report {
            id: Some(job.command.id),
            stage: stage.into(),
            detail: detail.into(),
            ..Default::default()
        },
    )
}
fn checked(path: &Path, pkg: &Package) -> Result<()> {
    ensure!(fs::metadata(path)?.len() == pkg.size, "文件大小不一致");
    let b = fs::read(path)?;
    ensure!(digest(&b) == pkg.sha256, "SHA256 校验失败");
    ensure!(architecture(&b)? == env::consts::ARCH, "CPU 架构不兼容");
    Ok(())
}
fn prepare(job: &Job, root: &Path) -> Result<()> {
    let cmd = &job.command;
    let exe = env::current_exe()?;
    checked(&exe, &job.original)?;
    let part = root.join("part");
    let _ = fs::remove_file(&part);
    if cmd.action == "rollback" {
        fs::copy(root.join("previous"), &part)?;
    } else {
        state(job, "downloading", "")?;
        for attempt in 0..4 {
            ensure!(
                read::<Uuid>(&root.join("cancel")).ok() != Some(cmd.id),
                "任务已取消"
            );
            let result = Process::new("curl")
                .current_dir(root)
                .args([
                    "-q",
                    "--proto",
                    "=http,https",
                    "--fail",
                    "--silent",
                    "--show-error",
                    "--connect-timeout",
                    "10",
                    "--max-time",
                    "180",
                    "--max-filesize",
                    &cmd.package.size.to_string(),
                    "-C",
                    "-",
                    "-o",
                    "part",
                    "--",
                    &cmd.url,
                ])
                .status()?;
            if result.success() {
                break;
            }
            ensure!(attempt < 3, "升级文件下载失败");
            thread::sleep(Duration::from_secs(2));
        }
    }
    state(job, "verifying", "")?;
    checked(&part, &cmd.package)?;
    fs::set_permissions(&part, fs::Permissions::from_mode(0o755))?;
    fs::File::open(&part)?.sync_all()?;
    state(job, "checking", "")?;
    let output = Process::new("timeout")
        .args(["-k", "2", "10"])
        .arg(&part)
        .arg("--ota-check")
        .args(&job.args)
        .output()?;
    let expected = format!("OTA1 {} {}", cmd.package.arch, cmd.package.version);
    ensure!(
        output.status.success()
            && String::from_utf8_lossy(&output.stdout)
                .lines()
                .any(|line| line == expected),
        "运行自检失败或实际版本不匹配 {}",
        String::from_utf8_lossy(&output.stderr)
            .chars()
            .take(240)
            .collect::<String>()
    );
    state(job, "ready", "")?;
    for _ in 0..120 {
        ensure!(
            read::<Uuid>(&root.join("cancel")).ok() != Some(cmd.id),
            "任务已取消"
        );
        if read::<Uuid>(&root.join("activate")).ok() == Some(cmd.id) {
            let status = Process::new("systemd-run")
                .args(["--collect", "--quiet", "--property=Type=exec"])
                .arg(format!("--setenv=ET_OTA_DIR={}", root.display()))
                .arg(format!("--setenv=ET_OTA_EXE={}", exe.display()))
                .arg(format!("--setenv=ET_OTA_UNIT={}", env::var("ET_OTA_UNIT")?))
                .arg(exe)
                .arg("--ota-apply")
                .status()?;
            ensure!(status.success(), "无法启动临时切换进程");
            return Ok(());
        }
        thread::sleep(Duration::from_secs(1));
    }
    bail!("等待管理端确认超时")
}

fn sync_parent(exe: &Path) -> Result<()> {
    let parent = exe.parent().context("程序路径无效")?;
    fs::File::open(if parent.as_os_str().is_empty() {
        Path::new(".")
    } else {
        parent
    })?
    .sync_all()?;
    Ok(())
}

fn switch(job: &Job, exe: &Path, unit: &str) -> Result<()> {
    state(job, "switching", "")?;
    systemctl("stop", unit)?;
    fs::rename("part", exe)?;
    sync_parent(exe)?;
    state(job, "health_checking", "")?;
    systemctl("start", unit)?;
    let start = Instant::now();
    let mut healthy = None;
    let mut since = start;
    while start.elapsed() < Duration::from_secs(120) {
        thread::sleep(Duration::from_secs(1));
        let Ok((id, pid, runtime)) = read::<(Uuid, u32, Uuid)>(Path::new("healthy")) else {
            continue;
        };
        if id != job.command.id {
            continue;
        }
        let status = Process::new("systemctl")
            .args(["show", "-p", "MainPID", "--value", unit])
            .output()?;
        if !status.status.success()
            || String::from_utf8_lossy(&status.stdout).trim() != pid.to_string()
        {
            healthy = None;
            continue;
        }
        if healthy != Some(runtime) {
            healthy = Some(runtime);
            since = Instant::now();
        }
        if since.elapsed() >= Duration::from_secs(30)
            && fs::metadata("healthy")?
                .modified()?
                .elapsed()
                .is_ok_and(|age| age < Duration::from_secs(25))
        {
            checked(exe, &job.command.package)?;
            return Ok(());
        }
    }
    bail!("120 秒内未通过新版本心跳和网络实例检查")
}

fn restore(job: &Job, exe: &Path, unit: &str, boot: bool, reason: &str) -> Result<()> {
    checked(Path::new("backup"), &job.original)?;
    if !boot {
        systemctl("stop", unit)?
    }
    let _ = fs::remove_file("restore");
    fs::hard_link("backup", "restore")?;
    fs::rename("restore", exe)?;
    sync_parent(exe)?;
    if !boot {
        let _ = systemctl("reset-failed", unit);
        systemctl("start", unit)?;
    }
    state(job, "rolled_back", reason)
}

pub fn run(recover: bool) -> Result<()> {
    let root = dir().context("未设置 ET_OTA_DIR")?;
    env::set_current_dir(&root)?;
    let lock = fs::File::create("lock")?;
    match lock.try_lock() {
        Ok(()) => (),
        Err(std::fs::TryLockError::WouldBlock) if recover => return Ok(()),
        Err(e) => return Err(e.into()),
    }
    let pending = Path::new("pending");
    if !pending.exists() {
        return Ok(());
    }
    let job: Job = read(pending)?;
    let exe = PathBuf::from(env::var_os("ET_OTA_EXE").context("未设置程序路径")?);
    let unit = env::var("ET_OTA_UNIT")?;
    ensure!(
        exe.is_absolute() && unit.ends_with(".service") && !unit.starts_with('-'),
        "服务配置错误"
    );
    if marker("switch", job.command.id) {
        if let Err(e) = restore(&job, &exe, &unit, recover, "升级被中断，恢复原版本") {
            let _ = state(&job, "rollback_failed", &e.to_string());
            return Err(e);
        }
        fs::remove_file("switch")?;
    } else if recover {
        if read::<Report>(Path::new("state"))
            .ok()
            .is_none_or(|r| r.id != Some(job.command.id) || r.stage != "success")
        {
            state(&job, "failed", "升级准备期间中断")?;
        }
    } else {
        let result = (|| -> Result<()> {
            checked(Path::new("part"), &job.command.package)?;
            ensure!(marker("activate", job.command.id), "未确认切换");
            checked(&exe, &job.original)?;
            let _ = fs::remove_file("backup");
            fs::hard_link(&exe, "backup")?;
            save(Path::new("switch"), &job.command.id)
        })();
        if let Err(e) = result {
            state(
                &job,
                if marker("cancel", job.command.id) {
                    "cancelled"
                } else {
                    "failed"
                },
                &format!("{e:#}"),
            )?;
        } else {
            let result = switch(&job, &exe, &unit).and_then(|()| {
                let _ = fs::remove_file("previous.new");
                fs::hard_link("backup", "previous.new")?;
                fs::rename("previous.new", "previous")?;
                save(Path::new("previous.json"), &job.original)
            });
            if let Err(e) = result {
                if let Err(err) = restore(&job, &exe, &unit, false, &format!("{e:#}")) {
                    let _ = state(&job, "rollback_failed", &err.to_string());
                    return Err(err);
                }
                fs::remove_file("switch")?;
            } else {
                fs::remove_file("switch")?;
                sync_parent(&root.join("switch"))?;
                state(&job, "success", "")?;
            }
        }
    }
    fs::remove_file(pending)?;
    sync_parent(&root.join("pending"))?;
    let _ = fs::remove_file("part");
    let _ = fs::remove_file("backup");
    Ok(())
}
