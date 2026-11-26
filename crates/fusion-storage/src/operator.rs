//! opendal Operator 工厂（fs / oss / s3 / obs，feature 透传）。

use opendal::Operator;
use opendal::layers::LoggingLayer;

use crate::config::StorageConfig;

/// 从配置构造 opendal `Operator`（统一挂 `LoggingLayer`）。
///
/// 后端分支的编译面由 cargo feature 决定；错误三分级（MUST NOT 混淆，防排障误导）：
/// 1. 后端已知但 feature 未启用 → 指向 enable fusion-storage feature；
/// 2. 后端未知 → Unsupported storage backend；
/// 3. 分支内构造失败 → 各后端的具体失败原因。
///
/// fs 后端 `root` 必填：本 crate 不设默认 root（消费方各有取值，装配期注入）；
/// 云后端 `root` 缺省 `/`（对象存储自然命名空间根）。
///
/// # Errors
///
/// 后端不支持 / feature 未启用 / root 缺失（fs）/ Operator 构造失败时返回错误描述。
pub fn build_operator(config: &StorageConfig) -> Result<Operator, String> {
  let op = match config.backend.as_str() {
    "fs" => build_fs(config)?,
    "oss" => build_oss(config)?,
    "s3" => build_s3(config)?,
    "obs" => build_obs(config)?,
    "cos" => build_cos(config)?,
    other => return Err(format!("Unsupported storage backend: '{other}'. Use fs, oss, s3, obs, or cos.")),
  };

  Ok(op.layer(LoggingLayer::default()))
}

/// feature 未启用的后端分支统一错误（区别于「后端不支持」）。
/// 仅在存在未启用后端（即任一 not-branch 桩参与编译）时被引用。
#[cfg(not(all(feature = "fs", feature = "oss", feature = "s3", feature = "obs", feature = "cos")))]
fn backend_feature_disabled(name: &str) -> String {
  format!("storage backend '{name}' is not compiled in: enable the fusion-storage cargo feature '{name}'")
}

#[cfg(feature = "fs")]
fn build_fs(config: &StorageConfig) -> Result<Operator, String> {
  let root = config.root.as_deref().ok_or_else(|| {
    "fs backend requires 'root' to be set: fusion-storage sets no default; inject it during config assembly".to_owned()
  })?;
  std::fs::create_dir_all(root).map_err(|e| format!("Failed to create fs storage root {root}: {e}"))?;
  // 两阶段原子写（tempfile + rename）。temp 目录 MUST 与 root 同文件系统（rename
  // 跨设备失败），故固定派生 root 下隐藏子目录、不开配置面。直写形态在并发同 key
  // 双写下会互截断（open truncate）：一方 close 期 fstat 读到对方截断后的长度触发
  // CompleteLayer 长度核对失败（"writer got too much data"），已完整对象亦可被半写
  // 撕裂；两阶段写下各 writer 独立 temp 文件（basename + 随机后缀），close rename
  // 覆盖 = 「最后完整内容胜」，与云后端对象级原子覆盖语义对齐。append 写按 opendal
  // 语义不走原子路径。
  let atomic_dir = format!("{root}/.fusion-tmp");
  std::fs::create_dir_all(&atomic_dir)
    .map_err(|e| format!("Failed to create fs atomic write dir {atomic_dir}: {e}"))?;
  let builder = opendal::services::Fs::default().root(root).atomic_write_dir(&atomic_dir);
  Operator::new(builder).map_err(|e| format!("Failed to create fs operator: {e}"))
}

#[cfg(not(feature = "fs"))]
fn build_fs(_config: &StorageConfig) -> Result<Operator, String> {
  Err(backend_feature_disabled("fs"))
}

#[cfg(feature = "oss")]
fn build_oss(config: &StorageConfig) -> Result<Operator, String> {
  let endpoint = config.endpoint.as_deref().unwrap_or("");
  let region = config
    .region
    .as_deref()
    .map(str::trim)
    .filter(|v| !v.is_empty())
    .or_else(|| crate::oss_v4::region_from_endpoint(endpoint))
    .ok_or_else(|| {
      "OSS V4 signing requires 'region' when it cannot be inferred from a standard OSS endpoint".to_owned()
    })?;
  let bucket = config.bucket.as_deref().unwrap_or("");
  let access_key = config.access_key.as_deref().unwrap_or("");
  let secret_key = config.secret_key.as_deref().unwrap_or("");
  let mut builder = opendal::services::Oss::default()
    .root(config.root.as_deref().unwrap_or("/"))
    .bucket(bucket)
    .endpoint(endpoint)
    .access_key_id(access_key)
    .access_key_secret(secret_key)
    .skip_signature();
  if let Some(pe) = config.presign_endpoint.as_deref() {
    builder = builder.presign_endpoint(pe);
  }
  let op = Operator::new(builder).map_err(|e| format!("Failed to create OSS operator: {e}"))?;
  Ok(op.layer(crate::oss_v4::OssV4Layer::new(bucket, region, access_key, secret_key)))
}

#[cfg(not(feature = "oss"))]
fn build_oss(_config: &StorageConfig) -> Result<Operator, String> {
  Err(backend_feature_disabled("oss"))
}

#[cfg(feature = "s3")]
fn build_s3(config: &StorageConfig) -> Result<Operator, String> {
  let mut builder = opendal::services::S3::default()
    .root(config.root.as_deref().unwrap_or("/"))
    .bucket(config.bucket.as_deref().unwrap_or(""))
    .region(config.region.as_deref().unwrap_or(""))
    .access_key_id(config.access_key.as_deref().unwrap_or(""))
    .secret_access_key(config.secret_key.as_deref().unwrap_or(""));
  if let Some(ep) = config.endpoint.as_deref() {
    builder = builder.endpoint(ep);
  }
  Operator::new(builder).map_err(|e| format!("Failed to create S3 operator: {e}"))
}

#[cfg(not(feature = "s3"))]
fn build_s3(_config: &StorageConfig) -> Result<Operator, String> {
  Err(backend_feature_disabled("s3"))
}

#[cfg(feature = "obs")]
fn build_obs(config: &StorageConfig) -> Result<Operator, String> {
  let builder = opendal::services::Obs::default()
    .root(config.root.as_deref().unwrap_or("/"))
    .bucket(config.bucket.as_deref().unwrap_or(""))
    .endpoint(config.endpoint.as_deref().unwrap_or(""))
    .access_key_id(config.access_key.as_deref().unwrap_or(""))
    .secret_access_key(config.secret_key.as_deref().unwrap_or(""));
  Operator::new(builder).map_err(|e| format!("Failed to create OBS operator: {e}"))
}

#[cfg(not(feature = "obs"))]
fn build_obs(_config: &StorageConfig) -> Result<Operator, String> {
  Err(backend_feature_disabled("obs"))
}

/// 腾讯云 COS（baoming b102 D15）。`StorageConfig` 结构零变更——通用 AK/SK
/// 字段按厂商语义映射：`access_key` → COS `secret_id`、`secret_key` → COS
/// `secret_key`（腾讯命名与阿里 S3 族不同）；`root` 缺省 `/` 同云后端。
/// COS 上游无 presign_endpoint 位（CDN 场景由腾讯云自身配置承载）。
#[cfg(feature = "cos")]
fn build_cos(config: &StorageConfig) -> Result<Operator, String> {
  let builder = opendal::services::Cos::default()
    .root(config.root.as_deref().unwrap_or("/"))
    .bucket(config.bucket.as_deref().unwrap_or(""))
    .endpoint(config.endpoint.as_deref().unwrap_or(""))
    .secret_id(config.access_key.as_deref().unwrap_or(""))
    .secret_key(config.secret_key.as_deref().unwrap_or(""));
  Operator::new(builder).map_err(|e| format!("Failed to create COS operator: {e}"))
}

#[cfg(not(feature = "cos"))]
fn build_cos(_config: &StorageConfig) -> Result<Operator, String> {
  Err(backend_feature_disabled("cos"))
}

#[cfg(test)]
mod tests {
  use super::*;

  fn temp_root(tag: &str) -> String {
    let dir = std::env::temp_dir().join(format!("fusion-storage-test-{tag}-{}", unique_suffix()));
    std::fs::create_dir_all(&dir).expect("create temp root");
    dir.to_str().expect("utf-8 path").to_owned()
  }

  /// 单测临时目录名的唯一后缀（纳秒时间戳 + 单调计数，不引入 uuid 依赖）。
  fn unique_suffix() -> u128 {
    use std::sync::atomic::{AtomicU64, Ordering};
    static SEQ: AtomicU64 = AtomicU64::new(0);
    let now = std::time::SystemTime::now()
      .duration_since(std::time::UNIX_EPOCH)
      .expect("clock after epoch")
      .as_nanos();
    now + u128::from(SEQ.fetch_add(1, Ordering::Relaxed))
  }

  #[test]
  fn fs_operator_constructs_and_creates_root() {
    let root = temp_root("fs-ok");
    let mut c = StorageConfig::new("fs");
    c.root = Some(root.clone());
    let op = build_operator(&c).expect("fs operator");
    assert!(!op.info().capability().presign, "fs must not report native presign");
    assert!(std::path::Path::new(&root).is_dir(), "root directory is created");
    let _ = std::fs::remove_dir_all(&root);
  }

  /// fs 并发同 key 双写隔离（两阶段写回归锚）：两个 writer 同时存活写同一 key，
  /// 双方 close 均成功、终态为完整单份内容。直写形态下并发 open(truncate) 互截断：
  /// 一方 close 期 fstat 读到对方截断后的 0 长度（CompleteLayer
  /// "writer got too much data"），或把已完整对象撕裂为半写——两阶段写
  /// （temp 随机后缀 + close rename）消除该窗口。
  #[cfg(feature = "fs")]
  #[tokio::test]
  async fn fs_concurrent_same_key_writes_are_isolated() {
    let root = temp_root("fs-atomic");
    let mut c = StorageConfig::new("fs");
    c.root = Some(root.clone());
    let op = build_operator(&c).expect("fs operator");
    let payload = vec![7u8; 540];

    let run = |op: Operator, payload: Vec<u8>| {
      tokio::spawn(async move {
        let mut w = op.writer("house/same-key").await.expect("writer");
        w.write(opendal::Buffer::from(payload)).await.expect("write");
        w.close().await.expect("close must not see the other writer's truncate");
      })
    };
    let (a, b) = (run(op.clone(), payload.clone()), run(op.clone(), payload.clone()));
    a.await.expect("task a joined");
    b.await.expect("task b joined");

    let got = op.read("house/same-key").await.expect("read back");
    assert_eq!(got.to_vec(), payload, "final object must be one full copy, never torn or truncated");
    let _ = std::fs::remove_dir_all(&root);
  }

  #[test]
  fn fs_without_root_is_error_naming_injection_point() {
    let c = StorageConfig::new("fs");
    let err = build_operator(&c).unwrap_err();
    assert!(err.contains("root"), "error must point at the missing root: {err}");
    assert!(err.contains("no default"), "error must state the crate sets no default: {err}");
  }

  #[test]
  fn unknown_backend_is_unsupported() {
    let c = StorageConfig::new("gcs");
    let err = build_operator(&c).unwrap_err();
    assert!(err.starts_with("Unsupported storage backend: 'gcs'"), "unexpected: {err}");
  }

  /// feature-off 分支的错误指向 feature 而非「不支持」（错误分级门，D2 附带约束）。
  /// default feature 集仅含 fs，default 档由本测试覆盖 s3/obs/cos 的 off 分支；
  /// --all-features 档本测试被 cfg 排除，on 分支由下方各后端构造测试接管。
  #[cfg(not(any(feature = "s3", feature = "obs", feature = "cos")))]
  #[test]
  fn disabled_backend_error_points_to_feature_flag() {
    for backend in ["s3", "obs", "cos"] {
      let c = StorageConfig::new(backend);
      let err = build_operator(&c).unwrap_err();
      assert!(err.contains("fusion-storage cargo feature"), "backend {backend}: {err}");
      assert!(!err.contains("Unsupported"), "must not read as unsupported: {err}");
    }
  }

  #[cfg(feature = "oss")]
  #[test]
  fn oss_operator_constructs_with_dummy_credentials() {
    let mut c = StorageConfig::new("oss");
    c.endpoint = Some("https://oss-cn-hangzhou.aliyuncs.com".to_owned());
    c.bucket = Some("test-bucket".to_owned());
    c.access_key = Some("ak".to_owned());
    c.secret_key = Some("sk".to_owned());
    let op = build_operator(&c).expect("oss operator with static credentials builds without network");
    let cap = op.info().capability();
    assert!(
      cap.presign || cap.presign_read,
      "oss must report native presign capability (capability gate routing anchor)"
    );
  }

  #[cfg(feature = "oss")]
  #[test]
  fn oss_presign_endpoint_is_optional() {
    let mut c = StorageConfig::new("oss");
    c.endpoint = Some("https://oss-cn-hangzhou.aliyuncs.com".to_owned());
    c.bucket = Some("test-bucket".to_owned());
    c.access_key = Some("ak".to_owned());
    c.secret_key = Some("sk".to_owned());
    c.presign_endpoint = Some("https://cdn.example.com".to_owned());
    build_operator(&c).expect("oss operator with presign_endpoint builds");
  }

  #[cfg(feature = "oss")]
  #[test]
  fn oss_custom_endpoint_requires_v4_region() {
    let mut c = StorageConfig::new("oss");
    c.endpoint = Some("https://oss.example.com".to_owned());
    c.bucket = Some("test-bucket".to_owned());
    c.access_key = Some("ak".to_owned());
    c.secret_key = Some("sk".to_owned());
    let err = build_operator(&c).unwrap_err();
    assert!(err.contains("requires 'region'"), "error must identify the missing V4 region: {err}");

    c.region = Some("cn-hangzhou".to_owned());
    build_operator(&c).expect("explicit V4 region supports a custom endpoint");
  }

  #[cfg(feature = "s3")]
  #[test]
  fn s3_operator_constructs_with_custom_endpoint() {
    let mut c = StorageConfig::new("s3");
    c.endpoint = Some("http://minio.local:9000".to_owned());
    c.region = Some("us-east-1".to_owned());
    c.bucket = Some("test-bucket".to_owned());
    c.access_key = Some("ak".to_owned());
    c.secret_key = Some("sk".to_owned());
    let op = build_operator(&c).expect("s3 operator with endpoint + region + static credentials");
    assert!(op.info().capability().presign_write, "s3 must report native presign_write capability");
  }

  /// 腾讯 COS 静态凭据构造（baoming b102——secret_id/secret_key 映射经通用
  /// access_key/secret_key 字段承载；构造零网络）。
  #[cfg(feature = "cos")]
  #[test]
  fn cos_operator_constructs_with_dummy_credentials() {
    let mut c = StorageConfig::new("cos");
    c.endpoint = Some("https://cos.ap-guangzhou.myqcloud.com".to_owned());
    c.bucket = Some("test-bucket-1250000000".to_owned());
    c.access_key = Some("sid".to_owned());
    c.secret_key = Some("skey".to_owned());
    let op = build_operator(&c).expect("cos operator with static credentials");
    assert!(
      op.info().capability().presign || op.info().capability().presign_read,
      "cos must report native presign capability"
    );
  }

  #[cfg(feature = "obs")]
  #[test]
  fn obs_operator_constructs_with_dummy_credentials() {
    let mut c = StorageConfig::new("obs");
    c.endpoint = Some("https://obs.cn-north-4.myhuaweicloud.com".to_owned());
    c.bucket = Some("test-bucket".to_owned());
    c.access_key = Some("ak".to_owned());
    c.secret_key = Some("sk".to_owned());
    let op = build_operator(&c).expect("obs operator with static credentials");
    assert!(op.info().capability().presign, "obs must report native presign capability");
  }
}
