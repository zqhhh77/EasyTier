use super::{AuthSession, ClientManager, authed_user_id};
use axum::{
    Json, Router,
    body::{Body, to_bytes},
    extract::{Path, Request},
    http::{HeaderMap, StatusCode, header},
    response::{IntoResponse, Response},
    routing::{get, post},
};
use easytier::proto::web::HeartbeatRequest;
use easytier_core::ota::{self, Command, Package, Report};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    env, fs,
    io::Write,
    path::PathBuf,
    sync::{Arc, Mutex, OnceLock},
};
use uuid::Uuid;

#[derive(Serialize, Deserialize, Clone)]
struct Release {
    #[serde(flatten)]
    package: Package,
    published: bool,
    notes: String,
}
#[derive(Serialize, Deserialize, Clone)]
struct Task {
    id: Uuid,
    batch: Uuid,
    machine: Uuid,
    hostname: String,
    original: String,
    package: Package,
    rollback: bool,
    stage: String,
    created: i64,
    updated: i64,
    detail: String,
    history: Vec<(i64, String)>,
    bytes: u64,
    token: Uuid,
    source: Uuid,
}
impl Task {
    fn done(&self) -> bool {
        matches!(
            self.stage.as_str(),
            "success" | "failed" | "cancelled" | "rolled_back" | "rollback_failed"
        )
    }
    fn advance(&mut self, stage: &str, detail: &str) {
        if self.stage != stage {
            self.updated = now();
            self.stage = stage.into();
            self.history.push((self.updated, self.stage.clone()));
        }
        self.detail = detail.into();
    }
}
#[derive(Serialize)]
struct Device {
    hostname: String,
    version: String,
    runtime: Uuid,
    seen: i64,
    report: Report,
}
#[derive(Default, Serialize, Deserialize)]
struct Catalog {
    #[serde(skip)]
    active: HashMap<Uuid, usize>,
    #[serde(skip)]
    devices: HashMap<Uuid, Device>,
    releases: Vec<Release>,
    tasks: Vec<Task>,
}
impl Catalog {
    fn index_active(&mut self) {
        self.active = self
            .tasks
            .iter()
            .enumerate()
            .filter(|(_, t)| !t.done())
            .map(|(i, t)| (t.machine, i))
            .collect();
    }
}
struct Center {
    dir: PathBuf,
    owner: i32,
    base: String,
    origin: String,
    key: ota::Ed25519KeyPair,
    data: Mutex<Catalog>,
}
fn now() -> i64 {
    chrono::Utc::now().timestamp()
}
fn center() -> Option<&'static Center> {
    static INSTANCE: OnceLock<Option<Center>> = OnceLock::new();
    INSTANCE
        .get_or_init(|| {
            let dir = PathBuf::from(env::var_os("ET_OTA_STORAGE")?);
            let load = || -> anyhow::Result<Center> {
                let owner = env::var("ET_OTA_USER_ID")?.parse()?;
                let base = env::var("ET_OTA_DOWNLOAD_BASE")?
                    .trim_end_matches('/')
                    .to_owned();
                let url = url::Url::parse(&base)?;
                anyhow::ensure!(
                    matches!(url.scheme(), "http" | "https")
                        && url.host().is_some()
                        && url.query().is_none()
                        && url.fragment().is_none()
                );
                let origin = env::var("ET_OTA_ORIGIN")
                    .unwrap_or_else(|_| url.origin().ascii_serialization());
                let key = ota::key(&fs::read(dir.join("signing.der"))?)?;
                let file = dir.join("catalog.json");
                let mut data: Catalog = if file.try_exists()? {
                    serde_json::from_slice(&fs::read(file)?)?
                } else {
                    Catalog::default()
                };
                data.index_active();
                Ok(Center {
                    dir,
                    owner,
                    base,
                    origin,
                    key,
                    data: Mutex::new(data),
                })
            };
            load()
                .map_err(|e| tracing::error!(%e,"OTA 初始化失败"))
                .ok()
        })
        .as_ref()
}
impl Center {
    fn persist(&self, data: &Catalog) -> std::io::Result<()> {
        let tmp = self.dir.join("catalog.tmp");
        let mut f = fs::File::create(&tmp)?;
        f.write_all(&serde_json::to_vec(data)?)?;
        f.sync_all()?;
        fs::rename(tmp, self.dir.join("catalog.json"))?;
        #[cfg(unix)]
        fs::File::open(&self.dir)?.sync_all()?;
        Ok(())
    }
}

fn eligible(tasks: &[Task], index: usize) -> bool {
    let t = &tasks[index];
    let mut count = 0;
    let mut active = 0;
    let mut tested = false;
    for other in &tasks[..index] {
        if other.batch != t.batch {
            continue;
        }
        count += 1;
        if other.stage != "success" {
            if other.done() || other.stage == "pending" {
                return false;
            }
            active += 1;
        } else if other.package.arch == t.package.arch {
            tested = true
        }
        if other.package.arch == t.package.arch && !tested && other.stage != "success" {
            return false;
        }
    }
    count == 0 || active < 5
}

pub(crate) fn heartbeat(
    user: i32,
    machine: Uuid,
    runtime: Uuid,
    req: &HeartbeatRequest,
) -> Option<String> {
    let c = center().filter(|c| c.owner == user)?;
    let mut data = c.data.lock().ok()?;
    if let Some(raw) = req.ota_report.as_deref() {
        if raw.len() > 4096 {
            return None;
        }
        let r: Report = serde_json::from_str(raw).ok()?;
        if !matches!(r.arch.as_str(), "aarch64" | "x86_64" | "arm") || r.sha256.len() != 64 {
            return None;
        }
        data.devices.insert(
            machine,
            Device {
                hostname: req.hostname.chars().take(100).collect(),
                version: req.easytier_version.clone(),
                runtime,
                seen: now(),
                report: r,
            },
        );
    }
    let dev = data
        .devices
        .get_mut(&machine)
        .filter(|d| d.runtime == runtime)?;
    dev.seen = now();
    let i = *data.active.get(&machine)?;
    if data.tasks[i].stage == "pending" && !eligible(&data.tasks, i) {
        return None;
    }
    let r = data.devices.get(&machine)?.report.clone();
    let t = &mut data.tasks[i];
    let old = t.stage.clone();
    let target = req.easytier_version == t.package.version && r.sha256 == t.package.sha256;
    let same = r.id == Some(t.id);
    let action = if !same {
        if t.source != runtime || t.package.arch != r.arch || t.original != req.easytier_version {
            if matches!(old.as_str(), "pending" | "sent" | "cancelling") {
                t.advance("failed", "设备已重启或版本改变，请重新创建任务")
            }
            ""
        } else if old == "cancelling" {
            if now() - t.updated > 120 {
                t.advance("cancelled", "");
                ""
            } else {
                "cancel"
            }
        } else if matches!(old.as_str(), "pending" | "sent") {
            t.advance("sent", "");
            if t.rollback { "rollback" } else { "install" }
        } else {
            ""
        }
    } else if matches!(
        r.stage.as_str(),
        "failed" | "cancelled" | "rolled_back" | "rollback_failed"
    ) {
        t.advance(&r.stage, &r.detail);
        ""
    } else if old == "cancelling" {
        "cancel"
    } else if matches!(r.stage.as_str(), "health_checking" | "success")
        && target
        && runtime != t.source
    {
        t.advance(&r.stage, "");
        if r.stage == "health_checking" {
            "healthy"
        } else {
            ""
        }
    } else if r.stage == "ready" && runtime == t.source {
        t.advance("activating", "");
        "activate"
    } else {
        if matches!(
            r.stage.as_str(),
            "downloading" | "verifying" | "checking" | "switching"
        ) {
            t.advance(&r.stage, "");
            t.bytes = r.bytes.min(t.package.size);
        }
        ""
    };
    let command = Command {
        id: t.id,
        machine,
        runtime,
        action: action.into(),
        package: t.package.clone(),
        url: format!("{}/ota-files/{}", c.base, t.token),
        expires: now() + 120,
    };
    if t.done() {
        data.active.remove(&machine);
    }
    if old != data.tasks[i].stage
        && let Err(e) = c.persist(&data)
    {
        tracing::error!(%e,"OTA 进度保存失败");
        return None;
    }
    if action.is_empty() {
        return None;
    }
    ota::sign(&c.key, &command).ok()
}

fn fail(status: StatusCode, msg: &str) -> Response {
    (
        status,
        Json(json!({"code":status.as_u16(),"message":msg,"data":null})),
    )
        .into_response()
}
fn bad(msg: &str) -> Response {
    fail(StatusCode::BAD_REQUEST, msg)
}
fn io_error(_: std::io::Error) -> Response {
    fail(StatusCode::INTERNAL_SERVER_ERROR, "升级数据读写失败")
}
fn ok(data: Value) -> Response {
    Json(json!({"code":200,"message":"操作成功","data":data})).into_response()
}
async fn access(session: &AuthSession, h: &HeaderMap) -> Result<&'static Center, Response> {
    let uid = authed_user_id(session)
        .await
        .map_err(|_| fail(StatusCode::UNAUTHORIZED, "请先登录"))?;
    center()
        .filter(|c| {
            c.owner == uid
                && h.get("origin").is_none_or(|o| o == c.origin.as_str())
                && h.get("x-ota-request").is_some_and(|v| v == "1")
        })
        .ok_or_else(|| fail(StatusCode::FORBIDDEN, "当前账号无升级权限或 OTA 未启用"))
}
async fn summary(session: AuthSession, h: HeaderMap) -> Result<Response, Response> {
    let c = access(&session, &h).await?;
    let d = c.data.lock().unwrap();
    let tasks = d
        .tasks
        .iter()
        .rev()
        .map(|t| {
            let mut v = json!(t);
            v.as_object_mut().unwrap().remove("token");
            v
        })
        .collect::<Vec<_>>();
    Ok(ok(
        json!({"devices":d.devices,"releases":d.releases,"tasks":tasks,"now":now()}),
    ))
}
async fn upload(
    session: AuthSession,
    h: HeaderMap,
    Path(version): Path<String>,
    request: Request,
) -> Result<Response, Response> {
    let c = access(&session, &h).await?;
    if version.is_empty()
        || version.len() > 100
        || !version
            .bytes()
            .all(|v| v.is_ascii_alphanumeric() || b".-_+~".contains(&v))
    {
        return Err(bad("版本号格式错误"));
    }
    let bytes = to_bytes(request.into_body(), ota::MAX_SIZE)
        .await
        .map_err(|_| bad("升级文件读取失败或超过 128 MiB"))?;
    let arch = ota::architecture(&bytes)
        .map_err(|e| bad(&e.to_string()))?
        .to_string();
    if let Some(actual) =
        ota::embedded_version(&bytes, &arch).map_err(|_| bad("升级包的 ELF 节表或版本信息无效"))?
        && actual != version
    {
        return Err(bad("填写的版本号与升级包内置版本不一致"));
    }
    let sha256 = ota::digest(&bytes);
    let package = Package {
        arch,
        version,
        sha256,
        size: bytes.len() as u64,
    };
    let tmp = c.dir.join(Uuid::new_v4().to_string());
    tokio::fs::write(&tmp, bytes).await.map_err(io_error)?;
    let mut d = c.data.lock().unwrap();
    if d.releases
        .iter()
        .any(|p| p.package.sha256 == package.sha256)
    {
        let _ = fs::remove_file(tmp);
        return Err(bad("文件已存在"));
    }
    let path = c.dir.join(&package.sha256);
    fs::rename(tmp, &path).map_err(io_error)?;
    let result = json!(package);
    d.releases.push(Release {
        package,
        published: false,
        notes: String::new(),
    });
    if let Err(e) = c.persist(&d) {
        d.releases.pop();
        return Err(io_error(e));
    }
    Ok(ok(result))
}
#[derive(Deserialize)]
#[serde(tag = "action", rename_all = "snake_case")]
enum Change {
    Publish {
        sha256: String,
        notes: String,
    },
    Disable {
        sha256: String,
    },
    Delete {
        sha256: String,
    },
    Start {
        machines: Vec<Uuid>,
        version: String,
        rollback: bool,
    },
    Cancel {
        id: Uuid,
    },
}
fn schedule(
    d: &mut Catalog,
    machines: Vec<Uuid>,
    version: String,
    rollback: bool,
) -> Result<Value, Response> {
    if machines.is_empty() || machines.len() > 500 {
        return Err(bad("请选择 1 至 500 台设备"));
    }
    let batch = Uuid::new_v4();
    let mut tasks = Vec::<Task>::new();
    for machine in machines {
        let dev = d
            .devices
            .get(&machine)
            .filter(|dev| now() - dev.seen < 75)
            .ok_or_else(|| bad("设备离线或不支持升级"))?;
        if d.tasks
            .iter()
            .chain(&tasks)
            .any(|t| t.machine == machine && !t.done())
        {
            return Err(bad("设备已有未结束的任务"));
        }
        let package = if rollback {
            dev.report.previous.clone()
        } else {
            d.releases
                .iter()
                .find(|p| {
                    p.published && p.package.version == version && p.package.arch == dev.report.arch
                })
                .map(|p| p.package.clone())
        }
        .filter(|p| p.arch == dev.report.arch && p.sha256 != dev.report.sha256)
        .ok_or_else(|| bad("没有匹配的升级包或设备已经运行该文件"))?;
        tasks.push(Task {
            id: Uuid::new_v4(),
            batch,
            machine,
            hostname: dev.hostname.clone(),
            original: dev.version.clone(),
            package,
            rollback,
            stage: "pending".into(),
            created: now(),
            updated: now(),
            detail: String::new(),
            history: vec![(now(), "pending".into())],
            bytes: 0,
            token: Uuid::new_v4(),
            source: dev.runtime,
        });
    }
    for t in tasks {
        d.active.insert(t.machine, d.tasks.len());
        d.tasks.push(t);
    }
    Ok(json!({"batch":batch}))
}
async fn change(
    session: AuthSession,
    h: HeaderMap,
    body: Result<Json<Change>, axum::extract::rejection::JsonRejection>,
) -> Result<Response, Response> {
    let c = access(&session, &h).await?;
    let Json(change) = body.map_err(|_| bad("操作参数错误"))?;
    let mut d = c.data.lock().unwrap();
    let mut remove = None;
    let old = (d.tasks.clone(), d.releases.clone());
    let result = match change {
        Change::Publish { sha256, notes } => {
            if notes.len() > 4096 {
                return Err(bad("更新说明过长"));
            }
            let p = d
                .releases
                .iter()
                .find(|p| p.package.sha256 == sha256)
                .ok_or_else(|| bad("升级包不存在"))?;
            if d.releases.iter().any(|other| {
                other.published
                    && other.package.arch == p.package.arch
                    && other.package.version == p.package.version
            }) {
                return Err(bad("同一版本和架构只能发布一个文件"));
            }
            let p = d
                .releases
                .iter_mut()
                .find(|p| p.package.sha256 == sha256)
                .unwrap();
            p.published = true;
            p.notes = notes;
            Value::Null
        }
        Change::Disable { ref sha256 } | Change::Delete { ref sha256 } => {
            if d.tasks
                .iter()
                .any(|t| !t.done() && &t.package.sha256 == sha256)
            {
                return Err(bad("仍有任务使用此文件"));
            }
            let i = d
                .releases
                .iter()
                .position(|p| &p.package.sha256 == sha256)
                .ok_or_else(|| bad("升级包不存在"))?;
            if matches!(change, Change::Delete { .. }) {
                if d.releases[i].published {
                    return Err(bad("请先停用升级包"));
                }
                remove = Some(c.dir.join(sha256));
                d.releases.remove(i);
            } else {
                d.releases[i].published = false
            }
            Value::Null
        }
        Change::Start {
            machines,
            version,
            rollback,
        } => schedule(&mut d, machines, version, rollback)?,
        Change::Cancel { id } => {
            let t = d
                .tasks
                .iter_mut()
                .find(|t| t.id == id)
                .ok_or_else(|| bad("任务不存在"))?;
            match t.stage.as_str() {
                "pending" => t.advance("cancelled", ""),
                "sent" | "downloading" | "checking" | "verifying" => t.advance("cancelling", ""),
                _ => return Err(bad("该阶段不能取消")),
            }
            Value::Null
        }
    };
    d.index_active();
    if let Err(e) = c.persist(&d) {
        d.tasks = old.0;
        d.index_active();
        d.releases = old.1;
        return Err(io_error(e));
    }
    if let Some(path) = remove {
        fs::remove_file(path).map_err(io_error)?
    }
    Ok(ok(result))
}

async fn download(Path(token): Path<String>, h: HeaderMap) -> Result<Response, Response> {
    let invalid = || fail(StatusCode::FORBIDDEN, "下载凭证无效或任务已结束");
    let c = center().ok_or_else(invalid)?;
    let token = Uuid::parse_str(&token).map_err(|_| invalid())?;
    let package = c
        .data
        .lock()
        .unwrap()
        .tasks
        .iter()
        .find(|t| {
            t.token == token
                && matches!(t.stage.as_str(), "sent" | "downloading")
                && now() - t.created < 86400
                && !t.rollback
        })
        .map(|t| t.package.clone())
        .ok_or_else(invalid)?;
    use tokio::io::AsyncSeekExt;
    let mut file = tokio::fs::File::open(c.dir.join(&package.sha256))
        .await
        .map_err(io_error)?;
    let size = package.size;
    if file.metadata().await.map_err(io_error)?.len() != size {
        return Err(fail(StatusCode::INTERNAL_SERVER_ERROR, "升级文件大小异常"));
    }
    let mut headers = HeaderMap::new();
    let mut start = 0;
    let mut status = StatusCode::OK;
    if let Some(range) = h.get(header::RANGE) {
        start = range
            .to_str()
            .ok()
            .and_then(|v| {
                v.strip_prefix("bytes=")?
                    .strip_suffix('-')?
                    .parse::<u64>()
                    .ok()
            })
            .filter(|n| *n < size)
            .ok_or_else(|| fail(StatusCode::RANGE_NOT_SATISFIABLE, "下载范围无效"))?;
        file.seek(std::io::SeekFrom::Start(start))
            .await
            .map_err(io_error)?;
        status = StatusCode::PARTIAL_CONTENT;
        headers.insert(
            header::CONTENT_RANGE,
            format!("bytes {start}-{}/{size}", size - 1)
                .parse()
                .unwrap(),
        );
    }
    headers.insert(header::CONTENT_LENGTH, (size - start).into());
    headers.insert(
        header::CONTENT_TYPE,
        "application/octet-stream".parse().unwrap(),
    );
    let mut response = (
        status,
        headers,
        Body::from_stream(tokio_util::io::ReaderStream::with_capacity(file, 65536)),
    )
        .into_response();
    response.headers_mut().insert(
        header::CACHE_CONTROL,
        "no-store, no-transform".parse().unwrap(),
    );
    response
        .headers_mut()
        .insert(header::ACCEPT_RANGES, "bytes".parse().unwrap());
    Ok(response)
}

pub(super) fn router() -> Router<Arc<ClientManager>> {
    Router::new()
        .route("/api/v1/ota", get(summary).post(change))
        .route("/api/v1/ota/packages/{version}", post(upload))
        .route("/ota-files/{token}", get(download))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[tokio::test]
    async fn prepare_ci_database() {
        let Some(path) = env::var_os("OTA_TEST_TMP") else {
            return;
        };
        let root = PathBuf::from(path);
        let path = root.join("ota-test.db");
        assert!(!path.exists());
        let db = crate::db::Db::new(path.display()).await.unwrap();
        let password = Uuid::new_v4().to_string();
        let user = db
            .create_user_and_join_users_group("ota-test", password_auth::generate_hash(&password))
            .await
            .unwrap();
        fs::write(
            root.join("ota-test.json"),
            json!({"id":user.id,"username":"ota-test","password":password}).to_string(),
        )
        .unwrap();
    }
    fn fixture() -> (Catalog, Uuid) {
        let machine = Uuid::new_v4();
        let mut d = Catalog::default();
        d.devices.insert(
            machine,
            Device {
                hostname: "test".into(),
                version: "1".into(),
                runtime: Uuid::new_v4(),
                seen: now(),
                report: Report {
                    arch: "aarch64".into(),
                    ..Default::default()
                },
            },
        );
        d.releases.push(Release {
            package: Package {
                version: "2".into(),
                arch: "x86_64".into(),
                size: 1,
                sha256: "x".into(),
            },
            published: true,
            notes: String::new(),
        });
        (d, machine)
    }
    #[test]
    fn reject_wrong_arch_and_duplicate_jobs() {
        let (mut d, m) = fixture();
        assert!(schedule(&mut d, vec![m], "2".into(), false).is_err());
        assert!(d.tasks.is_empty());
        d.releases[0].package.arch = "aarch64".into();
        assert!(schedule(&mut d, vec![m], "2".into(), false).is_ok());
        assert!(schedule(&mut d, vec![m], "2".into(), false).is_err());
        d.tasks.push(d.tasks[0].clone());
        assert!(!eligible(&d.tasks, 1));
        d.tasks[0].advance("rolled_back", "");
        assert!(!eligible(&d.tasks, 1));
        d.tasks[0].advance("success", "");
        assert!(eligible(&d.tasks, 1));
    }
    #[test]
    fn reject_invalid_elf() {
        assert!(ota::architecture(b"not elf").is_err());
        let mut bytes = fs::read(env::current_exe().unwrap()).unwrap();
        if cfg!(target_os = "linux") && matches!(env::consts::ARCH, "x86_64" | "arm" | "aarch64") {
            assert_eq!(ota::architecture(&bytes).unwrap(), env::consts::ARCH);
            bytes[4] = 0;
            assert!(ota::architecture(&bytes).is_err());
        }
    }
}
