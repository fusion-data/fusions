//! V3 通用执行器：签名头装配 / 发送 / **主备域名切换** / **应答验签** /
//! 错误两分类 / 敏感字段加密 / 账单二进制下载。
//!
//! 官方口径（合作伙伴文档树，2026-10-31 官方知识库复核）：
//! - 主域名 `https://api.mch.weixin.qq.com`（就近接入）；**备域名**
//!   `https://api2.mch.weixin.qq.com`（异地接入——跨城冗灾升级指引 4012082567）；
//! - **主备切换**（4012082567「失败重试策略」）：请求失败（连接超时 / 读写超时
//!   等未收到完整应答的**未知结果**类）→ 获取另一个域名**同参同号**重试一次；
//!   「因业务问题导致失败，商户侧根据自身逻辑处理」——HTTP 应答（含 4xx 业务
//!   拒绝 / 5xx）= 已知结果，MUST NOT 跨域盲重试；驻备域期间按探测间隔以真实
//!   业务流量回探主域（官方方案二「定时探测」最小承载——成功即回切，失败重挂
//!   探测计时回驻备域）；
//! - **应答验签**（签名验证 4012365870 族：应答与回调同责）：应答头族
//!   `Wechatpay-Serial / Timestamp / Nonce / Signature` + 应答体构造
//!   `timestamp\nnonce\nbody\n` 验签——错签 / 篡改 / 未知序列号 **fail-closed
//!   不解析**，`Request-ID` + 请求路径（含单号位）留痕；**账单下载为官方明示
//!   豁免**（下载账单 4013080597：「下载账单响应的信息请求头中不包含微信接口
//!   响应的签名值，因此需要跳过验签」——完整性由账单 `hash_value` 承载，
//!   见 [`super::bill`]）；204 无应答体（关单应答形态）无验签对象、无解析面；
//! - 请求头族：`Authorization`（见 [`super::sign`]）+ `Accept: application/json`
//!   + 敏感字段加密时 `Wechatpay-Serial`；
//! - 错误两分类：4xx（非 429）→ `Invalid`（官方错误体 `code`/`message`）；
//!   429 / 5xx / 网络 / 超时 → `Unavailable`（可重试面）；
//! - 密钥纪律：日志仅打状态码 / 类别 / Request-ID / 路径，MUST NOT 打请求 /
//!   响应体（敏感字段面）。操作单号留痕边界：原语层以 Request-ID + 路径承载
//!   （GET / 单号路径调用天然含单号；POST 创建类调用单号在体、MUST NOT 入日志，
//!   由消费方 saga 层 span 承接——b059 M1/M2 接线口径）。
//!
//! 官方签名探测流量注记：微信会以 `WECHATPAY/SIGNTEST/` 前缀的
//! `Wechatpay-Signature` 探测商户验签——本 crate 验签 fail-closed（403 消费方）
//! 天然正确；不应为探测流量放宽验签。

use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use rand_core::{OsRng, RngCore};
use serde_json::Value;

use super::crypt::encrypt_sensitive_field;
use super::error::WxpayError;
use super::keys::{ApiV3Key, MerchantPrivateKey, WechatpayVerifierKey};
use super::sign::build_authorization;
use super::verify::verify_callback_signature;

/// V3 主域名（官方就近接入端点）。
pub const DEFAULT_ENDPOINT_BASE: &str = "https://api.mch.weixin.qq.com";

/// V3 备域名（官方异地接入端点——跨城冗灾，4012082567）。
pub const DEFAULT_BACKUP_ENDPOINT_BASE: &str = "https://api2.mch.weixin.qq.com";

/// 敏感字段加密产物（密文 Base64 + 所用密钥序列号——随请求头 `Wechatpay-Serial` 声明）。
pub struct SensitiveField {
  /// RSAES-OAEP（SHA-1）密文 Base64——直接填入请求体敏感字段位。
  pub ciphertext_b64: String,
  /// 加密所用微信支付公钥 ID / 平台证书序列号。
  pub serial: String,
}

/// wxpay 客户端配置（消费方装配期一次构造；非法即 `Malformed` fail-fast）。
#[derive(Clone)]
pub struct WxpayConfig {
  /// 服务商商户号（sp_mchid）。
  pub mchid: String,
  /// 商户 API 证书序列号（Authorization `serial_no`）。
  pub cert_serial_no: String,
  /// 商户 API 证书私钥（签名 / 账单 encrypt_key 解密）。
  pub private_key: MerchantPrivateKey,
  /// 微信支付侧验签-加密钥（公钥模式 ∥ 平台证书模式双形态）。
  pub verifier_key: WechatpayVerifierKey,
  /// APIv3 密钥（回调解密）。
  pub api_v3_key: ApiV3Key,
  /// 端点基址；空串 = [`DEFAULT_ENDPOINT_BASE`]（测试注入 mock 端点用）。
  pub endpoint_base: String,
  /// 备端点基址（主备切换用）；空串 = [`DEFAULT_BACKUP_ENDPOINT_BASE`]。
  pub backup_endpoint_base: String,
  /// 驻备域期间主域恢复探测间隔（到期后下一请求先试主域；测试可调短）。
  pub backup_probe_interval: Duration,
  /// 单请求超时（请求级 + future 级双层；主备各一次 = 最坏双倍时窗）。
  pub timeout: Duration,
}

impl WxpayConfig {
  /// 以必填五件构造，端点 / 超时取缺省（主备基址 / 60s 探测 / 10s 超时）。
  pub fn new(
    mchid: impl Into<String>,
    cert_serial_no: impl Into<String>,
    private_key: MerchantPrivateKey,
    verifier_key: WechatpayVerifierKey,
    api_v3_key: ApiV3Key,
  ) -> Self {
    Self {
      mchid: mchid.into(),
      cert_serial_no: cert_serial_no.into(),
      private_key,
      verifier_key,
      api_v3_key,
      endpoint_base: String::new(),
      backup_endpoint_base: String::new(),
      backup_probe_interval: Duration::from_secs(60),
      timeout: Duration::from_secs(10),
    }
  }
}

/// 主备域名切换状态（`WxpayClient` 克隆共享——跨请求记忆域名偏好）。
#[derive(Default)]
struct FailoverState {
  /// 当前偏好备域（true = 驻备域）。
  prefer_backup: bool,
  /// 进入备域时刻（探测间隔计时锚点）。
  backup_since: Option<Instant>,
}

/// 单次尝试的请求形态（主备重试 MUST 同参同号——两域各执行一次；multipart
/// 体不可克隆，以工厂闭包按次重建〔meta 幂等〕）。
enum AttemptSpec {
  /// JSON 请求（`body` 可为空串；`serial_header` = 敏感字段加密钥声明）。
  Json { body: String, serial_header: Option<String> },
  /// multipart 上传（签名串 body 计空串——官方「图片上传接口如何计算签名」口径）。
  Multipart { make_form: std::sync::Arc<dyn Fn() -> reqwest::multipart::Form + Send + Sync> },
}

/// 应答工件（状态 / 头 / 原始字节——验签与分类都在完整应答上做）。
struct ResponseArtifact {
  status: reqwest::StatusCode,
  headers: reqwest::header::HeaderMap,
  bytes: Vec<u8>,
  /// 是否经备域（留痕面）。
  via_backup: bool,
}

impl ResponseArtifact {
  /// 官方 `Request-ID` 应答头（微信侧请求定位标识——验签失败留痕用）。
  fn request_id(&self) -> &str {
    self.headers.get("request-id").and_then(|v| v.to_str().ok()).unwrap_or("")
  }
}

/// 应答信任三分类（官方「应答 MUST 验签」+ 缺头分流策略）。
enum ResponseTrust {
  /// 头族齐备且验签通过——应答体可信，可解析。
  Authenticated,
  /// 头族缺失（未声明身份的应答——按状态码分流处置）。
  Anonymous,
  /// 头族齐备但验签失败（错签 / 篡改 / 未知序列号）——fail-closed 不解析。
  Untrusted,
}

/// 无状态 V3 客户端（`reqwest::Client` 构建一次复用——conventions 红线：MUST NOT 每请求重建）。
#[derive(Clone)]
pub struct WxpayClient {
  http: reqwest::Client,
  base: String,
  backup_base: String,
  probe_interval: Duration,
  failover: Arc<Mutex<FailoverState>>,
  config: WxpayConfig,
}

impl WxpayClient {
  /// 构造（HTTP 客户端构建失败 → `Unavailable`）。
  pub fn new(config: WxpayConfig) -> Result<Self, WxpayError> {
    let http = reqwest::Client::builder().timeout(config.timeout).build().map_err(WxpayError::from)?;
    let base = normalize_base(&config.endpoint_base, DEFAULT_ENDPOINT_BASE);
    let backup_base = normalize_base(&config.backup_endpoint_base, DEFAULT_BACKUP_ENDPOINT_BASE);
    let probe_interval = config.backup_probe_interval;
    Ok(Self {
      http,
      base,
      backup_base,
      probe_interval,
      failover: Arc::new(Mutex::new(FailoverState::default())),
      config,
    })
  }

  pub fn config(&self) -> &WxpayConfig {
    &self.config
  }

  /// 上送敏感字段加密：微信支付公钥 / 平台证书公钥 RSAES-OAEP（SHA-1）→ Base64。
  pub fn encrypt_sensitive(&self, plaintext: &str) -> Result<SensitiveField, WxpayError> {
    let ciphertext_b64 = encrypt_sensitive_field(self.config.verifier_key.key(), plaintext)?;
    Ok(SensitiveField { ciphertext_b64, serial: self.config.verifier_key.serial().to_owned() })
  }

  /// 签名请求 JSON 端点（`path_and_query` 以 `/` 起、含 query——签名与请求用同一串，
  /// 防 canonical URL 漂移）。2xx 空 body → `Value::Null`。
  pub(crate) async fn execute_json(
    &self,
    method: reqwest::Method,
    path_and_query: &str,
    body: Option<&Value>,
    serial_header: Option<&str>,
  ) -> Result<Value, WxpayError> {
    let body_str = body.map(|v| v.to_string()).unwrap_or_default();
    let spec = AttemptSpec::Json { body: body_str, serial_header: serial_header.map(str::to_owned) };
    let artifact = self.dispatch(method, path_and_query, &spec).await?;
    self.authenticate(&artifact, path_and_query)?;
    let status = artifact.status;
    if status.is_success() {
      if artifact.bytes.is_empty() {
        return Ok(Value::Null);
      }
      return serde_json::from_slice(&artifact.bytes).map_err(|_| WxpayError::malformed("response json"));
    }
    // 错误两分类：解析官方错误体 {code, message}（解析失败以 HTTP 状态回退形态）
    let (code, message) = error_code_message(&artifact.bytes, status);
    if status.as_u16() == 429 || status.is_server_error() {
      tracing::warn!(status = %status, via_backup = artifact.via_backup, request_id = %artifact.request_id(), "wxpay unavailable");
      return Err(WxpayError::unavailable(format!("http {status}")));
    }
    tracing::warn!(status = %status, via_backup = artifact.via_backup, request_id = %artifact.request_id(), "wxpay rejected");
    Err(WxpayError::Invalid { code, message })
  }

  /// 签名下载账单（任意 download_url 全 URL；返回原始字节——tar_type=GZIP 时
  /// 解压归消费方编排）。
  ///
  /// 官方豁免注记（4013080597）：下载账单应答头**不含验签头族**，官方明示
  /// 「跳过验签的流程」——完整性由账单清单 `hash_value`（SHA1/SHA256）承载
  /// （[`super::bill::verify_sha1`]）。download_url 由官方签发且 5 分钟有效，
  /// 不做备域改写重试：主域故障时经 [`Self::get_tradebill`] 等申请面（走主备
  /// 切换）重取新链即可。
  pub(crate) async fn download_bytes(&self, full_url: &str) -> Result<Vec<u8>, WxpayError> {
    let artifact = self
      .attempt(full_url, reqwest::Method::GET, &AttemptSpec::Json { body: String::new(), serial_header: None })
      .await?;
    if !artifact.status.is_success() {
      tracing::warn!(status = %artifact.status, request_id = %artifact.request_id(), "wxpay bill download rejected");
      return Err(WxpayError::unavailable(format!("bill download http {}", artifact.status)));
    }
    Ok(artifact.bytes)
  }

  /// multipart 上传（签名串 body 计空串——官方「图片上传接口如何计算签名」口径；
  /// `make_form` 按次重建 multipart 体——主备换域重试同参重建，meta 幂等）。
  pub(crate) async fn execute_multipart<F>(&self, path_and_query: &str, make_form: F) -> Result<Value, WxpayError>
  where
    F: Fn() -> reqwest::multipart::Form + Send + Sync + 'static,
  {
    let spec = AttemptSpec::Multipart { make_form: std::sync::Arc::new(make_form) };
    let artifact = self.dispatch(reqwest::Method::POST, path_and_query, &spec).await?;
    self.authenticate(&artifact, path_and_query)?;
    let status = artifact.status;
    if !status.is_success() {
      tracing::warn!(status = %status, via_backup = artifact.via_backup, request_id = %artifact.request_id(), "wxpay upload rejected");
      let (code, message) = error_code_message(&artifact.bytes, status);
      return Err(WxpayError::Invalid { code, message });
    }
    serde_json::from_slice(&artifact.bytes).map_err(|_| WxpayError::malformed("upload response json"))
  }

  /// 主备域名调度：按当前偏好选首域发起，**未知结果**（未收到完整应答的传输面
  /// 失败）同参同号换域重试一次；成功侧记忆域名偏好（驻备域回探主域即回切）。
  ///
  /// 重试边界（官方 4012082567）：仅传输面失败换域——`attempt` 阶段只产传输面
  /// 错误（连接 / 读写超时 / future 超时）与确定性 `Malformed`（URL / 签名构造，
  /// 两域同因，直接返回不重试）；HTTP 应答（含 4xx/5xx）在 `attempt` 成功返回，
  /// **不进入换域分支**。账单下载走 [`Self::attempt`] 单发（见其注记）。
  async fn dispatch(
    &self,
    method: reqwest::Method,
    path_and_query: &str,
    spec: &AttemptSpec,
  ) -> Result<ResponseArtifact, WxpayError> {
    let first_backup = self.failover_first_backup();
    let first_url = self.url_on(first_backup, path_and_query);
    match self.attempt(&first_url, method.clone(), spec).await {
      Ok(artifact) => {
        self.failover_record(first_backup);
        Ok(ResponseArtifact { via_backup: first_backup, ..artifact })
      }
      Err(first_err) => {
        if matches!(first_err, WxpayError::Malformed { .. }) {
          return Err(first_err);
        }
        let second_backup = !first_backup;
        let second_url = self.url_on(second_backup, path_and_query);
        tracing::warn!(via_backup = second_backup, "wxpay transport failure — same-params retry on alternate domain");
        match self.attempt(&second_url, method, spec).await {
          Ok(artifact) => {
            self.failover_record(second_backup);
            Ok(ResponseArtifact { via_backup: second_backup, ..artifact })
          }
          Err(second_err) => {
            tracing::warn!("wxpay both domains unavailable");
            Err(second_err)
          }
        }
      }
    }
  }

  /// 单域单次尝试：装配签名头 → 发送 → 读完整应答体（超时双层）。
  /// 签名串 URL 由全 URL 自行推导（去域名 path+query——官方口径；与实际请求
  /// 同串防漂移；每次尝试重新取时戳 / 随机串——同参同号 ≠ 同签名值）。
  async fn attempt(
    &self,
    full_url: &str,
    method: reqwest::Method,
    spec: &AttemptSpec,
  ) -> Result<ResponseArtifact, WxpayError> {
    let path_and_query = url_path_and_query(full_url)?;
    let timestamp = unix_now_secs();
    let nonce = random_hex(16);
    let (body_for_sign, serial_header) = match spec {
      AttemptSpec::Json { body, serial_header } => (body.as_str(), serial_header.as_deref()),
      // multipart 签名串 body 计空串（官方口径）
      AttemptSpec::Multipart { .. } => ("", None),
    };
    let authorization = build_authorization(
      &self.config.private_key,
      &self.config.mchid,
      &self.config.cert_serial_no,
      method.as_str(),
      &path_and_query,
      body_for_sign,
      &timestamp,
      &nonce,
    )?;
    let mut request = self
      .http
      .request(method, full_url)
      .header("Authorization", authorization)
      .header("Accept", "application/json");
    if let Some(serial) = serial_header {
      request = request.header("Wechatpay-Serial", serial);
    }
    request = match spec {
      AttemptSpec::Json { body, .. } if !body.is_empty() => {
        request.header("Content-Type", "application/json").body(body.clone())
      }
      AttemptSpec::Json { .. } => request,
      AttemptSpec::Multipart { make_form } => request.multipart(make_form()),
    };
    let response = wrap_timeout(self.config.timeout, request.send()).await??;
    let status = response.status();
    let headers = response.headers().clone();
    let bytes = response.bytes().await?.to_vec();
    Ok(ResponseArtifact { status, headers, bytes, via_backup: false })
  }

  /// 应答验签（官方「应答 MUST 验签」三分类处置）：
  /// - `Untrusted`（带签名头但错签 / 篡改 / 未知序列号）→ `Signature` fail-closed，
  ///   任何状态码都不解析——留痕 Request-ID + 路径（路径含 GET 单号位）；
  /// - `Anonymous` + 2xx 非空体 → `Signature`（wxpay JSON 应答必带头族，缺失 =
  ///   不可信——成功应答是伪造面主战场）；2xx 空体（204 关单形态）→ 放行（无
  ///   验签对象、无解析面）；非 2xx → `Unavailable`（未声明身份的错误应答 =
  ///   中间设施故障页一类，不解析、不信任，归可重试传输面）。
  fn authenticate(&self, artifact: &ResponseArtifact, path_and_query: &str) -> Result<(), WxpayError> {
    match classify_response_trust(&self.config.verifier_key, &artifact.headers, &artifact.bytes) {
      ResponseTrust::Authenticated => Ok(()),
      ResponseTrust::Untrusted => {
        tracing::error!(
          request_id = %artifact.request_id(),
          path = %path_and_query,
          via_backup = artifact.via_backup,
          status = %artifact.status,
          "wxpay response signature INVALID — rejecting untrusted response"
        );
        Err(WxpayError::Signature)
      }
      ResponseTrust::Anonymous => {
        if artifact.status.is_success() {
          if artifact.bytes.is_empty() {
            Ok(())
          } else {
            tracing::error!(
              request_id = %artifact.request_id(),
              path = %path_and_query,
              via_backup = artifact.via_backup,
              "wxpay success response MISSING signature headers — rejecting"
            );
            Err(WxpayError::Signature)
          }
        } else {
          tracing::warn!(
            request_id = %artifact.request_id(),
            status = %artifact.status,
            "wxpay anonymous error response — treating as transport-layer failure"
          );
          Err(WxpayError::unavailable("unauthenticated error response"))
        }
      }
    }
  }

  fn url_on(&self, backup: bool, path_and_query: &str) -> String {
    format!("{}{path_and_query}", if backup { &self.backup_base } else { &self.base })
  }

  /// 首域选择：正常态 = 主域；驻备域且探测间隔未到 = 备域；驻备域且到期 =
  /// 主域（真实业务流量回探——成功即回切，失败换回备域并重挂计时）。
  fn failover_first_backup(&self) -> bool {
    let state = lock_failover(&self.failover);
    if !state.prefer_backup {
      return false;
    }
    let probe_due = state.backup_since.is_none_or(|since| since.elapsed() >= self.probe_interval);
    !probe_due
  }

  /// 域名偏好记忆：成功走主域 → 回切（清驻备域锚点）；成功走备域 → 驻备域
  /// （重挂探测计时锚点）。
  fn failover_record(&self, backup: bool) {
    let mut state = lock_failover(&self.failover);
    if backup {
      state.prefer_backup = true;
      state.backup_since = Some(Instant::now());
    } else {
      state.prefer_backup = false;
      state.backup_since = None;
    }
  }
}

/// 基址归一（空 / 全空白 = 缺省端点；去尾斜杠）。
fn normalize_base(configured: &str, default: &str) -> String {
  if configured.trim().is_empty() { default.to_owned() } else { configured.trim().trim_end_matches('/').to_owned() }
}

/// 锁中毒不 panic（支付通道降级不因锁毒崩溃——按原状态继续）。
fn lock_failover(state: &Mutex<FailoverState>) -> std::sync::MutexGuard<'_, FailoverState> {
  state.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// 应答信任分类：头族齐备 → 验签（`Authenticated` ∥ `Untrusted`）；
/// 任一头缺失 → `Anonymous`（由调用方按状态码分流）。
fn classify_response_trust(
  verifier: &WechatpayVerifierKey,
  headers: &reqwest::header::HeaderMap,
  body: &[u8],
) -> ResponseTrust {
  let header = |name: &str| headers.get(name).and_then(|v| v.to_str().ok());
  let (Some(serial), Some(timestamp), Some(nonce), Some(signature)) = (
    header("wechatpay-serial"),
    header("wechatpay-timestamp"),
    header("wechatpay-nonce"),
    header("wechatpay-signature"),
  ) else {
    return ResponseTrust::Anonymous;
  };
  // 验签串按原始应答体字节构造——非 UTF-8 体不可能为合法已签名 JSON 应答
  let Some(body_str) = std::str::from_utf8(body).ok() else {
    return ResponseTrust::Untrusted;
  };
  match verify_callback_signature(verifier, serial, timestamp, nonce, body_str, signature) {
    Ok(()) => ResponseTrust::Authenticated,
    Err(_) => ResponseTrust::Untrusted,
  }
}

/// 解析官方错误体 `{code, message}`（解析失败 / code 空时以 HTTP 状态回退形态）。
fn error_code_message(bytes: &[u8], status: reqwest::StatusCode) -> (String, String) {
  serde_json::from_slice::<Value>(bytes)
    .ok()
    .map(|v| {
      (
        v.get("code").and_then(|c| c.as_str()).unwrap_or_default().to_owned(),
        v.get("message").and_then(|m| m.as_str()).unwrap_or_default().to_owned(),
      )
    })
    .filter(|(code, _)| !code.is_empty())
    .unwrap_or_else(|| (format!("HTTP_{}", status.as_u16()), "wxpay error response".to_owned()))
}

/// future 级超时兜底（请求级 timeout 之外再加一层）。
async fn wrap_timeout(
  timeout: Duration,
  fut: impl std::future::Future<Output = Result<reqwest::Response, reqwest::Error>>,
) -> Result<Result<reqwest::Response, reqwest::Error>, WxpayError> {
  match tokio::time::timeout(timeout + Duration::from_secs(2), fut).await {
    Ok(result) => Ok(result),
    Err(_) => Err(WxpayError::unavailable("request future timeout")),
  }
}

/// 全 URL → 去域名 path+query（签名串用；与实际请求同串防漂移）。
fn url_path_and_query(full_url: &str) -> Result<String, WxpayError> {
  let parsed = url::Url::parse(full_url).map_err(|_| WxpayError::malformed("request url"))?;
  let mut path_and_query = parsed.path().to_owned();
  if let Some(query) = parsed.query() {
    path_and_query.push('?');
    path_and_query.push_str(query);
  }
  Ok(path_and_query)
}

pub(crate) fn unix_now_secs() -> String {
  std::time::SystemTime::now()
    .duration_since(std::time::UNIX_EPOCH)
    .map(|d| d.as_secs().to_string())
    .unwrap_or_else(|_| "0".to_owned())
}

pub(crate) fn random_hex(bytes: usize) -> String {
  let mut buf = vec![0u8; bytes];
  OsRng.fill_bytes(&mut buf);
  hex::encode(buf)
}
