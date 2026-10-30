//! 回调报文解密（AES-256-GCM / APIv3 密钥）与敏感字段加解密（RSAES-OAEP）。
//!
//! OAEP 摘要口径（官方「敏感信息加解密」+ 官方 Java SDK
//! `RSA/ECB/OAEPWithSHA-1AndMGF1Padding` 锚定）：**SHA-1 + MGF1-SHA-1**——
//! MUST NOT 换 SHA-256（微信服务端解不开，实证判例）。上送用微信支付公钥 /
//! 平台证书公钥加密（`Wechatpay-Serial` 声明密钥）；下行用商户私钥解密。
//! 回调 `resource` 三元组：`ciphertext`（Base64）/ `nonce`（12 字节**明文字符
//! 串，非 Base64**）/ `associated_data`（明文）。

use aes_gcm::aead::{Aead, Nonce, Payload};
use aes_gcm::{Aes256Gcm, KeyInit};
use base64::Engine;
use base64::engine::general_purpose::STANDARD as B64;
use rsa::rand_core::OsRng;
use rsa::{Oaep, RsaPublicKey};
use sha1_010::Sha1;

use super::error::WxpayError;
use super::keys::{ApiV3Key, MerchantPrivateKey};

/// 回调 `resource` 三元组（借用原始报文字段）。
pub struct CallbackResource<'a> {
  /// Base64 密文（`resource.ciphertext`）。
  pub ciphertext_b64: &'a str,
  /// 12 字节 nonce 明文字符串（`resource.nonce`——不是 Base64）。
  pub nonce: &'a str,
  /// 关联数据（`resource.associated_data`，可缺省为空）。
  pub associated_data: &'a str,
}

/// 解密回调 `resource` → 明文字节（UTF-8 JSON 串）。
/// 解密失败（密钥错 / 密文损坏 / AAD 不符）→ `Malformed`（不携密文片段）。
pub fn decrypt_callback_resource(key: &ApiV3Key, resource: &CallbackResource<'_>) -> Result<Vec<u8>, WxpayError> {
  let ciphertext = B64
    .decode(resource.ciphertext_b64)
    .map_err(|_| WxpayError::malformed("callback ciphertext base64"))?;
  if resource.nonce.len() != 12 {
    return Err(WxpayError::malformed("callback nonce must be 12 bytes"));
  }
  let cipher = Aes256Gcm::new_from_slice(key.as_arr()).map_err(|_| WxpayError::malformed("apiv3 key length"))?;
  let nonce =
    Nonce::<Aes256Gcm>::try_from(resource.nonce.as_bytes()).map_err(|_| WxpayError::malformed("callback nonce"))?;
  cipher
    .decrypt(&nonce, Payload { msg: &ciphertext, aad: resource.associated_data.as_bytes() })
    .map_err(|_| WxpayError::malformed("callback aes-gcm decrypt"))
}

/// 上送敏感字段加密：微信支付公钥 / 平台证书公钥 RSAES-OAEP（SHA-1）→ Base64。
/// 请求须随附 `Wechatpay-Serial` 头声明所用密钥（client `encrypt_sensitive` 封装）。
pub fn encrypt_sensitive_field(public: &RsaPublicKey, plaintext: &str) -> Result<String, WxpayError> {
  let mut rng = OsRng;
  let ciphertext = public
    .encrypt(&mut rng, Oaep::new::<Sha1>(), plaintext.as_bytes())
    .map_err(|_| WxpayError::malformed("oaep encrypt"))?;
  Ok(B64.encode(ciphertext))
}

/// 下行敏感字段 / 账单对称钥解密：商户私钥 RSAES-OAEP（SHA-1）。
pub fn decrypt_oaep(private: &MerchantPrivateKey, ciphertext_b64: &str) -> Result<Vec<u8>, WxpayError> {
  let ciphertext = B64.decode(ciphertext_b64).map_err(|_| WxpayError::malformed("oaep ciphertext base64"))?;
  private
    .key()
    .decrypt(Oaep::new::<Sha1>(), &ciphertext)
    .map_err(|_| WxpayError::malformed("oaep decrypt"))
}

#[cfg(test)]
mod tests {
  use super::*;
  use crate::wxpay::keys::ApiV3Key;
  use crate::wxpay::sign::public_key_of;
  fn apiv3() -> ApiV3Key {
    ApiV3Key::from_str_key("0123456789abcdef0123456789abcdef").expect("32 bytes")
  }

  #[test]
  fn callback_resource_roundtrip_and_aad_negative() {
    let key = apiv3();
    let cipher = Aes256Gcm::new_from_slice(key.as_arr()).expect("cipher");
    let nonce_bytes: &[u8] = b"123456789012";
    let aad = "transaction";
    let plaintext = br#"{"out_trade_no":"NO1"}"#;
    let nonce = Nonce::<Aes256Gcm>::try_from(nonce_bytes).expect("nonce");
    let ct = cipher.encrypt(&nonce, Payload { msg: plaintext, aad: aad.as_bytes() }).expect("encrypt");

    let resource = CallbackResource {
      ciphertext_b64: &B64.encode(&ct),
      nonce: std::str::from_utf8(nonce_bytes).expect("utf8 nonce"),
      associated_data: aad,
    };
    let decrypted = decrypt_callback_resource(&key, &resource).expect("decrypt");
    assert_eq!(decrypted, plaintext.to_vec());

    // AAD 不符 → 必败（GCM 认证）
    let bad_aad =
      CallbackResource { ciphertext_b64: resource.ciphertext_b64, nonce: resource.nonce, associated_data: "other" };
    assert!(decrypt_callback_resource(&key, &bad_aad).is_err());
    // nonce 长度非法 → Malformed
    let short_nonce = CallbackResource { nonce: "123", ..bad_aad };
    assert!(decrypt_callback_resource(&key, &short_nonce).is_err());
  }

  #[test]
  fn oaep_roundtrip() {
    use rsa::pkcs8::EncodePrivateKey;
    let mut rng = rsa::rand_core::OsRng;
    let key = rsa::RsaPrivateKey::new(&mut rng, 2048).expect("keygen");
    let pem = key.to_pkcs8_pem(rsa::pkcs8::LineEnding::LF).expect("pem");
    let private = crate::wxpay::keys::MerchantPrivateKey::from_pkcs8_pem(&pem).expect("parse");
    let public = public_key_of(&private);

    let secret = "示例商户全称有限公司";
    let b64 = encrypt_sensitive_field(&public, secret).expect("encrypt");
    let recovered = decrypt_oaep(&private, &b64).expect("decrypt");
    assert_eq!(recovered, secret.as_bytes());
    assert!(decrypt_oaep(&private, "not-base64!!").is_err());
  }
}
