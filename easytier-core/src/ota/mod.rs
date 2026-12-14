//! Linux OTA wire format. Every executable and activation is bound to a signed task.
use anyhow::{Result, bail, ensure};
use base64::{Engine, engine::general_purpose::STANDARD};
use ring::signature;
pub use ring::signature::Ed25519KeyPair;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use uuid::Uuid;

#[cfg(all(target_os = "linux", feature = "web-client"))]
pub mod device;

pub const MAX_SIZE: usize = 128 * 1024 * 1024;

pub fn digest(data: &[u8]) -> String {
    format!("{:x}", Sha256::digest(data))
}

pub fn architecture(data: &[u8]) -> Result<&'static str> {
    ensure!(
        data.len() >= 64
            && data.starts_with(b"\x7fELF")
            && data[5] == 1
            && data[6] == 1
            && matches!(data[7], 0 | 3)
            && matches!(&data[16..18], [2, 0] | [3, 0]),
        "仅支持小端 Linux ELF 可执行文件"
    );
    let (arch, off, entsize, count, min) = match (data[4], u16::from_le_bytes([data[18], data[19]]))
    {
        (1, 40) => (
            "arm",
            u32::from_le_bytes(data[28..32].try_into()?) as usize,
            42,
            44,
            32,
        ),
        (2, machine @ (62 | 183)) => (
            if machine == 62 { "x86_64" } else { "aarch64" },
            usize::try_from(u64::from_le_bytes(data[32..40].try_into()?))?,
            54,
            56,
            56,
        ),
        _ => bail!("不支持该 CPU 架构或程序位数"),
    };
    let size = u16::from_le_bytes(data[entsize..entsize + 2].try_into()?) as usize;
    let n = u16::from_le_bytes(data[count..count + 2].try_into()?) as usize;
    ensure!(
        size == min
            && n > 0
            && off <= data.len()
            && n <= (data.len() - off) / size
            && data[off..off + n * size]
                .chunks_exact(size)
                .any(|p| p[..4] == [1, 0, 0, 0]),
        "ELF 加载段无效"
    );
    Ok(arch)
}

#[derive(Clone, Serialize, Deserialize)]
pub struct Package {
    pub version: String,
    pub arch: String,
    pub sha256: String,
    pub size: u64,
}

#[derive(Clone, Serialize, Deserialize)]
pub struct Command {
    pub id: Uuid,
    pub machine: Uuid,
    pub runtime: Uuid,
    pub action: String,
    pub package: Package,
    pub url: String,
    pub expires: i64,
}

pub fn sign(key: &Ed25519KeyPair, command: &Command) -> Result<String> {
    let body = serde_json::to_vec(command)?;
    Ok(format!(
        "{}.{}",
        STANDARD.encode(&body),
        STANDARD.encode(key.sign(&body).as_ref())
    ))
}

pub fn key(bytes: &[u8]) -> Result<Ed25519KeyPair> {
    Ed25519KeyPair::from_pkcs8_maybe_unchecked(bytes)
        .map_err(|_| anyhow::anyhow!("OTA 签名密钥无效"))
}

pub fn verify(public: &[u8], wire: &str, machine: Uuid, runtime: Uuid) -> Result<Command> {
    let (body, sig) = wire
        .split_once('.')
        .ok_or_else(|| anyhow::anyhow!("缺少签名"))?;
    let body = STANDARD.decode(body)?;
    signature::UnparsedPublicKey::new(&signature::ED25519, public)
        .verify(&body, &STANDARD.decode(sig)?)
        .map_err(|_| anyhow::anyhow!("升级签名错误"))?;
    let cmd: Command = serde_json::from_slice(&body)?;
    ensure!(
        cmd.machine == machine
            && cmd.runtime == runtime
            && cmd.expires >= chrono::Utc::now().timestamp(),
        "升级任务已失效"
    );
    Ok(cmd)
}

#[derive(Clone, Default, Serialize, Deserialize)]
pub struct Report {
    pub arch: String,
    pub id: Option<Uuid>,
    pub stage: String,
    pub detail: String,
    pub bytes: u64,
    pub sha256: String,
    pub previous: Option<Package>,
}
