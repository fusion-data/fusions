//! wxpay（微信支付 APIv3·服务商模式）协议原语——业务无关、可复用。
//!
//! 职责分层：签名 / 验签 / 加解密 / 账单解密等密码学原语与 typed 最小 API 面；
//! 业务编排在消费方应用 crate（b059 契约：操作单族 / 状态映射 / 灰度闸均不在本层）。
//!
//! 官方口径锚定（`.agents/skills/wechatpay-payment-integration` 官方知识库，
//! 2026-10-31 复核——合作伙伴文档树）：
//! - 请求签名串 = `METHOD\nURL(去域名,含query)\n时间戳\n随机串\n报文主体\n`（空体也带结尾 \n）；
//! - Authorization = `WECHATPAY2-SHA256-RSA2048 mchid=…,nonce_str=…,signature=…,timestamp=…,serial_no=…`；
//! - 回调 / 应答验签头族 `Wechatpay-Serial / Signature / Timestamp / Nonce`，公钥 ID 固定
//!   `PUB_KEY_ID_数字串` 格式（否则应按平台证书验签）；官方存在
//!   `WECHATPAY/SIGNTEST/` 前缀的**签名探测流量**——验签 fail-closed 天然正确；
//! - **应答验签**（B 增补批）：API 应答 MUST 验签（应答与回调同头族同验签串）；
//!   错签 / 篡改 / 未知序列号 fail-closed 不解析；账单下载应答官方明示无验签头族
//!   （豁免——完整性走账单 hash）；204 无应答体（关单形态）无验签对象；
//! - **主备域名切换**（B 增补批，跨城冗灾 4012082567）：备域
//!   `api2.mch.weixin.qq.com`；仅连接 / 读写超时等未知结果类同参同号换域重试
//!   一次；HTTP 应答（含 4xx 业务拒绝）= 已知结果不跨域；驻备域按探测间隔回探
//!   主域、成功即回切；
//! - 回调解密 = APIv3 密钥（32 字节）AES-256-GCM（nonce 为 12 字节明文串，非 Base64）；
//! - 敏感字段加密 = 微信支付公钥 / 平台证书公钥 **RSAES-OAEP（SHA-1 + MGF1-SHA-1，
//!   官方 Java 示例口径，MUST NOT 换 SHA-256）**，密文 Base64，明文 ≤ 214 字节，
//!   随附 `Wechatpay-Serial` 声明密钥；
//! - 服务商路径族：`/v3/pay/partner/transactions/*`（下单 / 查单 / 关单）、
//!   `/v3/refund/domestic/refunds`（含 `apply-abnormal-refund` 异常退款通道）、
//!   `/v3/applyment4sub/applyment/`、`/v3/merchant/media/upload`、
//!   `/v3/profitsharing/*`、`/v3/bill/*`。
//!
//! 携密纪律：`MerchantPrivateKey` / `ApiV3Key` / `WechatpayVerifierKey` 手写脱敏
//! Debug；日志仅打状态码 / 类别 / Request-ID / 路径，MUST NOT 打请求 /
//! 响应体（敏感字段面）。错误两分类（Invalid / Unavailable）沿 crate 既有纪律。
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
  AbnormalRefundChannel, AbnormalRefundParams, AbnormalRefundReply, ApplymentAuditDetail, ApplymentState,
  ApplymentSubmitReply, FundflowBillItem, FundflowBillReply, JsapiOrderParams, JsapiOrderReply, MaxShareRatioReply,
  MediaUploadReply, PartnerOrderAmount, PartnerOrderQuery, PayerOpenid, ReceiverAddParams, ReceiverDeleteParams,
  RefundParams, RefundReply, ReturnOrderParams, ReturnOrderReply, ShareOrderParams, ShareOrderReply,
  ShareReceiverInput, ShareReceiverResult, TradeBillReply, UnsplitAmountReply,
};
pub use bill::{BillAlgorithm, decrypt_bill_bytes, decrypt_bill_key, sha1_hex, verify_sha1};
pub use client::{DEFAULT_BACKUP_ENDPOINT_BASE, DEFAULT_ENDPOINT_BASE, SensitiveField, WxpayClient, WxpayConfig};
pub use crypt::{CallbackResource, decrypt_callback_resource, encrypt_sensitive_field};
pub use error::WxpayError;
pub use keys::{ApiV3Key, MerchantPrivateKey, WechatpayVerifierKey};
pub use sign::{AUTH_SCHEME, build_authorization, build_callback_message, build_request_message, miniapp_pay_sign};
pub use verify::verify_callback_signature;

#[cfg(test)]
mod client_tests {
  use super::*;
  use rsa::pkcs8::{EncodePrivateKey, EncodePublicKey, LineEnding};
  use std::sync::Arc;
  use std::sync::atomic::{AtomicUsize, Ordering};
  use tokio::io::{AsyncReadExt, AsyncWriteExt};
  use tokio::net::{TcpListener, TcpStream};

  /// mock「微信支付侧」序列号（与客户端 verifier 配钥一致）。
  const MOCK_SERIAL: &str = "PUB_KEY_ID_TEST0001";

  /// 测试钥（客户端私钥——mock 持同钥签应答，模拟微信支付侧持有对应私钥）。
  fn test_private_key() -> MerchantPrivateKey {
    let mut rng = rsa::rand_core::OsRng;
    let key = rsa::RsaPrivateKey::new(&mut rng, 2048).expect("keygen");
    let pem = key.to_pkcs8_pem(LineEnding::LF).expect("pem");
    MerchantPrivateKey::from_pkcs8_pem(&pem).expect("private")
  }

  /// 由测试私钥派生配置（verifier = 其公钥；mock 与客户端同钥——验签回环成立）。
  fn config_from(endpoint: String, backup_endpoint: String, private: &MerchantPrivateKey) -> WxpayConfig {
    let spki = private.key().to_public_key().to_public_key_pem(LineEnding::LF).expect("spki");
    let verifier = WechatpayVerifierKey::from_public_key_pem(&spki, MOCK_SERIAL).expect("verifier");
    WxpayConfig {
      mchid: "1230000109".to_owned(),
      cert_serial_no: "CERTSERIAL0001".to_owned(),
      private_key: private.clone(),
      verifier_key: verifier,
      api_v3_key: ApiV3Key::from_str_key("0123456789abcdef0123456789abcdef").expect("apiv3"),
      endpoint_base: endpoint,
      backup_endpoint_base: backup_endpoint,
      backup_probe_interval: std::time::Duration::from_secs(60),
      timeout: std::time::Duration::from_secs(3),
    }
  }

  /// 单端点配置（备域走缺省——主域健康的常规用例）。
  fn test_config(endpoint: String, private: &MerchantPrivateKey) -> WxpayConfig {
    config_from(endpoint, String::new(), private)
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

  /// 已签名应答（客户端私钥签 body——头族齐备 + Request-ID，模拟官方网关）。
  fn signed_response(signer: &MerchantPrivateKey, status_line: &str, body: &str) -> String {
    let ts = "1700000000";
    let nonce = "mocknonce0001";
    let sig = crate::wxpay::sign::sign_to_b64(signer, &build_callback_message(ts, nonce, body)).expect("mock sign");
    format!(
      "{status_line}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nWechatpay-Timestamp: {ts}\r\n\
       Wechatpay-Nonce: {nonce}\r\nWechatpay-Signature: {sig}\r\nWechatpay-Serial: {MOCK_SERIAL}\r\n\
       Request-ID: mock-req-0001\r\nConnection: close\r\n\r\n{body}",
      body.len()
    )
  }

  async fn serve_one(listener: TcpListener, response: String) -> (String, String, String) {
    let (mut socket, _) = listener.accept().await.expect("accept");
    let (method, path, headers, body_in) = read_request(&mut socket).await;
    socket.write_all(response.as_bytes()).await.expect("write");
    (format!("{method} {path}"), headers, body_in)
  }

  /// 已签名 mock（应答头族齐备且验签可通过）。
  async fn spawn_mock(
    signer: MerchantPrivateKey,
    status_line: &'static str,
    body: &'static str,
  ) -> (String, tokio::task::JoinHandle<(String, String, String)>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
    let addr = listener.local_addr().expect("addr");
    let response = signed_response(&signer, status_line, body);
    let handle = tokio::spawn(serve_one(listener, response));
    (format!("http://{addr}"), handle)
  }

  /// 未签名 mock（无 Wechatpay 头族——Anonymous 形态：中间设施页 / 204）。
  async fn spawn_mock_unsigned(
    status_line: &'static str,
    body: &'static str,
  ) -> (String, tokio::task::JoinHandle<(String, String, String)>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
    let addr = listener.local_addr().expect("addr");
    let response = format!(
      "{status_line}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nRequest-ID: mock-req-0001\r\n\
       Connection: close\r\n\r\n{body}",
      body.len()
    );
    let handle = tokio::spawn(serve_one(listener, response));
    (format!("http://{addr}"), handle)
  }

  /// 错钥 mock（头族齐备但签名钥与配置 verifier 不符——Untrusted 形态）。
  async fn spawn_mock_wrong_key(
    status_line: &'static str,
    body: &'static str,
  ) -> (String, tokio::task::JoinHandle<(String, String, String)>) {
    let mut rng = rsa::rand_core::OsRng;
    let alien = rsa::RsaPrivateKey::new(&mut rng, 2048).expect("alien keygen");
    let pem = alien.to_pkcs8_pem(LineEnding::LF).expect("pem");
    let signer = MerchantPrivateKey::from_pkcs8_pem(&pem).expect("alien private");
    spawn_mock(signer, status_line, body).await
  }

  /// 断连端点：接受连接后立即关闭（未知结果类传输失败），永不发应答。
  async fn spawn_dropper() -> (String, Arc<AtomicUsize>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
    let addr = listener.local_addr().expect("addr");
    let count = Arc::new(AtomicUsize::new(0));
    let counter = count.clone();
    tokio::spawn(async move {
      loop {
        let (socket, _) = listener.accept().await.expect("accept");
        counter.fetch_add(1, Ordering::SeqCst);
        drop(socket);
      }
    });
    (format!("http://{addr}"), count)
  }

  /// 先断后签端点：第 1 次连接断开，其后正常签名应答（failover + failback 场景）。
  async fn spawn_drop_then_mock(
    signer: MerchantPrivateKey,
    status_line: &'static str,
    body: &'static str,
  ) -> (String, Arc<AtomicUsize>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
    let addr = listener.local_addr().expect("addr");
    let count = Arc::new(AtomicUsize::new(0));
    let counter = count.clone();
    let response = signed_response(&signer, status_line, body);
    tokio::spawn(async move {
      // 第 1 连接断开（触发客户端换域），第 2 连接起正常服务（回探成功）
      loop {
        let (mut socket, _) = listener.accept().await.expect("accept");
        if counter.fetch_add(1, Ordering::SeqCst) == 0 {
          drop(socket);
          continue;
        }
        let _ = read_request(&mut socket).await;
        socket.write_all(response.as_bytes()).await.expect("write");
        return;
      }
    });
    (format!("http://{addr}"), count)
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
    let signer = test_private_key();
    let (endpoint, handle) = spawn_mock(
      signer.clone(),
      "HTTP/1.1 200 OK",
      r#"{"out_trade_no":"NO1","transaction_id":"TX1","trade_state":"SUCCESS"}"#,
    )
    .await;
    let client = WxpayClient::new(test_config(endpoint, &signer)).expect("client");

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
    let signer = test_private_key();
    let (endpoint, handle) =
      spawn_mock(signer.clone(), "HTTP/1.1 400 Bad Request", r#"{"code":"PARAM_ERROR","message":"参数错误"}"#).await;
    let client = WxpayClient::new(test_config(endpoint, &signer)).expect("client");
    let err = client.query_partner_order_by_out_trade_no("NO1", "SUB1").await.expect_err("4xx");
    match err {
      WxpayError::Invalid { code, message } => {
        assert_eq!(code, "PARAM_ERROR");
        assert_eq!(message, "参数错误");
      }
      other => panic!("expected Invalid, got {other:?}"),
    }
    handle.await.expect("task");

    let (endpoint, handle) = spawn_mock(signer.clone(), "HTTP/1.1 500 Internal Server Error", "Internal Error").await;
    let client = WxpayClient::new(test_config(endpoint, &signer)).expect("client");
    let err = client.query_partner_order_by_out_trade_no("NO1", "SUB1").await.expect_err("5xx");
    assert!(matches!(err, WxpayError::Unavailable { .. }), "got {err:?}");
    handle.await.expect("task");

    // 连接拒绝（主备两域均已关）→ Unavailable
    let signer = test_private_key();
    let config = config_from("http://127.0.0.1:1".to_owned(), "http://127.0.0.1:2".to_owned(), &signer);
    let client = WxpayClient::new(config).expect("client");
    let err = client.query_partner_order_by_out_trade_no("NO1", "SUB1").await.expect_err("conn refused");
    assert!(matches!(err, WxpayError::Unavailable { .. }), "got {err:?}");
  }

  #[tokio::test]
  async fn jsapi_order_body_carries_required_fields() {
    let signer = test_private_key();
    let (endpoint, handle) = spawn_mock(signer.clone(), "HTTP/1.1 200 OK", r#"{"prepay_id":"wx12prepay"}"#).await;
    let client = WxpayClient::new(test_config(endpoint, &signer)).expect("client");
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
    let signer = test_private_key();
    let (endpoint, handle) = spawn_mock(signer.clone(), "HTTP/1.1 200 OK", "{}").await;
    let client = WxpayClient::new(test_config(endpoint, &signer)).expect("client");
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
    let signer = test_private_key();
    let (endpoint, handle) = spawn_mock(signer.clone(), "HTTP/1.1 200 OK", r#"{"media_id":"M1"}"#).await;
    let client = WxpayClient::new(test_config(endpoint, &signer)).expect("client");
    let reply = client.upload_media("license.jpg", b"image-bytes").await.expect("upload");
    assert_eq!(reply.media_id, "M1");
    let (request_line, headers, body) = handle.await.expect("task");
    assert!(request_line.starts_with("POST /v3/merchant/media/upload"), "{request_line}");
    assert!(headers.to_ascii_lowercase().contains("multipart/form-data"), "multipart content type");
    // multipart 原始体仅做形态断言：含 meta 字段名与文件名（细节校验归真实 POC）
    assert!(body.contains("name=\"meta\""), "meta part");
    assert!(body.contains("license.jpg"), "filename");
  }

  // -------------------------------------------------------------------------
  // 应答验签（B 增补批）：fail-closed 三分类
  // -------------------------------------------------------------------------

  #[tokio::test]
  async fn unsigned_success_response_rejected_fail_closed() {
    // 2xx JSON 应答缺验签头族 = 不可信——MUST NOT 解析（伪造成功面）
    let (endpoint, handle) = spawn_mock_unsigned("HTTP/1.1 200 OK", r#"{"trade_state":"SUCCESS"}"#).await;
    let client = WxpayClient::new(test_config(endpoint, &test_private_key())).expect("client");
    let err = client.query_partner_order_by_out_trade_no("NO1", "SUB1").await.expect_err("unsigned 2xx");
    assert!(matches!(err, WxpayError::Signature), "got {err:?}");
    handle.await.expect("task");
  }

  #[tokio::test]
  async fn tampered_signature_rejected_fail_closed() {
    // 头族齐备但签名钥不符（篡改 / 伪造面）→ Signature，不解析
    let (endpoint, handle) = spawn_mock_wrong_key("HTTP/1.1 200 OK", r#"{"trade_state":"SUCCESS"}"#).await;
    let client = WxpayClient::new(test_config(endpoint, &test_private_key())).expect("client");
    let err = client.query_partner_order_by_out_trade_no("NO1", "SUB1").await.expect_err("wrong key");
    assert!(matches!(err, WxpayError::Signature), "got {err:?}");
    handle.await.expect("task");
  }

  #[tokio::test]
  async fn anonymous_error_response_is_unavailable() {
    // 未声明身份的错误应答（中间设施 502 页一类）——不解析、不信任，归可重试面
    let (endpoint, handle) = spawn_mock_unsigned("HTTP/1.1 502 Bad Gateway", "<html>proxy error</html>").await;
    let client = WxpayClient::new(test_config(endpoint, &test_private_key())).expect("client");
    let err = client.query_partner_order_by_out_trade_no("NO1", "SUB1").await.expect_err("anon 502");
    assert!(matches!(err, WxpayError::Unavailable { .. }), "got {err:?}");
    handle.await.expect("task");
  }

  #[tokio::test]
  async fn authenticated_4xx_still_classified_invalid() {
    // 已验签的官方错误体（4xx 带头族且验签通过）→ 正常错误两分类，非验签面
    let signer = test_private_key();
    let (endpoint, handle) =
      spawn_mock(signer.clone(), "HTTP/1.1 404 Not Found", r#"{"code":"RESOURCE_NOT_EXISTS","message":"订单不存在"}"#)
        .await;
    let client = WxpayClient::new(test_config(endpoint, &signer)).expect("client");
    let err = client.query_partner_order_by_out_trade_no("NO1", "SUB1").await.expect_err("signed 404");
    match err {
      WxpayError::Invalid { code, .. } => assert_eq!(code, "RESOURCE_NOT_EXISTS"),
      other => panic!("expected Invalid, got {other:?}"),
    }
    handle.await.expect("task");
  }

  #[tokio::test]
  async fn empty_204_response_accepted() {
    // 204 无应答体（关单应答形态）——无验签对象、无解析面，放行
    let (endpoint, handle) = spawn_mock_unsigned("HTTP/1.1 204 No Content", "").await;
    let client = WxpayClient::new(test_config(endpoint, &test_private_key())).expect("client");
    client.close_partner_order("NO1", "SUB1").await.expect("close 204");
    handle.await.expect("task");
  }

  // -------------------------------------------------------------------------
  // 主备域名切换（B 增补批，官方 4012082567 失败重试策略）
  // -------------------------------------------------------------------------

  #[tokio::test]
  async fn transport_failure_fails_over_to_backup_then_fails_back() {
    // 主域：第 1 连接断开（未知结果）→ 客户端同参同号换备域成功（驻备域）；
    // 探测间隔到期后第 2 请求回探主域成功（回切）。
    let signer = test_private_key();
    let (primary, primary_conns) =
      spawn_drop_then_mock(signer.clone(), "HTTP/1.1 200 OK", r#"{"out_trade_no":"NO1","trade_state":"SUCCESS"}"#)
        .await;
    let (backup, backup_handle) =
      spawn_mock(signer.clone(), "HTTP/1.1 200 OK", r#"{"out_trade_no":"NO1","trade_state":"SUCCESS"}"#).await;
    let config = config_from(primary, backup, &signer);
    let client = WxpayClient::new({
      let mut config = config;
      config.backup_probe_interval = std::time::Duration::from_millis(1);
      config
    })
    .expect("client");

    // 请求 1：主域断连 → 备域签名应答成功
    let reply = client.query_partner_order_by_out_trade_no("NO1", "SUB1").await.expect("via backup");
    assert_eq!(reply.trade_state.as_deref(), Some("SUCCESS"));
    assert_eq!(primary_conns.load(Ordering::SeqCst), 1);
    let (backup_request, _h, _b) = backup_handle.await.expect("backup served");
    assert!(backup_request.contains("/v3/pay/partner/transactions/out-trade-no/NO1"), "{backup_request}");

    // 探测间隔已过：请求 2 先试主域（回探）→ 成功即回切
    tokio::time::sleep(std::time::Duration::from_millis(5)).await;
    client.query_partner_order_by_out_trade_no("NO1", "SUB1").await.expect("failback to primary");
    assert_eq!(primary_conns.load(Ordering::SeqCst), 2, "probe must hit primary again");
  }

  #[tokio::test]
  async fn business_rejection_does_not_cross_domain() {
    // 4xx 业务拒绝 = 已知结果——MUST NOT 跨域盲重试（备域零命中）
    let signer = test_private_key();
    let (primary, primary_handle) =
      spawn_mock(signer.clone(), "HTTP/1.1 400 Bad Request", r#"{"code":"PARAM_ERROR","message":"参数错误"}"#).await;
    let (backup, backup_handle) = spawn_mock(signer.clone(), "HTTP/1.1 200 OK", r#"{"trade_state":"SUCCESS"}"#).await;
    let client = WxpayClient::new(config_from(primary, backup, &signer)).expect("client");

    let err = client.query_partner_order_by_out_trade_no("NO1", "SUB1").await.expect_err("4xx no cross-domain");
    assert!(matches!(err, WxpayError::Invalid { .. }), "got {err:?}");
    assert!(!backup_handle.is_finished(), "backup domain MUST NOT be hit on business rejection");
    primary_handle.await.expect("primary served");
    assert!(!backup_handle.is_finished());
  }

  #[tokio::test]
  async fn failover_shared_across_client_clones() {
    // 克隆共享域名偏好（换域记忆跨请求 / 跨克隆一致）
    let signer = test_private_key();
    let (primary, _primary_conns) = spawn_dropper().await;
    let (backup, backup_handle) =
      spawn_mock(signer.clone(), "HTTP/1.1 200 OK", r#"{"out_trade_no":"NO1","trade_state":"SUCCESS"}"#).await;
    let client = WxpayClient::new(config_from(primary, backup, &signer)).expect("client");
    let cloned = client.clone();
    let reply = client.query_partner_order_by_out_trade_no("NO1", "SUB1").await.expect("failover");
    assert_eq!(reply.trade_state.as_deref(), Some("SUCCESS"));
    backup_handle.await.expect("backup served");
    drop(cloned);
  }

  // -------------------------------------------------------------------------
  // 发起异常退款（B 增补批，官方 4013080627）
  // -------------------------------------------------------------------------

  #[tokio::test]
  async fn apply_abnormal_refund_user_bank_card() {
    let signer = test_private_key();
    let (endpoint, handle) =
      spawn_mock(signer.clone(), "HTTP/1.1 200 OK", r#"{"refund_id":"50000000382019052709732678859","out_refund_no":"RN1","transaction_id":"TX1","out_trade_no":"NO1","channel":"OTHER_BANKCARD","user_received_account":"工商银行借记卡","status":"SUCCESS","create_time":"2020-12-01T16:18:12+08:00","funds_account":"UNSETTLED"}"#).await;
    let client = WxpayClient::new(test_config(endpoint, &signer)).expect("client");
    let reply = client
      .apply_abnormal_refund(&AbnormalRefundParams {
        refund_id: "50000000382019052709732678859",
        sub_mchid: "SUB1",
        out_refund_no: "RN1",
        channel: AbnormalRefundChannel::UserBankCard {
          bank_type: "工商银行",
          bank_account: "6222020200112233445",
          real_name: "张三",
        },
      })
      .await
      .expect("apply abnormal refund");
    // ABNORMAL → SUCCESS 迁移 + OTHER_BANKCARD 改道入账（官方应答形态）
    assert_eq!(reply.status.as_deref(), Some("SUCCESS"));
    assert_eq!(reply.channel.as_deref(), Some("OTHER_BANKCARD"));

    let (request_line, headers, body) = handle.await.expect("task");
    assert_eq!(request_line, "POST /v3/refund/domestic/refunds/50000000382019052709732678859/apply-abnormal-refund");
    // 加密钥声明随附（卡号 / 姓名 OAEP 加密）
    assert!(
      headers.to_ascii_lowercase().contains(&"wechatpay-serial: pub_key_id_test0001".to_owned()),
      "serial header"
    );
    let body = serde_json::from_str::<serde_json::Value>(&body).expect("body json");
    assert_eq!(body["sub_mchid"], "SUB1");
    assert_eq!(body["out_refund_no"], "RN1");
    assert_eq!(body["type"], "USER_BANK_CARD");
    assert_eq!(body["bank_type"], "工商银行");
    // 卡号 / 姓名不得明文（密文 Base64）
    assert!(!body.to_string().contains("6222020200112233445"), "bank account plaintext must not leak");
    assert!(!body.to_string().contains("张三"), "real name plaintext must not leak");
    use base64::Engine as _;
    for field in ["bank_account", "real_name"] {
      let ciphertext = body[field].as_str().expect("ciphertext");
      assert!(
        base64::engine::general_purpose::STANDARD.decode(ciphertext).is_ok(),
        "{field} must be base64 ciphertext"
      );
    }
  }

  #[tokio::test]
  async fn apply_abnormal_refund_merchant_card() {
    let signer = test_private_key();
    let (endpoint, handle) = spawn_mock(
      signer.clone(),
      "HTTP/1.1 200 OK",
      r#"{"refund_id":"RID1","out_refund_no":"RN1","status":"PROCESSING","channel":"ORIGINAL"}"#,
    )
    .await;
    let client = WxpayClient::new(test_config(endpoint, &signer)).expect("client");
    let reply = client
      .apply_abnormal_refund(&AbnormalRefundParams {
        refund_id: "RID1",
        sub_mchid: "SUB1",
        out_refund_no: "RN1",
        channel: AbnormalRefundChannel::MerchantBankCard,
      })
      .await
      .expect("apply merchant card");
    assert_eq!(reply.status.as_deref(), Some("PROCESSING"));

    let (request_line, headers, body) = handle.await.expect("task");
    assert_eq!(request_line, "POST /v3/refund/domestic/refunds/RID1/apply-abnormal-refund");
    // 商户账户腿无敏感字段——无加密钥声明头
    assert!(!headers.to_ascii_lowercase().contains("wechatpay-serial:"), "no serial header expected for merchant card");
    let body = serde_json::from_str::<serde_json::Value>(&body).expect("body json");
    assert_eq!(body["type"], "MERCHANT_BANK_CARD");
    assert!(body.get("bank_account").is_none() && body.get("real_name").is_none() && body.get("bank_type").is_none());
  }

  #[test]
  fn debug_redacted_for_client_types() {
    let signer = test_private_key();
    let client = WxpayClient::new(test_config(String::new(), &signer)).expect("client");
    let dbg = format!("{:?}", client.config().private_key);
    assert!(dbg.contains("<REDACTED>"));
    let sensitive = client.encrypt_sensitive("secret-name").expect("encrypt");
    assert!(sensitive.serial.contains("PUB_KEY_ID"));
  }
}
