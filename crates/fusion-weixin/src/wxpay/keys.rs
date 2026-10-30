//! 携密钥材料：商户 API 证书私钥 / APIv3 密钥 / 微信支付验签-加密钥（双形态）。
//!
//! 携密纪律（crate 纪律同源）：本文件全部类型手写脱敏 Debug（`<REDACTED>`），
//! MUST NOT derive(Debug)；私钥仅经 `pub(crate)` 借用面参与签名 / 解密，
//! 不出 crate。微信支付侧公钥双形态（b059 K1 核验点）：**公钥模式**
//! （2024 起新商户默认——`pub_key.pem` + 公钥 ID `PUB_KEY_ID_…`）∥
//! **平台证书模式**（X.509 证书提取公钥与序列号）。

use std::fmt;

use rsa::pkcs1::DecodeRsaPublicKey;
use rsa::pkcs8::{DecodePrivateKey, DecodePublicKey};
use rsa::{RsaPrivateKey, RsaPublicKey};

use super::error::WxpayError;

/// 商户 API 证书私钥（`apiclient_key.pem`，PKCS#8）。
/// 用途：V3 请求签名 / 回调不涉及 / 账单 `encrypt_key` / 下行敏感字段 OAEP 解密。
#[derive(Clone)]
pub struct MerchantPrivateKey(RsaPrivateKey);

impl MerchantPrivateKey {
  /// 解析 PKCS#8 PEM（`-----BEGIN PRIVATE KEY-----`）。
  /// 非法形态 → `Malformed`（不回显密钥片段）。
  pub fn from_pkcs8_pem(pem: &str) -> Result<Self, WxpayError> {
    RsaPrivateKey::from_pkcs8_pem(pem.trim())
      .map_err(|_| WxpayError::malformed("merchant private key pem"))
      .map(Self)
  }

  pub(crate) fn key(&self) -> &RsaPrivateKey {
    &self.0
  }
}

impl fmt::Debug for MerchantPrivateKey {
  fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
    f.write_str("MerchantPrivateKey(<REDACTED>)")
  }
}

/// APIv3 密钥（32 字节）——回调报文 AES-256-GCM 解密 / 平台证书下载解密。
#[derive(Clone)]
pub struct ApiV3Key([u8; 32]);

impl ApiV3Key {
  /// 由 32 字节字符串密钥构造（商户平台「API 安全 → APIv3 密钥」产物）。
  /// 长度 ≠ 32 → `Malformed`。
  pub fn from_str_key(key: &str) -> Result<Self, WxpayError> {
    let bytes = key.as_bytes();
    if bytes.len() != 32 {
      return Err(WxpayError::malformed("apiv3 key must be 32 bytes"));
    }
    let mut arr = [0u8; 32];
    arr.copy_from_slice(bytes);
    Ok(Self(arr))
  }

  pub(crate) fn as_arr(&self) -> &[u8; 32] {
    &self.0
  }
}

impl fmt::Debug for ApiV3Key {
  fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
    f.write_str("ApiV3Key(<REDACTED>)")
  }
}

/// 微信支付侧公钥载体（验签 + 敏感字段加密共用，双形态）：
/// - 公钥模式：SPKI PEM + 微信支付公钥 ID（`PUB_KEY_ID_…`）；
/// - 平台证书模式：X.509 PEM——序列号取证书 serial（大写十六进制），公钥取
///   证书 SPKI 内 RSA 公钥。真实平台证书解析随回调联调实证（b059 K1 双形态）。
#[derive(Clone)]
pub struct WechatpayVerifierKey {
  key: RsaPublicKey,
  serial: String,
}

impl WechatpayVerifierKey {
  /// 公钥模式构造（SPKI PEM `-----BEGIN PUBLIC KEY-----` + 公钥 ID）。
  pub fn from_public_key_pem(pem: &str, pub_key_id: &str) -> Result<Self, WxpayError> {
    let key =
      RsaPublicKey::from_public_key_pem(pem.trim()).map_err(|_| WxpayError::malformed("wechatpay public key pem"))?;
    Ok(Self { key, serial: pub_key_id.trim().to_owned() })
  }

  /// 平台证书模式构造（X.509 PEM `-----BEGIN CERTIFICATE-----`）。
  pub fn from_platform_cert_pem(pem: &str) -> Result<Self, WxpayError> {
    use x509_cert::der::Decode;
    let der = pem_der_body(pem.trim()).ok_or_else(|| WxpayError::malformed("platform certificate pem armor"))?;
    let cert = x509_cert::Certificate::from_der(&der).map_err(|_| WxpayError::malformed("platform certificate der"))?;
    let mut spki = cert.tbs_certificate.subject_public_key_info.subject_public_key.as_bytes().unwrap_or(&[]);
    // BIT STRING 首字节为 unused-bits 计数（RSA 恒 0x00）——存在则剥去
    if spki.first() == Some(&0x00) {
      spki = &spki[1..];
    }
    let key =
      RsaPublicKey::from_pkcs1_der(spki).map_err(|_| WxpayError::malformed("platform certificate public key"))?;
    let serial = hex::encode_upper(cert.tbs_certificate.serial_number.as_bytes());
    Ok(Self { key, serial })
  }

  /// 序列号 / 公钥 ID（`Wechatpay-Serial` 头与验签对钥用——公开标识，非密钥）。
  pub fn serial(&self) -> &str {
    &self.serial
  }

  pub(crate) fn key(&self) -> &RsaPublicKey {
    &self.key
  }
}

/// 剥 PEM 装甲取 DER 体（BEGIN/END 之间 Base64 拼接——不依赖 pem feature）。
fn pem_der_body(pem: &str) -> Option<Vec<u8>> {
  use base64::Engine;
  use base64::engine::general_purpose::STANDARD as B64;
  let mut body = String::new();
  let mut in_block = false;
  for line in pem.lines() {
    let line = line.trim();
    if line.starts_with("-----BEGIN") {
      in_block = true;
      continue;
    }
    if line.starts_with("-----END") {
      break;
    }
    if in_block {
      body.push_str(line);
    }
  }
  B64.decode(body).ok()
}

impl fmt::Debug for WechatpayVerifierKey {
  fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
    f.debug_struct("WechatpayVerifierKey")
      .field("serial", &self.serial)
      .field("key", &"<REDACTED>")
      .finish()
  }
}

#[cfg(test)]
mod tests {
  use super::*;
  use rsa::pkcs8::EncodePrivateKey;
  use rsa::rand_core::OsRng;

  fn test_private_key() -> MerchantPrivateKey {
    let key = RsaPrivateKey::new(&mut OsRng, 2048).expect("keygen");
    let pem = key.to_pkcs8_pem(rsa::pkcs8::LineEnding::LF).expect("pem");
    MerchantPrivateKey::from_pkcs8_pem(&pem).expect("parse")
  }

  #[test]
  fn private_key_pem_roundtrip() {
    let key = test_private_key();
    assert!(MerchantPrivateKey::from_pkcs8_pem("not a pem").is_err());
    let _ = key;
  }

  #[test]
  fn debug_redacted_no_key_material() {
    let key = test_private_key();
    let dbg = format!("{key:?}");
    assert!(dbg.contains("<REDACTED>") && !dbg.contains("BEGIN PRIVATE"), "private key debug must be redacted: {dbg}");
    let apiv3 = ApiV3Key::from_str_key("0123456789abcdef0123456789abcdef").expect("32 bytes");
    assert_eq!(format!("{apiv3:?}"), "ApiV3Key(<REDACTED>)");
    assert!(ApiV3Key::from_str_key("short").is_err());
  }
}
