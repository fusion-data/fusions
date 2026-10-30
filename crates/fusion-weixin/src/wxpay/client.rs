//! V3 通用执行器：签名头装配 / 发送 / 错误两分类 / 敏感字段加密 / 账单二进制下载。
//!
//! 官方口径（合作伙伴文档树，2026-10-30 官方知识库复核）：
//! - 主域名 `https://api.mch.weixin.qq.com`（就近接入）；
//! - 请求头族：`Authorization`（见 [`super::sign`]）+ `Accept: application/json`
//!   + 敏感字段加密时 `Wechatpay-Serial`（声明加密所用微信支付公钥 ID / 平台证书序列号）；
//! - 错误两分类：4xx（非 429）→ `Invalid`（官方错误体 `code`/`message`）；
//!   429 / 5xx / 网络 / 超时 → `Unavailable`（可重试面）；
//! - 密钥纪律：日志仅打状态码与类别，MUST NOT 打请求 / 响应体（敏感字段面）。
//!
//! 官方签名探测流量注记：微信会以 `WECHATPAY/SIGNTEST/` 前缀的
//! `Wechatpay-Signature` 探测商户验签——本 crate 验签 fail-closed（403 消费方）
//! 天然正确；不应为探测流量放宽验签。

use std::time::Duration;

use rand_core::{OsRng, RngCore};
use serde_json::Value;

use super::crypt::encrypt_sensitive_field;
use super::error::WxpayError;
use super::keys::{ApiV3Key, MerchantPrivateKey, WechatpayVerifierKey};
use super::sign::build_authorization;

/// V3 主域名（官方就近接入端点）。
pub const DEFAULT_ENDPOINT_BASE: &str = "https://api.mch.weixin.qq.com";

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
  /// 单请求超时（请求级 + future 级双层）。
  pub timeout: Duration,
}

impl WxpayConfig {
  /// 以必填五件构造，端点 / 超时取缺省（`DEFAULT_ENDPOINT_BASE` / 10s）。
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
      timeout: Duration::from_secs(10),
    }
  }
}

/// 无状态 V3 客户端（`reqwest::Client` 构建一次复用——conventions 红线：MUST NOT 每请求重建）。
#[derive(Clone)]
pub struct WxpayClient {
  http: reqwest::Client,
  base: String,
  config: WxpayConfig,
}

impl WxpayClient {
  /// 构造（HTTP 客户端构建失败 → `Unavailable`）。
  pub fn new(config: WxpayConfig) -> Result<Self, WxpayError> {
    let http = reqwest::Client::builder().timeout(config.timeout).build().map_err(WxpayError::from)?;
    let base = if config.endpoint_base.trim().is_empty() {
      DEFAULT_ENDPOINT_BASE.to_owned()
    } else {
      config.endpoint_base.trim().trim_end_matches('/').to_owned()
    };
    Ok(Self { http, base, config })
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
    let response = self
      .send_signed(method, &format!("{}{path_and_query}", self.base), &body_str, serial_header)
      .await?;
    let status = response.status();
    if status.is_success() {
      let bytes = response.bytes().await?;
      if bytes.is_empty() {
        return Ok(Value::Null);
      }
      return serde_json::from_slice(&bytes).map_err(|_| WxpayError::malformed("response json"));
    }
    // 错误两分类：解析官方错误体 {code, message}（解析失败以 HTTP 状态回退形态）
    let bytes = response.bytes().await.unwrap_or_default();
    let (code, message) = error_code_message(&bytes, status);
    if status.as_u16() == 429 || status.is_server_error() {
      tracing::warn!(status = %status, "wxpay unavailable");
      return Err(WxpayError::unavailable(format!("http {status}")));
    }
    tracing::warn!(status = %status, "wxpay rejected");
    Err(WxpayError::Invalid { code, message })
  }

  /// 签名下载账单（任意 download_url 全 URL；返回原始字节——tar_type=GZIP 时
  /// 解压归消费方编排）。
  pub(crate) async fn download_bytes(&self, full_url: &str) -> Result<Vec<u8>, WxpayError> {
    let response = self.send_signed(reqwest::Method::GET, full_url, "", None).await?;
    let status = response.status();
    if !status.is_success() {
      tracing::warn!(status = %status, "wxpay bill download rejected");
      return Err(WxpayError::unavailable(format!("bill download http {status}")));
    }
    Ok(response.bytes().await?.to_vec())
  }

  /// multipart 上传（签名串 body 计空串——官方「图片上传接口如何计算签名」口径）。
  pub(crate) async fn execute_multipart(
    &self,
    path_and_query: &str,
    form: reqwest::multipart::Form,
  ) -> Result<Value, WxpayError> {
    let url = format!("{}{path_and_query}", self.base);
    let timestamp = unix_now_secs();
    let nonce = random_hex(16);
    let authorization = build_authorization(
      &self.config.private_key,
      &self.config.mchid,
      &self.config.cert_serial_no,
      "POST",
      path_and_query,
      "",
      &timestamp,
      &nonce,
    )?;
    let request = self
      .http
      .post(&url)
      .header("Authorization", authorization)
      .header("Accept", "application/json")
      .multipart(form);
    let response = wrap_timeout(self.config.timeout, request.send()).await??;
    let status = response.status();
    let bytes = response.bytes().await?;
    if !status.is_success() {
      tracing::warn!(status = %status, "wxpay upload rejected");
      let (code, message) = error_code_message(&bytes, status);
      return Err(WxpayError::Invalid { code, message });
    }
    serde_json::from_slice(&bytes).map_err(|_| WxpayError::malformed("upload response json"))
  }

  /// 签名并发送（GET/POST 共用；敏感字段请求经 `serial_header` 附 `Wechatpay-Serial`）。
  async fn send_signed(
    &self,
    method: reqwest::Method,
    full_url: &str,
    body: &str,
    serial_header: Option<&str>,
  ) -> Result<reqwest::Response, WxpayError> {
    // 签名串 URL = 去域名的 path+query（官方「获取请求的绝对URL去除域名部分」）
    let path_and_query = url_path_and_query(full_url)?;
    let timestamp = unix_now_secs();
    let nonce = random_hex(16);
    let authorization = build_authorization(
      &self.config.private_key,
      &self.config.mchid,
      &self.config.cert_serial_no,
      method.as_str(),
      &path_and_query,
      body,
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
    if !body.is_empty() {
      request = request.header("Content-Type", "application/json").body(body.to_owned());
    }
    Ok(wrap_timeout(self.config.timeout, request.send()).await??)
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
