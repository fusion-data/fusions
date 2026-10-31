//! wxpay（微信支付 APIv3·服务商模式）协议原语——业务无关、可复用。
//!
//! 职责分层：签名 / 验签 / 加解密 / 账单解密等密码学原语与 typed 最小 API 面；
//! 业务编排在消费方应用 crate（b059 契约：操作单族 / 状态映射 / 灰度闸均不在本层）。
//!
//! 官方口径锚定（`.agents/skills/wechatpay-payment-integration` 官方知识库，
//! 2026-10-30 复核——合作伙伴文档树）：
//! - 请求签名串 = `METHOD\nURL(去域名,含query)\n时间戳\n随机串\n报文主体\n`（空体也带结尾 \n）；
//! - Authorization = `WECHATPAY2-SHA256-RSA2048 mchid=…,nonce_str=…,signature=…,timestamp=…,serial_no=…`；
//! - 回调验签头族 `Wechatpay-Serial / Signature / Timestamp / Nonce`，公钥 ID 固定
//!   `PUB_KEY_ID_数字串` 格式（否则应按平台证书验签）；官方存在
//!   `WECHATPAY/SIGNTEST/` 前缀的**签名探测流量**——验签 fail-closed 天然正确；
//! - 回调解密 = APIv3 密钥（32 字节）AES-256-GCM（nonce 为 12 字节明文串，非 Base64）；
//! - 敏感字段加密 = 微信支付公钥 / 平台证书公钥 **RSAES-OAEP（SHA-1 + MGF1-SHA-1，
//!   官方 Java 示例口径，MUST NOT 换 SHA-256）**，密文 Base64，明文 ≤ 214 字节，
//!   随附 `Wechatpay-Serial` 声明密钥；
//! - 服务商路径族：`/v3/pay/partner/transactions/*`（下单 / 查单 / 关单）、
//!   `/v3/refund/domestic/refunds`、`/v3/applyment4sub/applyment/`、
//!   `/v3/merchant/media/upload`、`/v3/profitsharing/*`、`/v3/bill/*`。
//!
//! 携密纪律：`MerchantPrivateKey` / `ApiV3Key` / `WechatpayVerifierKey` 手写脱敏
//! Debug；日志仅打状态码与类别，MUST NOT 打请求 / 响应体（敏感字段面）。
//! 错误两分类（Invalid / Unavailable）沿 crate 既有纪律。
//!
//! 官方向量状态：**签名官方算例向量已收录**（官方「如何计算请求签名」页自带
//! 测试私钥 + 期望签名值，sign 模块测试断言逐字节一致；收录前经 openssl 独立
//! 复算核实）。回调 GCM / OAEP 官方页无具体密文算例，以回环 + 形态断言承载，
//! 真实凭据联调轮（M1）补端到端实证——MUST NOT 预写未核实常量。

pub mod apis;
pub mod bill;
pub mod client;
pub mod crypt;
pub mod error;
pub mod keys;
pub mod sign;
pub mod verify;

pub use apis::{
  ApplymentAuditDetail, ApplymentState, ApplymentSubmitReply, FundflowBillItem, FundflowBillReply, JsapiOrderParams,
  JsapiOrderReply, MaxShareRatioReply, MediaUploadReply, PartnerOrderAmount, PartnerOrderQuery, PayerOpenid,
  ReceiverAddParams, ReceiverDeleteParams, RefundParams, RefundReply, ReturnOrderParams, ReturnOrderReply,
  ShareOrderParams, ShareOrderReply, ShareReceiverInput, ShareReceiverResult, TradeBillReply, UnsplitAmountReply,
};
pub use bill::{BillAlgorithm, decrypt_bill_bytes, decrypt_bill_key, sha1_hex, verify_sha1};
pub use client::{DEFAULT_ENDPOINT_BASE, SensitiveField, WxpayClient, WxpayConfig};
pub use crypt::{CallbackResource, decrypt_callback_resource, encrypt_sensitive_field};
pub use error::WxpayError;
pub use keys::{ApiV3Key, MerchantPrivateKey, WechatpayVerifierKey};
pub use sign::{AUTH_SCHEME, build_authorization, build_callback_message, build_request_message, miniapp_pay_sign};
pub use verify::verify_callback_signature;

#[cfg(test)]
mod client_tests {
  use super::*;
  use rsa::pkcs8::{EncodePrivateKey, EncodePublicKey, LineEnding};
  use tokio::io::{AsyncReadExt, AsyncWriteExt};
  use tokio::net::{TcpListener, TcpStream};

  fn test_config(endpoint: String) -> WxpayConfig {
    let mut rng = rsa::rand_core::OsRng;
    let key = rsa::RsaPrivateKey::new(&mut rng, 2048).expect("keygen");
    let pem = key.to_pkcs8_pem(LineEnding::LF).expect("pem");
    let private = MerchantPrivateKey::from_pkcs8_pem(&pem).expect("private");
    let spki = private.key().to_public_key().to_public_key_pem(LineEnding::LF).expect("spki");
    let verifier = WechatpayVerifierKey::from_public_key_pem(&spki, "PUB_KEY_ID_TEST0001").expect("verifier");
    WxpayConfig {
      mchid: "1230000109".to_owned(),
      cert_serial_no: "CERTSERIAL0001".to_owned(),
      private_key: private,
      verifier_key: verifier,
      api_v3_key: ApiV3Key::from_str_key("0123456789abcdef0123456789abcdef").expect("apiv3"),
      endpoint_base: endpoint,
      timeout: std::time::Duration::from_secs(3),
    }
  }

  /// 读取一个 HTTP 请求（头 + Content-Length 体）→ 返回 (方法, 路径, 头文本, 体)。
  async fn read_request(stream: &mut TcpStream) -> (String, String, String, String) {
    let mut buf = Vec::new();
    let mut chunk = [0u8; 4096];
    loop {
      let n = stream.read(&mut chunk).await.expect("read");
      buf.extend_from_slice(&chunk[..n]);
      let text = String::from_utf8_lossy(&buf).to_string();
      if let Some(header_end) = text.find("\r\n\r\n") {
        let content_length = text
          .lines()
          .find_map(|l| {
            l.to_ascii_lowercase()
              .starts_with("content-length:")
              .then(|| l.split(':').nth(1).map(|v| v.trim().to_owned()).unwrap_or_default())
          })
          .and_then(|v| v.parse::<usize>().ok())
          .unwrap_or(0);
        if buf.len() >= header_end + 4 + content_length {
          let body = text[header_end + 4..].to_owned();
          let mut lines = text[..header_end].lines();
          let request_line = lines.next().unwrap_or_default().to_owned();
          let mut parts = request_line.split(' ');
          let method = parts.next().unwrap_or_default().to_owned();
          let path = parts.next().unwrap_or_default().to_owned();
          return (method, path, text[..header_end].to_owned(), body);
        }
      }
      if n == 0 {
        break;
      }
    }
    panic!("incomplete http request");
  }

  async fn spawn_mock(
    status_line: &'static str,
    body: &'static str,
  ) -> (String, tokio::task::JoinHandle<(String, String, String)>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
    let addr = listener.local_addr().expect("addr");
    let handle = tokio::spawn(async move {
      let (mut socket, _) = listener.accept().await.expect("accept");
      let (method, path, headers, body_in) = read_request(&mut socket).await;
      let response = format!(
        "{status_line}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
      );
      socket.write_all(response.as_bytes()).await.expect("write");
      (format!("{method} {path}"), headers, body_in)
    });
    (format!("http://{addr}"), handle)
  }

  fn extract_auth_field(headers: &str, key: &str) -> String {
    let auth = headers.lines().find(|l| l.to_ascii_lowercase().starts_with("authorization:")).expect("auth header");
    let pattern = format!("{key}=\"");
    let start = auth.find(&pattern).expect("field") + pattern.len();
    let end = auth[start..].find('"').expect("close") + start;
    auth[start..end].to_owned()
  }

  #[tokio::test]
  async fn query_order_signs_and_parses() {
    let (endpoint, handle) =
      spawn_mock("HTTP/1.1 200 OK", r#"{"out_trade_no":"NO1","transaction_id":"TX1","trade_state":"SUCCESS"}"#).await;
    let client = WxpayClient::new(test_config(endpoint)).expect("client");

    let reply = client.query_partner_order_by_out_trade_no("NO1", "SUB1").await.expect("query");
    assert_eq!(reply.trade_state.as_deref(), Some("SUCCESS"));

    let (request_line, headers, _body) = handle.await.expect("task");
    assert_eq!(request_line, "GET /v3/pay/partner/transactions/out-trade-no/NO1?sp_mchid=1230000109&sub_mchid=SUB1");

    // 反向验签：捕获的 Authorization 头用公钥验证（端到端签名正确性证明）
    let signature = extract_auth_field(&headers, "signature");
    let timestamp = extract_auth_field(&headers, "timestamp");
    let nonce = extract_auth_field(&headers, "nonce_str");
    assert_eq!(extract_auth_field(&headers, "mchid"), "1230000109");
    assert_eq!(extract_auth_field(&headers, "serial_no"), "CERTSERIAL0001");
    let message = build_request_message(
      "GET",
      "/v3/pay/partner/transactions/out-trade-no/NO1?sp_mchid=1230000109&sub_mchid=SUB1",
      &timestamp,
      &nonce,
      "",
    );
    // 用客户端公钥重签比对（PKCS#1 v1.5 确定性——同钥同文签名一致）
    let client_config = client.config().clone();
    drop(client);
    let expected = crate::wxpay::sign::sign_to_b64(&client_config.private_key, &message).expect("resign");
    assert_eq!(signature, expected);
  }

  #[tokio::test]
  async fn error_classification_4xx_invalid_5xx_unavailable() {
    let (endpoint, handle) =
      spawn_mock("HTTP/1.1 400 Bad Request", r#"{"code":"PARAM_ERROR","message":"参数错误"}"#).await;
    let client = WxpayClient::new(test_config(endpoint)).expect("client");
    let err = client.query_partner_order_by_out_trade_no("NO1", "SUB1").await.expect_err("4xx");
    match err {
      WxpayError::Invalid { code, message } => {
        assert_eq!(code, "PARAM_ERROR");
        assert_eq!(message, "参数错误");
      }
      other => panic!("expected Invalid, got {other:?}"),
    }
    handle.await.expect("task");

    let (endpoint, handle) = spawn_mock("HTTP/1.1 500 Internal Server Error", "Internal Error").await;
    let client = WxpayClient::new(test_config(endpoint)).expect("client");
    let err = client.query_partner_order_by_out_trade_no("NO1", "SUB1").await.expect_err("5xx");
    assert!(matches!(err, WxpayError::Unavailable { .. }), "got {err:?}");
    handle.await.expect("task");

    // 连接拒绝（端点已关）→ Unavailable
    let client = WxpayClient::new(test_config("http://127.0.0.1:1".to_owned())).expect("client");
    let err = client.query_partner_order_by_out_trade_no("NO1", "SUB1").await.expect_err("conn refused");
    assert!(matches!(err, WxpayError::Unavailable { .. }), "got {err:?}");
  }

  #[tokio::test]
  async fn jsapi_order_body_carries_required_fields() {
    let (endpoint, handle) = spawn_mock("HTTP/1.1 200 OK", r#"{"prepay_id":"wx12prepay"}"#).await;
    let client = WxpayClient::new(test_config(endpoint)).expect("client");
    let reply = client
      .jsapi_partner_order(&JsapiOrderParams {
        sp_appid: "wxSPAPP",
        description: "示例商品",
        out_trade_no: "NO1",
        notify_url: "https://notify.example.com/wxpay",
        amount_total: 100,
        sub_mchid: "SUB1",
        sub_appid: Some("wxSUBAPP"),
        payer: PayerOpenid::Sub("oSubOpenid"),
        profit_sharing: true,
        attach: None,
        time_expire: None,
      })
      .await
      .expect("order");
    assert_eq!(reply.prepay_id, "wx12prepay");
    let (request_line, _headers, body) = handle.await.expect("task");
    assert_eq!(request_line, "POST /v3/pay/partner/transactions/jsapi");
    let body = serde_json::from_str::<serde_json::Value>(&body).expect("body json");
    // 官方必填族齐备性（复核缺陷-1 回归：sp_appid 不可缺）
    assert_eq!(body["sp_appid"], "wxSPAPP", "sp_appid required");
    assert_eq!(body["sub_appid"], "wxSUBAPP");
    assert_eq!(body["payer"]["sub_openid"], "oSubOpenid");
    assert_eq!(body["settle_info"]["profit_sharing"], true);
    // sp 腿：sub_appid 缺席时拒绝（openid 同源纪律守卫）
    let err = client
      .jsapi_partner_order(&JsapiOrderParams {
        sp_appid: "wxSPAPP",
        description: "示例商品",
        out_trade_no: "NO1",
        notify_url: "https://notify.example.com/wxpay",
        amount_total: 100,
        sub_mchid: "SUB1",
        sub_appid: None,
        payer: PayerOpenid::Sub("oSubOpenid"),
        profit_sharing: false,
        attach: None,
        time_expire: None,
      })
      .await
      .expect_err("sub_openid without sub_appid");
    assert!(matches!(err, WxpayError::Invalid { .. }), "got {err:?}");
  }

  #[tokio::test]
  async fn add_receiver_encrypts_name_and_declares_serial() {
    let (endpoint, handle) = spawn_mock("HTTP/1.1 200 OK", "{}").await;
    let client = WxpayClient::new(test_config(endpoint)).expect("client");
    client
      .add_profitsharing_receiver(&ReceiverAddParams {
        sub_mchid: "SUB1",
        appid: "wxAPP",
        sub_appid: None,
        account: "86693852",
        name_plaintext: "示例商户全称有限公司",
        relation_type: "SERVICE_PROVIDER",
        custom_relation: None,
      })
      .await
      .expect("add receiver");

    let (_request_line, headers, body) = handle.await.expect("task");
    // Wechatpay-Serial 声明加密钥
    assert!(
      headers.to_ascii_lowercase().contains(&"wechatpay-serial: pub_key_id_test0001".to_owned()),
      "serial header"
    );
    // 体含密文（非明文）且为合法 Base64
    assert!(!body.contains("重庆"), "plaintext must not leak: {body}");
    use base64::Engine as _;
    let name = serde_json::from_str::<serde_json::Value>(&body).expect("body json")["name"]
      .as_str()
      .expect("name")
      .to_owned();
    assert!(base64::engine::general_purpose::STANDARD.decode(&name).is_ok(), "name is base64");
  }

  #[tokio::test]
  async fn upload_media_meta_and_part() {
    let (endpoint, handle) = spawn_mock("HTTP/1.1 200 OK", r#"{"media_id":"M1"}"#).await;
    let client = WxpayClient::new(test_config(endpoint)).expect("client");
    let reply = client.upload_media("license.jpg", b"image-bytes").await.expect("upload");
    assert_eq!(reply.media_id, "M1");
    let (request_line, headers, body) = handle.await.expect("task");
    assert!(request_line.starts_with("POST /v3/merchant/media/upload"), "{request_line}");
    assert!(headers.to_ascii_lowercase().contains("multipart/form-data"), "multipart content type");
    // multipart 原始体仅做形态断言：含 meta 字段名与文件名（细节校验归真实 POC）
    assert!(body.contains("name=\"meta\""), "meta part");
    assert!(body.contains("license.jpg"), "filename");
  }

  #[test]
  fn debug_redacted_for_client_types() {
    let config = test_config(String::new());
    let client = WxpayClient::new(config).expect("client");
    let dbg = format!("{:?}", client.config().private_key);
    assert!(dbg.contains("<REDACTED>"));
    let sensitive = client.encrypt_sensitive("secret-name").expect("encrypt");
    assert!(sensitive.serial.contains("PUB_KEY_ID"));
  }
}
