//! 账单解密族（sub-merchant-fundflowbill / tradebill 下载文件处理原语）。
//!
//! 口径（官方「下载二级商户资金账单」锚定）：账单对称密钥 `encrypt_key` 由
//! 微信支付用**商户证书公钥** RSAES-OAEP（SHA-1）加密——商户私钥解出对称钥；
//! 账单文件本体按 `algorithm` 解密：`AEAD_AES_256_GCM`（32 字节钥）∥
//! `SM4_GCM`（16 字节钥），`nonce` 取账单响应字段。GCM 解密成功即完整性
//! 通过；`hash_value`（SHA1）另附摘要比对。多文件按 `bill_sequence` 合并
//! （消费方编排，非本原语职责）。真实账单文件实证随 M4 POC ③ 落档。

use aes_gcm::aead::{Aead, Nonce, Payload};
use aes_gcm::{Aes256Gcm, KeyInit};
use sha1::{Digest, Sha1};

use super::crypt::decrypt_oaep;
use super::error::WxpayError;
use super::keys::MerchantPrivateKey;

/// 账单文件解密算法（官方 `algorithm` 参数枚举）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BillAlgorithm {
  /// `AEAD_AES_256_GCM`——32 字节对称钥。
  Aes256Gcm,
  /// `SM4_GCM`——16 字节对称钥。
  Sm4Gcm,
}

impl BillAlgorithm {
  /// 官方参数值。
  pub fn as_str(&self) -> &'static str {
    match self {
      Self::Aes256Gcm => "AEAD_AES_256_GCM",
      Self::Sm4Gcm => "SM4_GCM",
    }
  }

  /// 对称钥字节长度（解密前校验）。
  fn key_len(&self) -> usize {
    match self {
      Self::Aes256Gcm => 32,
      Self::Sm4Gcm => 16,
    }
  }
}

/// 解出账单对称钥：商户私钥 OAEP（SHA-1）解密 `encrypt_key`（Base64）。
pub fn decrypt_bill_key(private: &MerchantPrivateKey, encrypt_key_b64: &str) -> Result<Vec<u8>, WxpayError> {
  decrypt_oaep(private, encrypt_key_b64)
}

/// 解密账单文件字节 → 明文（CSV 文本）。nonce 官方口径 12 字节；
/// 钥长不符 / GCM 认证失败 → `Malformed`。
pub fn decrypt_bill_bytes(
  key: &[u8],
  nonce: &[u8],
  algorithm: BillAlgorithm,
  ciphertext: &[u8],
) -> Result<Vec<u8>, WxpayError> {
  if key.len() != algorithm.key_len() || nonce.len() != 12 {
    return Err(WxpayError::malformed("bill key/nonce length"));
  }
  let nonce = Nonce::<Aes256Gcm>::try_from(nonce).map_err(|_| WxpayError::malformed("bill nonce"))?;
  match algorithm {
    BillAlgorithm::Aes256Gcm => {
      let cipher = Aes256Gcm::new_from_slice(key).map_err(|_| WxpayError::malformed("bill aes key"))?;
      cipher
        .decrypt(&nonce, Payload { msg: ciphertext, aad: &[] })
        .map_err(|_| WxpayError::malformed("bill aes-gcm decrypt"))
    }
    BillAlgorithm::Sm4Gcm => {
      // sm4 0.6 与 aes-gcm 0.11 同属 cipher 0.5 家族——AesGcm<Sm4, U12> 泛型组合
      type Sm4GcmCipher = aes_gcm::AesGcm<sm4::Sm4, typenum::U12>;
      let cipher = Sm4GcmCipher::new_from_slice(key).map_err(|_| WxpayError::malformed("bill sm4 key"))?;
      cipher
        .decrypt(&nonce, Payload { msg: ciphertext, aad: &[] })
        .map_err(|_| WxpayError::malformed("bill sm4-gcm decrypt"))
    }
  }
}

/// SHA1 摘要 → 小写十六进制（账单 `hash_value` 比对口径）。
pub fn sha1_hex(bytes: &[u8]) -> String {
  hex::encode(Sha1::digest(bytes))
}

/// 比对账单摘要（大小写不敏感）。
pub fn verify_sha1(bytes: &[u8], expected_hex: &str) -> bool {
  expected_hex.eq_ignore_ascii_case(&sha1_hex(bytes))
}

#[cfg(test)]
mod tests {
  use super::*;

  /// 测试侧 SM4-GCM 加密（对偶解密断言）。
  fn sm4_gcm_encrypt_for_test(key: &[u8], nonce: &[u8], plaintext: &[u8]) -> Vec<u8> {
    type Sm4GcmCipher = aes_gcm::AesGcm<sm4::Sm4, typenum::U12>;
    let cipher = Sm4GcmCipher::new_from_slice(key).expect("sm4 key");
    let nonce_arr = Nonce::<Sm4GcmCipher>::try_from(nonce).expect("nonce");
    cipher.encrypt(&nonce_arr, Payload { msg: plaintext, aad: &[] }).expect("sm4 encrypt")
  }

  #[test]
  fn sha1_known_vector() {
    // FIPS 180 公开测试向量（"abc"）——L1 级常量锚点
    assert_eq!(sha1_hex(b"abc"), "a9993e364706816aba3e25717850c26c9cd0d89d");
    assert!(verify_sha1(b"abc", "A9993E364706816ABA3E25717850C26C9CD0D89D"));
    assert!(!verify_sha1(b"abd", "a9993e364706816aba3e25717850c26c9cd0d89d"));
  }

  #[test]
  fn bill_aes_roundtrip() {
    let key = [7u8; 32];
    let nonce: &[u8] = b"nonce-123456";
    let plaintext = b"2026-10-30,NO1,100\n".to_vec();
    let cipher = Aes256Gcm::new_from_slice(&key).expect("cipher");
    let nonce_arr = Nonce::<Aes256Gcm>::try_from(nonce).expect("nonce");
    let ct = cipher.encrypt(&nonce_arr, Payload { msg: &plaintext, aad: &[] }).expect("encrypt");

    let decrypted = decrypt_bill_bytes(&key, nonce, BillAlgorithm::Aes256Gcm, &ct).expect("decrypt");
    assert_eq!(decrypted, plaintext);
    assert!(decrypt_bill_bytes(&[7u8; 16], nonce, BillAlgorithm::Aes256Gcm, &ct).is_err(), "key length guard");
  }

  #[test]
  fn bill_sm4_roundtrip() {
    let key = [9u8; 16];
    let nonce: &[u8] = b"nonce-456789";
    let plaintext = b"2026-10-30,NO2,200\n".to_vec();
    let ct = sm4_gcm_encrypt_for_test(&key, nonce, &plaintext);

    let decrypted = decrypt_bill_bytes(&key, nonce, BillAlgorithm::Sm4Gcm, &ct).expect("decrypt");
    assert_eq!(decrypted, plaintext);
    assert!(decrypt_bill_bytes(&key, b"short", BillAlgorithm::Sm4Gcm, &ct).is_err(), "nonce length guard");
  }
}
