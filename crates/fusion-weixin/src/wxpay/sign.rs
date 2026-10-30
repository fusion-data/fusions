//! V3 请求签名与小程序调起支付二次签名（RSA-SHA256 / PKCS#1 v1.5）。
//!
//! 签名串口径（官方「接口规则 · 签名生成」锚定）：
//! - 请求签名串 = `METHOD\n规范URL(含query)\n时间戳\n随机串\n请求体\n`
//!   （空请求体 = 空串；每行以 `\n` 结尾）；
//! - Authorization 头 = `WECHATPAY2-SHA256-RSA2048 mchid="…",nonce_str="…",`
//!   `signature="…",timestamp="…",serial_no="…"`（serial_no = 商户证书序列号）；
//! - 小程序调起支付二次签名串 = `appid\ntimeStamp\nnonceStr\npackage\n`
//!   （package 传值形态 `prepay_id=wx…`），结果即 `wx.requestPayment` 的 `paySign`。
//!
//! 官方向量状态：当前以签名↔验签回环 + 头形态断言承载（client 测试内对捕获的
//! Authorization 头反向验签）；官方示例证书向量随真实凭据联调补齐（b059 验收 1
//! 证据轮 M1 补）——MUST NOT 预写未核实的官方常量（b059 §2.3 防漂移纪律）。

use base64::Engine;
use base64::engine::general_purpose::STANDARD as B64;
use rsa::pkcs1v15::SigningKey;
use rsa::signature::{SignatureEncoding, Signer};
use sha2_010::Sha256;

use super::error::WxpayError;
use super::keys::MerchantPrivateKey;

/// V3 Authorization 头 scheme（固定值，官方口径）。
pub const AUTH_SCHEME: &str = "WECHATPAY2-SHA256-RSA2048";

/// 请求签名串（各段以 `\n` 结尾；空请求体传空串）。
pub fn build_request_message(method: &str, path_and_query: &str, timestamp: &str, nonce: &str, body: &str) -> String {
  format!("{method}\n{path_and_query}\n{timestamp}\n{nonce}\n{body}\n")
}

/// 回调 / 应答验签串（`Wechatpay-Timestamp\nWechatpay-Nonce\n报文主体\n`）。
pub fn build_callback_message(timestamp: &str, nonce: &str, body: &str) -> String {
  format!("{timestamp}\n{nonce}\n{body}\n")
}

/// RSA-SHA256（PKCS#1 v1.5）签名 → Base64。PKCS#1 v1.5 签名确定性——
/// 同钥同文重复签名结果一致（client 测试以此做头形态断言）。
pub fn sign_to_b64(key: &MerchantPrivateKey, message: &str) -> Result<String, WxpayError> {
  let signing = SigningKey::<Sha256>::new(key.key().clone());
  let signature = signing.sign(message.as_bytes());
  Ok(B64.encode(signature.to_bytes()))
}

/// 构造完整 Authorization 头（请求签名 + 商户身份五元组）。
#[allow(clippy::too_many_arguments)]
pub fn build_authorization(
  key: &MerchantPrivateKey,
  mchid: &str,
  cert_serial_no: &str,
  method: &str,
  path_and_query: &str,
  body: &str,
  timestamp: &str,
  nonce: &str,
) -> Result<String, WxpayError> {
  let signature = sign_to_b64(key, &build_request_message(method, path_and_query, timestamp, nonce, body))?;
  Ok(format!(
    r#"{AUTH_SCHEME} mchid="{mchid}",nonce_str="{nonce}",signature="{signature}",timestamp="{timestamp}",serial_no="{cert_serial_no}""#
  ))
}

/// 小程序调起支付二次签名（`wx.requestPayment` 的 `paySign`，signType = "RSA"）。
/// `package_value` 传值形态 `prepay_id=wx…`。
pub fn miniapp_pay_sign(
  key: &MerchantPrivateKey,
  appid: &str,
  timestamp: &str,
  nonce: &str,
  package_value: &str,
) -> Result<String, WxpayError> {
  sign_to_b64(key, &format!("{appid}\n{timestamp}\n{nonce}\n{package_value}\n"))
}

/// 私钥对应公钥（测试与验签回环用——同 crate 内借用面）。
#[cfg(test)]
pub(crate) fn public_key_of(key: &MerchantPrivateKey) -> rsa::RsaPublicKey {
  use rsa::traits::PublicKeyParts;
  let public = key.key().to_public_key();
  debug_assert_eq!(public.size(), 256, "wechatpay v3 requires RSA2048");
  public
}

#[cfg(test)]
mod tests {
  use super::*;
  use crate::wxpay::keys::WechatpayVerifierKey;
  use crate::wxpay::verify::verify_callback_signature;
  use rsa::pkcs8::{EncodePrivateKey, EncodePublicKey};

  fn test_key() -> MerchantPrivateKey {
    let mut rng = rsa::rand_core::OsRng;
    let key = rsa::RsaPrivateKey::new(&mut rng, 2048).expect("keygen");
    let pem = key.to_pkcs8_pem(rsa::pkcs8::LineEnding::LF).expect("pem");
    MerchantPrivateKey::from_pkcs8_pem(&pem).expect("parse")
  }

  #[test]
  fn message_layout_exact() {
    let msg = build_request_message("GET", "/v3/x?b=c", "1700000000", "n0nce", "");
    assert_eq!(msg, "GET\n/v3/x?b=c\n1700000000\nn0nce\n\n");
    let cb = build_callback_message("1700000000", "n0nce", "{\"a\":1}");
    assert_eq!(cb, "1700000000\nn0nce\n{\"a\":1}\n");
  }

  #[test]
  fn sign_deterministic_and_verifies() {
    let key = test_key();
    let msg = build_request_message("POST", "/v3/pay/transactions/jsapi", "1700000000", "abcd", "{\"k\":1}");
    let s1 = sign_to_b64(&key, &msg).expect("sign1");
    let s2 = sign_to_b64(&key, &msg).expect("sign2");
    assert_eq!(s1, s2, "PKCS#1 v1.5 signature must be deterministic");

    let verifier = WechatpayVerifierKey::from_public_key_pem(
      &public_key_of(&key).to_public_key_pem(rsa::pkcs8::LineEnding::LF).expect("spki"),
      "PUB_KEY_ID_TEST",
    )
    .expect("verifier");
    // 回调串签名 → 验签回环（验签函数口径 = build_callback_message）
    let body = "{\"k\":1}";
    let cb_sig = sign_to_b64(&key, &build_callback_message("1700000000", "abcd", body)).expect("cb sign");
    verify_callback_signature(&verifier, "PUB_KEY_ID_TEST", "1700000000", "abcd", body, &cb_sig).expect("verify ok");
    // 篡改主体 → 验签必败
    assert!(
      verify_callback_signature(&verifier, "PUB_KEY_ID_TEST", "1700000000", "abcd", "{\"k\":2}", &cb_sig).is_err()
    );
  }

  #[test]
  fn authorization_header_shape() {
    let key = test_key();
    let header =
      build_authorization(&key, "1230000109", "SERIAL01", "GET", "/v3/a", "", "1700000000", "n1").expect("auth");
    assert!(header.starts_with("WECHATPAY2-SHA256-RSA2048 "));
    for fragment in [
      r#"mchid="1230000109""#,
      r#"nonce_str="n1""#,
      r#"timestamp="1700000000""#,
      r#"serial_no="SERIAL01""#,
      "signature=\"",
    ] {
      assert!(header.contains(fragment), "auth header missing {fragment}: {header}");
    }
  }

  #[test]
  fn miniapp_pay_sign_message_layout() {
    let key = test_key();
    let pay_sign = miniapp_pay_sign(&key, "wxAPPID", "1700000000", "n2", "prepay_id=wx123").expect("sign");
    // 反向验证：同一签名串手工重签一致（布局确定性）
    let manual = sign_to_b64(&key, "wxAPPID\n1700000000\nn2\nprepay_id=wx123\n").expect("manual");
    assert_eq!(pay_sign, manual);
  }
}
