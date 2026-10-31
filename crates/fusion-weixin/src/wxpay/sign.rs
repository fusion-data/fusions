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
//! 官方向量状态：**官方签名算例向量已收录**（官方「如何计算请求签名」页自带
//! 官方测试私钥 + 固定签名串 + 期望签名值——见 `official_signing_vector` 测试，
//! 该页明示测试密钥不可用于真实请求）；回调 GCM / OAEP 官方页无具体密文算例，
//! 维持回环承载，真实凭据联调轮（M1）补端到端实证。MUST NOT 预写未核实的
//! 官方常量（b059 §2.3 防漂移纪律）。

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

  /// 官方算例向量（官方「如何计算请求签名」页 4012365336：官方测试私钥 + 固定
  /// 签名串 + 期望签名值——页内明示该密钥仅示例、不可用于真实请求；收录前已经
  /// openssl 独立复算比对一致，非预写未核实常量）。
  #[test]
  fn official_signing_vector() {
    const OFFICIAL_TEST_KEY_PEM: &str = r#"-----BEGIN PRIVATE KEY-----
MIIEvAIBADANBgkqhkiG9w0BAQEFAASCBKYwggSiAgEAAoIBAQCm2mb6q8gMKH/3
CNTbpJAIrbqiBiQGEOtjGcBrDYltsGynWgNscqT7WvfzU14FQbYcQUC5T4Wvva7m
i3fIp3OgX8VqMDNA0qebnr38Pe6kqiLyZgFpJPXlSKDyPyqhRbVTbXssvSMQeVKc
dXeVxoNNeoOlNFHgF/P0io6AmAVnz+hN8SiZKuOsth5/zUTLGvtkgxBcQooQrtXh
RcpLT798OyIb9xeJ2HO3xRtMv2+perEzb4gMibI74UBz+2QEbnkubPE+2jU2rRZu
dnNEz/BPOt3Qj/w2V6/G0VumGDh6+UeMU0jv4aupHztWITC4Akn0l7lBCNy3lgl8
VFaJnkIxAgMBAAECggEAYGL8aESB7NwciDWW2UdoWUsa7GxFtSdjAz2mFXGdeTsY
mVh7b9OOkRGM+Qio4LqEHDBp1mMk5E/cUJwy1zw8pGGO5nfvs7u9TT3XnHaefIs4
YvUgTYAneIuLRkXNN5rQU+CD7mVYczTSz0Vgjqo9wa1LjUz7G0xbBmJgTdMEFGJs
eJjy6AbJo0CGIwp6HJbTm4CmOUgXnnDAIbEGTIRImkZFH/rzneIeR7oZ77FVwxr1
CZB2gfRCov/yRPbw8vnryYkmvQ7D/ze3j5097vRg/MoDGBSdoOwcmo75vyofr0AS
zytMjmHYyifqkf5slPropSiJeGf4p/7gtKyF6dE/XQKBgQDVAlJ+4U5ZVGOuDc3+
sAhz8CTzgFNlq9vKuSoFK6hOz2L+cwj+E7NXGkOe2DsHHZNy2Xqxk7caKhPEp1z9
hhpMpyLVMoFt6CKemyoRBWDCQwLLwem9SZF/IAyovBkLiH36P42Jm26gUkNMKC/5
Zhtqxf6RZgRQzbVudJi47vIRCwKBgQDIh0+v27Oo+DM3fhObH4I1NrXpWOEGH7OQ
G1dEsMuFYF4hjGhg0kBEP3w9vVdl2+mRllZKTsx9oqjb8OibPLLIH8xsdbAB0WLf
JvjLu4wl/ILUzN1RI03dWnnv2EnEeQn6c3hizvrJ9wR5U4ue9RPVnQooJ0hZF1PU
uCL5fWK3MwKBgElReU/PAYbh80WP3t3Rfbdaa32dKBeQ5iCLR5lsA4zM+YgX1HqQ
EWTj126vgvHaDkyz6vWAoL/Sx+cirHFfXWIRDX5Q2hgYlQH+6qXdMgbrxeSYpHnQ
/tHBGFpkFELSAnrGsVMyOwvYBO4LzyeLK9i+ufcWJFoj1FVmsMLHDG8tAoGARdbi
iQQCoYG4DMarO2aQ6cmhN6EN1h0qY7EyBqlwaIZ0okiNfdMcMOjPc41DKCWcRmlO
qlihXcxN9TQFPzO3rH1urAOdBjUPs1qWYhZyrDQyuLyVBBJApyxAtajloDjrob+f
mQIvVDHk7ACN6xG+E7K6+9salnTKbJapD618uQMCgYBNy6XUvzLkP/A1U/UZdtcx
l8GwU/dturLxz4CyGbqDw4ubaYY2e13lnqHUqQgPtiSyH51nq3tdo8G0YAJdfkSv
KvnfslW91fyEBUKnkdW1o3/1UFU/wprZ7ixVL/F42A4xDu7OFE8EnweJOZ0jWceE
OdhCkaIGBCfRnlECRK8UyQ==
-----END PRIVATE KEY-----"#;
    const EXPECTED_SIGNATURE: &str = concat!(
      "jnks4dlrPw3ZX+ozVvSK39oa0t7OMBsg83BHAwd8BRdUFiVaQNTLTvci+wURgP1OQBbKYhFGvt7iqYpDSTQkp7Uq1sltaQKyncCy",
      "rA1g88m5bsKERQfPyT0ahSwKTYJ1CAn9QiJuSJRq1QsQs07eehbU/k9BCS51jTyc1Jpsi2H77HF9f/BnjXAOP3/sPObg6V5Ee4Ez",
      "wLox684hhuMuIwHo7D8KFk3LIHOKDcNI4It1aCXydFWNpNK+SG86VUDe5kwoDpw4Ulqfu9z8OFDGbDs9TCxEv8iqQzbpxOlEVoOe",
      "2kalSYM5kApQb3nZcxdUtoE0liJGW3RGUNE0t4v01A==",
    );
    let key = MerchantPrivateKey::from_pkcs8_pem(OFFICIAL_TEST_KEY_PEM).expect("official test pem");
    let body = concat!(
      r#"{"appid":"wxd678efh567hg6787","mchid":"1900007291","description":"Image形象店-深圳腾大-QQ公仔","out_trade_no":"1217752501201407033233368018","notify_url":"https://www.weixin.qq.com/wxpay/pay.php","#,
      r#""amount":{"total":100,"currency":"CNY"},"payer":{"openid":"oUpF8uMuAJO_M2pxb1Q9zNjWeS6o"}}"#,
    );
    let message = build_request_message(
      "POST",
      "/v3/pay/transactions/jsapi",
      "1554208460",
      "593BEC0C930BF1AFEB40B4A08C8FB242",
      body,
    );
    assert_eq!(sign_to_b64(&key, &message).expect("sign"), EXPECTED_SIGNATURE);
  }
}
