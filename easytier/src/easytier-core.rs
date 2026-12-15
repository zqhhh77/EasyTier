use easytier::core;

// 仅在 Core 二进制写入版本和编译目标，管理端无需运行上传文件。
#[cfg(all(target_os = "linux", feature = "ring-crypto"))]
#[used]
#[unsafe(link_section = ".easytier.ota")]
static OTA_INFO: [u8; easytier::common::constants::EASYTIER_VERSION.len()
    + 1
    + env!("EASYTIER_BUILD_TARGET").len()] = {
    const VERSION: &[u8] = easytier::common::constants::EASYTIER_VERSION.as_bytes();
    const TARGET: &[u8] = env!("EASYTIER_BUILD_TARGET").as_bytes();
    let mut bytes = [0; VERSION.len() + 1 + TARGET.len()];
    let (version, rest) = bytes.split_at_mut(VERSION.len());
    version.copy_from_slice(VERSION);
    rest[0] = b'\n';
    rest.split_at_mut(1).1.copy_from_slice(TARGET);
    bytes
};

#[cfg(all(feature = "mimalloc", not(feature = "jemalloc")))]
use mimalloc::MiMalloc;

#[cfg(all(feature = "mimalloc", not(feature = "jemalloc")))]
#[global_allocator]
static GLOBAL_MIMALLOC: MiMalloc = MiMalloc;

#[cfg(feature = "jemalloc")]
#[global_allocator]
static ALLOC: jemallocator::Jemalloc = jemallocator::Jemalloc;

#[allow(non_upper_case_globals)]
#[unsafe(export_name = "malloc_conf")]
pub static malloc_conf: &[u8] = concat!(
    cfg_select! {
        feature = "jemalloc-prof" => { "prof:true,prof_active:true,lg_prof_sample:19," }
        _ => { "" }
    },
    "dirty_decay_ms:1000,muzzy_decay_ms:1000,",
    cfg_select! {
        all(feature = "jemalloc", target_os = "linux", target_pointer_width = "64") => {
            "retain:true,background_thread:true"
        }
        _ => { "retain:false" }
    },
    "\0",
)
.as_bytes();

rust_i18n::i18n!("locales", fallback = "en");

#[tokio::main(flavor = "current_thread")]
async fn main() -> std::process::ExitCode {
    #[cfg(all(target_os = "linux", feature = "ring-crypto"))]
    std::hint::black_box(&OTA_INFO);
    core::main().await
}
