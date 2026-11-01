//! 回调 / 应答验签（双形态钥——微信支付公钥 ID ∥ 平台证书序列号）。
//!
//! 口径（官方「签名验证」锚定）：取请求头 `Wechatpay-Timestamp` /
//! `Wechatpay-Nonce` / `Wechatpay-Signature`（Base64）与报文主体构造
//! `timestamp\nnonce\nbody\n` 验签串，按 `Wechatpay-Serial` 对钥后
//! RSA-SHA256 验证。验签失败 MUST fail-closed（消费方 403），不细分
//! 失败原因（防侧信道——`Signature` 单一变体承载）。
//!
//! 应答验签同责复用（b059 B 增补批）：API 应答与回调同一头族 + 同一验签串
//! 布局——本函数即应答验签原语（`client.rs` 按三分类分流处置）；账单下载
//! 应答官方明示豁免（无验签头族，完整性走账单 hash——`client.rs` 注记）。
//!
//! 单钥形态说明：M0 持一把验签钥（公钥模式 `PUB_KEY_ID_…` 或单张平台证书）；
//! 多钥轮换（新旧证书并存窗口）为 b059 M2 回调地基课题，届时扩为
//! `serial → key` 注册表，本函数签名不变。

use base64::Engine;
use base64::engine::general_purpose::STANDARD as B64;
use rsa::pkcs1v15::{Signature, VerifyingKey};
use rsa::signature::Verifier;
use sha2_010::Sha256;

use super::error::WxpayError;
use super::keys::WechatpayVerifierKey;
use super::sign::build_callback_message;

/// 验证微信支付回调 / 应答签名。
///
/// - `serial`：请求头 `Wechatpay-Serial`（与配置钥序列号比对——大小写不敏感）；
/// - `timestamp` / `nonce` / `body`：原始头与**未解析的原始主体字节串**；
/// - `signature_b64`：请求头 `Wechatpay-Signature`。
pub fn verify_callback_signature(
  verifier: &WechatpayVerifierKey,
  serial: &str,
  timestamp: &str,
  nonce: &str,
  body: &str,
  signature_b64: &str,
) -> Result<(), WxpayError> {
  if !serial.eq_ignore_ascii_case(verifier.serial()) {
    return Err(WxpayError::Signature);
  }
  let signature_bytes = B64.decode(signature_b64).map_err(|_| WxpayError::Signature)?;
  let signature = Signature::try_from(signature_bytes.as_slice()).map_err(|_| WxpayError::Signature)?;
  let verifying = VerifyingKey::<Sha256>::new(verifier.key().clone());
  verifying
    .verify(build_callback_message(timestamp, nonce, body).as_bytes(), &signature)
    .map_err(|_| WxpayError::Signature)
}

#[cfg(test)]
mod tests {
  use super::*;
  use crate::wxpay::keys::MerchantPrivateKey;
  use crate::wxpay::sign::{build_callback_message, public_key_of, sign_to_b64};
  use rsa::pkcs8::{EncodePrivateKey, EncodePublicKey};

  fn fixture() -> (MerchantPrivateKey, WechatpayVerifierKey) {
    let mut rng = rsa::rand_core::OsRng;
    let key = rsa::RsaPrivateKey::new(&mut rng, 2048).expect("keygen");
    let pem = key.to_pkcs8_pem(rsa::pkcs8::LineEnding::LF).expect("pem");
    let private = MerchantPrivateKey::from_pkcs8_pem(&pem).expect("parse");
    let spki = public_key_of(&private).to_public_key_pem(rsa::pkcs8::LineEnding::LF).expect("spki");
    let verifier = WechatpayVerifierKey::from_public_key_pem(&spki, "PUB_KEY_ID_TEST").expect("verifier");
    (private, verifier)
  }

  #[test]
  fn roundtrip_and_negatives() {
    let (private, verifier) = fixture();
    let body = r#"{"event_type":"TRANSACTION.SUCCESS"}"#;
    let sig = sign_to_b64(&private, &build_callback_message("1700000000", "n", body)).expect("sign");

    verify_callback_signature(&verifier, "PUB_KEY_ID_TEST", "1700000000", "n", body, &sig).expect("ok");

    // 序列号不认识 / 签名串篡改（body / timestamp） / 签名值损坏 → 全部 Signature
    assert!(verify_callback_signature(&verifier, "OTHER_SERIAL", "1700000000", "n", body, &sig).is_err());
    assert!(verify_callback_signature(&verifier, "PUB_KEY_ID_TEST", "1700000001", "n", body, &sig).is_err());
    assert!(verify_callback_signature(&verifier, "PUB_KEY_ID_TEST", "1700000000", "n", body, "not-base64!").is_err());
    let mut corrupted = sig.clone();
    corrupted.replace_range(0..1, "A");
    assert!(verify_callback_signature(&verifier, "PUB_KEY_ID_TEST", "1700000000", "n", body, &corrupted).is_err());
  }
}
