//! wxpay 错误两分类（沿 crate 纪律）+ 协议面类别化变体。
//!
//! 分类语义（消费方映射口径同 `WeixinError`）：`Invalid`（请求侧——参数 /
//! 凭据 / 4xx）→ 消费方 unauthorized 语义；`Unavailable`（瞬态——网络 / 超时 /
//! 5xx / 429 限流）→ 消费方 503 语义。`Signature` / `Malformed` 为协议面
//! 类别化变体——错误消息 MUST NOT 携带密文 / 密钥片段（werun 判例同源）。

/// 微信支付 V3 协议错误。
#[derive(Debug, thiserror::Error)]
pub enum WxpayError {
  /// 请求被微信支付拒绝（非 2xx 且非瞬态档）——`code` 为官方错误码字符串
  /// （如 SIGN_ERROR / PARAM_ERROR / INVALID_REQUEST）。
  #[error("wxpay rejected: code={code} message={message}")]
  Invalid {
    /// 官方错误码（字符串枚举；解析失败时为 HTTP 状态回退形态）。
    code: String,
    /// 官方错误描述。
    message: String,
  },
  /// 通道瞬态不可用（网络 / 超时 / 5xx / 429）——可重试面。
  #[error("wxpay unavailable: {message}")]
  Unavailable {
    /// 类别描述（不含响应体——可能携带敏感字段）。
    message: String,
  },
  /// 验签失败（签名不匹配 / 序列号不认识 / 密文完整性不过）——
  /// 不细分原因细节（防侧信道），fail-closed 消费方应 403。
  #[error("wxpay signature verification failed")]
  Signature,
  /// 报文 / 密钥形态非法（PEM / DER / JSON / 长度约束解析失败）。
  #[error("wxpay payload malformed: {message}")]
  Malformed {
    /// 类别描述（不含原文片段）。
    message: String,
  },
}

impl WxpayError {
  pub(crate) fn unavailable(message: impl Into<String>) -> Self {
    Self::Unavailable { message: message.into() }
  }

  pub(crate) fn malformed(message: impl Into<String>) -> Self {
    Self::Malformed { message: message.into() }
  }
}

impl From<reqwest::Error> for WxpayError {
  fn from(err: reqwest::Error) -> Self {
    // reqwest Display 只含方法 / URL / 状态面，不含响应体——安全。
    Self::unavailable(format!("http transport: {err}"))
  }
}
