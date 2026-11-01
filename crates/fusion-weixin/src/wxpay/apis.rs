//! typed 最小 API 面（服务商模式，官方合作伙伴文档树 2026-10-30 复核——
//! 路径 / 参数 / 枚举均以官方 curl 示例与参数表为准，出处注释随端点标注）。
//!
//! 形态约定：请求侧以参数结构体 + `json!` 就地构造（字段名与官方文档逐字对齐，
//! 防拼错）；应答侧 typed `Deserialize`（可选字段 `Option` + `#[serde(default)]`
//! 容忍官方增量）。进件提交体量大且敏感字段需先经
//! [`WxpayClient::encrypt_sensitive`] 预加密——以 `serde_json::Value` 透传
//! （M1 消费侧扩 typed 形状，见 b059 D1）。

use serde::Deserialize;
use serde_json::{Value, json};

use super::bill::BillAlgorithm;
use super::client::WxpayClient;
use super::error::WxpayError;

// ---------------------------------------------------------------------------
// 支付族（官方：JSAPI支付 / 商户订单号查询订单 / 关闭订单——partner 路径）
// ---------------------------------------------------------------------------

/// 支付者标识（官方口径：`payer.sp_openid` / `payer.sub_openid` **二选一必填**，
/// openid 必须与下单所用 appid 同源——`Sp` 对 `sp_appid`、`Sub` 对 `sub_appid`）。
pub enum PayerOpenid<'a> {
  /// 用户在服务商 sp_appid 下的 openid。
  Sp(&'a str),
  /// 用户在特约商户 sub_appid 下的 openid（要求 `sub_appid` 同时上送）。
  Sub(&'a str),
}

/// 服务商 JSAPI 下单参数（`POST /v3/pay/partner/transactions/jsapi`——
/// 官方必填：sp_appid / sp_mchid / sub_mchid / description / out_trade_no / notify_url /
/// amount / payer）。
pub struct JsapiOrderParams<'a> {
  /// 服务商 AppID（官方必填——与 sp_mchid 有绑定关系）。
  pub sp_appid: &'a str,
  /// 商品描述。
  pub description: &'a str,
  /// 商户订单号（服务商商户号下唯一——本仓复用 `order_no`）。
  pub out_trade_no: &'a str,
  /// 回调通知地址（`notify_url` 单源 = 公网基址派生）。
  pub notify_url: &'a str,
  /// 订单金额（分）。
  pub amount_total: i64,
  /// 特约商户号（收款方）。
  pub sub_mchid: &'a str,
  /// 特约商户 AppID（官方可选；`payer = Sub` 时必上——openid 同源纪律）。
  pub sub_appid: Option<&'a str>,
  /// 支付者 openid（sp/sub 二选一）。
  pub payer: PayerOpenid<'a>,
  /// 分账标记（下单冻结——分账链前置）。
  pub profit_sharing: bool,
  /// 附加数据（回调原样返回；可空）。
  pub attach: Option<&'a str>,
  /// 订单失效时间（RFC3339；可空 = 平台缺省）。
  pub time_expire: Option<&'a str>,
}

/// JSAPI 下单应答（`{prepay_id}`）。
#[derive(Debug, Deserialize)]
pub struct JsapiOrderReply {
  pub prepay_id: String,
}

/// 订单查询应答（trade_state 官方枚举原文透传：SUCCESS / NOTPAY / CLOSED / REVOKED /
/// USERPAYING / PAYERROR / REFUND 等——语义判定归消费方）。
#[derive(Debug, Deserialize)]
pub struct PartnerOrderQuery {
  pub sp_mchid: Option<String>,
  pub sub_mchid: Option<String>,
  pub out_trade_no: Option<String>,
  pub transaction_id: Option<String>,
  pub trade_type: Option<String>,
  pub trade_state: Option<String>,
  pub trade_state_desc: Option<String>,
  pub success_time: Option<String>,
  #[serde(default)]
  pub amount: Option<PartnerOrderAmount>,
}

#[derive(Debug, Deserialize)]
pub struct PartnerOrderAmount {
  pub total: Option<i64>,
  pub payer_total: Option<i64>,
  pub currency: Option<String>,
}

impl WxpayClient {
  /// 服务商 JSAPI 下单（官方：JSAPI下单-4012738519）。
  pub async fn jsapi_partner_order(&self, p: &JsapiOrderParams<'_>) -> Result<JsapiOrderReply, WxpayError> {
    let payer = match &p.payer {
      PayerOpenid::Sp(openid) => {
        json!({ "sp_openid": openid })
      }
      PayerOpenid::Sub(openid) => {
        // openid 同源纪律：sub_openid 必须由 sub_appid 转换得到（官方 payer 行口径）
        if p.sub_appid.is_none() {
          return Err(WxpayError::Invalid {
            code: "PAYER_SUB_OPENID_REQUIRES_SUB_APPID".to_owned(),
            message: "sub_openid must pair with sub_appid (official payer rule)".to_owned(),
          });
        }
        json!({ "sub_openid": openid })
      }
    };
    let mut body = json!({
      "sp_appid": p.sp_appid,
      "sp_mchid": self.config().mchid,
      "sub_mchid": p.sub_mchid,
      "description": p.description,
      "out_trade_no": p.out_trade_no,
      "notify_url": p.notify_url,
      "amount": { "total": p.amount_total, "currency": "CNY" },
      "payer": payer,
      "settle_info": { "profit_sharing": p.profit_sharing },
    });
    if let Some(sub_appid) = p.sub_appid {
      body["sub_appid"] = json!(sub_appid);
    }
    if let Some(attach) = p.attach {
      body["attach"] = json!(attach);
    }
    if let Some(time_expire) = p.time_expire {
      body["time_expire"] = json!(time_expire);
    }
    let value = self
      .execute_json(reqwest::Method::POST, "/v3/pay/partner/transactions/jsapi", Some(&body), None)
      .await?;
    serde_json::from_value(value).map_err(|_| WxpayError::malformed("jsapi order reply"))
  }

  /// 商户订单号查询订单（官方：商户订单号查询订单-4012739008）。
  pub async fn query_partner_order_by_out_trade_no(
    &self,
    out_trade_no: &str,
    sub_mchid: &str,
  ) -> Result<PartnerOrderQuery, WxpayError> {
    let path = format!(
      "/v3/pay/partner/transactions/out-trade-no/{out_trade_no}?sp_mchid={}&sub_mchid={sub_mchid}",
      self.config().mchid
    );
    let value = self.execute_json(reqwest::Method::GET, &path, None, None).await?;
    serde_json::from_value(value).map_err(|_| WxpayError::malformed("order query reply"))
  }

  /// 微信支付订单号查询订单（官方：微信支付订单号查询订单-4012738964；掉单查单 sweeper 用）。
  pub async fn query_partner_order_by_transaction_id(
    &self,
    transaction_id: &str,
    sub_mchid: &str,
  ) -> Result<PartnerOrderQuery, WxpayError> {
    let path =
      format!("/v3/pay/partner/transactions/{transaction_id}?sp_mchid={}&sub_mchid={sub_mchid}", self.config().mchid);
    let value = self.execute_json(reqwest::Method::GET, &path, None, None).await?;
    serde_json::from_value(value).map_err(|_| WxpayError::malformed("order query reply"))
  }

  /// 关闭订单（官方：关闭订单-4012739019；关单竞态协议的微信关单前置）。
  pub async fn close_partner_order(&self, out_trade_no: &str, sub_mchid: &str) -> Result<(), WxpayError> {
    let path = format!("/v3/pay/partner/transactions/out-trade-no/{out_trade_no}/close");
    let body = json!({ "sp_mchid": self.config().mchid, "sub_mchid": sub_mchid });
    self.execute_json(reqwest::Method::POST, &path, Some(&body), None).await?;
    Ok(())
  }
}

// ---------------------------------------------------------------------------
// 退款族（官方：订单退款 / 申请退款-4013080625 / 查询单笔退款-4013080626）
// ---------------------------------------------------------------------------

/// 退款申请参数（`POST /v3/refund/domestic/refunds`；受理成功 ≠ 退款成功——
/// 结果以通知 + 查询为准）。
pub struct RefundParams<'a> {
  /// 商户订单号（与 `transaction_id` 二选一）。
  pub out_trade_no: &'a str,
  /// 商户退款单号（稳定唯一——操作单族 `out_refund_no` 复用位）。
  pub out_refund_no: &'a str,
  /// 退款金额（分）。
  pub refund_amount: i64,
  /// 原订单金额（分）。
  pub total_amount: i64,
  /// 特约商户号。
  pub sub_mchid: &'a str,
  /// 退款原因（可空）。
  pub reason: Option<&'a str>,
  /// 退款回调地址（可空 = 商户平台配置）。
  pub notify_url: Option<&'a str>,
}

/// 退款应答（status 官方枚举原文：SUCCESS / CLOSED / PROCESSING / **ABNORMAL**
/// ——ABNORMAL = 用户卡作废/冻结，MUST NOT 盲重试，转异常退款通道）。
#[derive(Debug, Deserialize)]
pub struct RefundReply {
  pub refund_id: Option<String>,
  pub out_refund_no: Option<String>,
  pub out_trade_no: Option<String>,
  pub transaction_id: Option<String>,
  pub status: Option<String>,
  pub success_time: Option<String>,
  pub create_time: Option<String>,
  pub user_received_account: Option<String>,
}

/// 异常退款处理方式（官方 `type` 字段两枚举——4013080627）。
pub enum AbnormalRefundChannel<'a> {
  /// 退款至用户银行卡（仅限官方明示 14 家银行**借记卡**：招行 / 交通 / 农行 /
  /// 建行 / 工商 / 中行 / 平安 / 浦发 / 中信 / 光大 / 民生 / 兴业 / 广发 / 邮储 /
  /// 宁波银行；`bank_type` / `bank_account` / `real_name` 三件必填——后两者
  /// 内部 OAEP 加密 + `Wechatpay-Serial` 声明）。
  UserBankCard {
    /// 开户银行（字符串银行标识——官方银行类型列表 4012082814）。
    bank_type: &'a str,
    /// 收款银行卡号明文（内部加密）。
    bank_account: &'a str,
    /// 收款用户姓名明文（内部加密）。
    real_name: &'a str,
  },
  /// 退款至交易商户银行账户。
  MerchantBankCard,
}

/// 发起异常退款参数（`POST /v3/refund/domestic/refunds/{refund_id}/
/// apply-abnormal-refund`——前置 = 查询 / 通知确认 ABNORMAL；操作单族消费侧
/// 语义〔非死终态处置、人工受理门〕归 b059 M2 saga，本层只做协议面）。
pub struct AbnormalRefundParams<'a> {
  /// 微信支付退款单号（path 位——申请退款受理时返回）。
  pub refund_id: &'a str,
  /// 特约商户号。
  pub sub_mchid: &'a str,
  /// 商户退款单号（原申请退款时传入）。
  pub out_refund_no: &'a str,
  /// 处理方式。
  pub channel: AbnormalRefundChannel<'a>,
}

/// 发起异常退款应答（官方 4013080627；`channel = OTHER_BANKCARD` = 异常退款
/// 已改道入账；`status` 可直达 SUCCESS——ABNORMAL → SUCCESS 迁移完成）。
#[derive(Debug, Deserialize)]
pub struct AbnormalRefundReply {
  pub refund_id: Option<String>,
  pub out_refund_no: Option<String>,
  pub transaction_id: Option<String>,
  pub out_trade_no: Option<String>,
  /// ORIGINAL / BALANCE / OTHER_BALANCE / OTHER_BANKCARD（异常退款改道）。
  pub channel: Option<String>,
  pub user_received_account: Option<String>,
  pub status: Option<String>,
  pub success_time: Option<String>,
  pub create_time: Option<String>,
  pub funds_account: Option<String>,
}

impl WxpayClient {
  /// 申请退款（官方：申请退款-4013080625）。
  pub async fn create_refund(&self, p: &RefundParams<'_>) -> Result<RefundReply, WxpayError> {
    let mut body = json!({
      "sub_mchid": p.sub_mchid,
      "out_trade_no": p.out_trade_no,
      "out_refund_no": p.out_refund_no,
      "amount": { "refund": p.refund_amount, "total": p.total_amount, "currency": "CNY" },
    });
    if let Some(reason) = p.reason {
      body["reason"] = json!(reason);
    }
    if let Some(notify_url) = p.notify_url {
      body["notify_url"] = json!(notify_url);
    }
    let value = self.execute_json(reqwest::Method::POST, "/v3/refund/domestic/refunds", Some(&body), None).await?;
    serde_json::from_value(value).map_err(|_| WxpayError::malformed("refund reply"))
  }

  /// 查询单笔退款·按商户退款单号（官方：查询单笔退款-4013080626；
  /// 官方建议 1 分钟间隔轮询、超 5 分钟衰减——恢复主链口径同源）。
  pub async fn query_refund(&self, out_refund_no: &str, sub_mchid: &str) -> Result<RefundReply, WxpayError> {
    let path = format!("/v3/refund/domestic/refunds/{out_refund_no}?sub_mchid={sub_mchid}");
    let value = self.execute_json(reqwest::Method::GET, &path, None, None).await?;
    serde_json::from_value(value).map_err(|_| WxpayError::malformed("refund query reply"))
  }

  /// 发起异常退款（官方：发起异常退款-4013080627；`POST /v3/refund/domestic/
  /// refunds/{refund_id}/apply-abnormal-refund`——ABNORMAL 非死终态的处置通道）。
  ///
  /// 前置：退款结果通知 / 查询退款确认 `status = ABNORMAL`（用户卡作废 / 冻结
  /// 致原路退款失败）方可调用；应答 `status` 可直达 `SUCCESS`（迁移完成）。
  /// `USER_BANK_CARD` 仅限官方明示 14 家银行借记卡；`bank_account` / `real_name`
  /// 内部 OAEP 加密 + `Wechatpay-Serial` 声明。频率限制 150qps。
  pub async fn apply_abnormal_refund(&self, p: &AbnormalRefundParams<'_>) -> Result<AbnormalRefundReply, WxpayError> {
    let (mut body, serial_header) = match &p.channel {
      AbnormalRefundChannel::UserBankCard { bank_type, bank_account, real_name } => {
        let account = self.encrypt_sensitive(bank_account)?;
        let name = self.encrypt_sensitive(real_name)?;
        // 同一 verifier 钥加密——两密文同序列号（`Wechatpay-Serial` 单值声明）
        debug_assert_eq!(account.serial, name.serial);
        (
          json!({
            "type": "USER_BANK_CARD",
            "bank_type": bank_type,
            "bank_account": account.ciphertext_b64,
            "real_name": name.ciphertext_b64,
          }),
          Some(account.serial),
        )
      }
      AbnormalRefundChannel::MerchantBankCard => (json!({ "type": "MERCHANT_BANK_CARD" }), None),
    };
    body["sub_mchid"] = json!(p.sub_mchid);
    body["out_refund_no"] = json!(p.out_refund_no);
    let path = format!("/v3/refund/domestic/refunds/{}/apply-abnormal-refund", p.refund_id);
    let value = self.execute_json(reqwest::Method::POST, &path, Some(&body), serial_header.as_deref()).await?;
    serde_json::from_value(value).map_err(|_| WxpayError::malformed("abnormal refund reply"))
  }
}

// ---------------------------------------------------------------------------
// 进件族（官方：特约商户进件 / 提交申请单-4012719997 / 申请单号查询-4012697052 /
// 业务申请编号查询-4012697168 / 文件上传-4012760490）
// ---------------------------------------------------------------------------

/// 提交申请单应答（`{applyment_id}`——无状态；状态经查询接口轮询，无 API 回调）。
#[derive(Debug, Deserialize)]
pub struct ApplymentSubmitReply {
  pub applyment_id: i64,
}

/// 申请单驳回明细（仅 `APPLYMENT_STATE_REJECTED` 返回）。
#[derive(Debug, Deserialize)]
pub struct ApplymentAuditDetail {
  pub field: Option<String>,
  pub field_name: Option<String>,
  pub reject_reason: Option<String>,
}

/// 申请单状态应答（官方八态原文 `APPLYMENT_STATE_*` 透传——本地映射归消费方，
/// 语义见 b059 模型②）。
#[derive(Debug, Deserialize)]
pub struct ApplymentState {
  pub business_code: Option<String>,
  pub applyment_id: i64,
  /// 仅 TO_BE_SIGNED / SIGNING / FINISHED 返回。
  pub sub_mchid: Option<String>,
  /// 超管签约链接（必返——核对联系信息 / 账户验证 / 签约动作链入口）。
  pub sign_url: Option<String>,
  pub applyment_state: Option<String>,
  pub applyment_state_msg: Option<String>,
  #[serde(default)]
  pub audit_detail: Vec<ApplymentAuditDetail>,
}

/// 媒体上传应答（`{media_id}`——进件材料图片预传）。
#[derive(Debug, Deserialize)]
pub struct MediaUploadReply {
  pub media_id: String,
}

impl WxpayClient {
  /// 提交特约商户进件申请单（官方：提交申请单-4012719997）。
  ///
  /// `body` 由消费方构造（M0 Value 透传——敏感字段〔联系人姓名 / 证件号 / 手机号 /
  /// 结算账户等〕MUST 先经 [`WxpayClient::encrypt_sensitive`] 加密后嵌入；
  /// 图片走 [`WxpayClient::upload_media`] 预传取 MediaID；`business_code` 服务商唯一、
  /// 驳回后同号覆盖重提——官方原文口径）。
  pub async fn submit_applyment(&self, body: &Value) -> Result<ApplymentSubmitReply, WxpayError> {
    let serial = self.config().verifier_key.serial();
    let value = self
      .execute_json(reqwest::Method::POST, "/v3/applyment4sub/applyment/", Some(body), Some(serial))
      .await?;
    serde_json::from_value(value).map_err(|_| WxpayError::malformed("applyment submit reply"))
  }

  /// 按申请单号查询进件状态（官方：申请单号查询申请状态-4012697052——注意路径
  /// 含 `applyment_id/` 段）。
  pub async fn query_applyment_by_id(&self, applyment_id: i64) -> Result<ApplymentState, WxpayError> {
    let path = format!("/v3/applyment4sub/applyment/applyment_id/{applyment_id}");
    let value = self.execute_json(reqwest::Method::GET, &path, None, None).await?;
    serde_json::from_value(value).map_err(|_| WxpayError::malformed("applyment state reply"))
  }

  /// 按业务申请编号查询进件状态（官方：业务申请编号查询申请状态-4012697168——
  /// 提交回执丢失后的恢复查询位）。
  pub async fn query_applyment_by_business_code(&self, business_code: &str) -> Result<ApplymentState, WxpayError> {
    let path = format!("/v3/applyment4sub/applyment/business_code/{business_code}");
    let value = self.execute_json(reqwest::Method::GET, &path, None, None).await?;
    serde_json::from_value(value).map_err(|_| WxpayError::malformed("applyment state reply"))
  }

  /// 媒体上传（官方：文件上传-4012760490——multipart，签名串 body 计空串；
  /// meta = `{filename, sha256}`。multipart 体按次重建——主备换域重试同参）。
  pub async fn upload_media(&self, filename: &str, content: &[u8]) -> Result<MediaUploadReply, WxpayError> {
    let filename = filename.to_owned();
    let content: std::sync::Arc<Vec<u8>> = std::sync::Arc::new(content.to_vec());
    let make_form = move || {
      use reqwest::multipart::{Form, Part};
      let sha256_hex = {
        use sha2::Digest;
        hex::encode(sha2::Sha256::digest(content.as_slice()))
      };
      let meta = json!({ "filename": filename, "sha256": sha256_hex });
      Form::new()
        .text("meta", meta.to_string())
        .part("media", Part::bytes(content.to_vec()).file_name(filename.clone()))
    };
    let value = self.execute_multipart("/v3/merchant/media/upload", make_form).await?;
    serde_json::from_value(value).map_err(|_| WxpayError::malformed("media upload reply"))
  }
}

// ---------------------------------------------------------------------------
// 分账族（官方：分账 / 添加接收方-4012690944 / 删除-4012466868 / 请求分账-4012690683 /
// 查询结果-4012466850 / 解冻-4012466860 / 剩余待分-4012457927 / 回退-4012466854 /
// 查回退-4012466858 / 最大比例-4012466864）
// ---------------------------------------------------------------------------

/// 添加分账接收方参数（`POST /v3/profitsharing/receivers/add`——按 sub_mchid 维度
/// 登记；type=MERCHANT_ID 时 name 必传且需公钥加密——本方法内部加密并附
/// `Wechatpay-Serial`）。
pub struct ReceiverAddParams<'a> {
  /// 分账出资特约商户号（接收方按子商户维度登记）。
  pub sub_mchid: &'a str,
  /// 服务商 AppID（必填）。
  pub appid: &'a str,
  /// 特约商户 AppID（官方可选；PERSONAL_SUB_OPENID 型接收方与 sub_appid 同源时上送）。
  pub sub_appid: Option<&'a str>,
  /// 接收方账号（商户号）。
  pub account: &'a str,
  /// 接收方名称明文（商户全称；小微/个体户 = 开户人姓名）——内部 OAEP 加密。
  pub name_plaintext: &'a str,
  /// 关系类型（11 枚举原文：SERVICE_PROVIDER / PLATFORM / STORE / …）。
  pub relation_type: &'a str,
  /// 自定义关系（relation_type=CUSTOM 时必填）。
  pub custom_relation: Option<&'a str>,
}

/// 删除分账接收方参数（`POST /v3/profitsharing/receivers/delete`）。
pub struct ReceiverDeleteParams<'a> {
  pub sub_mchid: &'a str,
  pub appid: &'a str,
  pub account: &'a str,
}

/// 请求分账参数（`POST /v3/profitsharing/orders`——`state=FINISHED` 仅代表动账执行
/// 完毕，逐腿 result 权威）。
pub struct ShareOrderParams<'a> {
  pub sub_mchid: &'a str,
  pub appid: &'a str,
  /// 微信支付订单号（原交易）。
  pub transaction_id: &'a str,
  /// 商户分账单号（稳定唯一——操作单族 `out_order_no` 复用位）。
  pub out_order_no: &'a str,
  /// 是否解冻剩余未分资金。
  pub unfreeze_unsplit: bool,
  /// 分账接收腿（金额 > 0 才入；name = None 时不传该字段）。
  pub receivers: Vec<ShareReceiverInput<'a>>,
}

pub struct ShareReceiverInput<'a> {
  /// MERCHANT_ID / PERSONAL_OPENID / PERSONAL_SUB_OPENID。
  pub receiver_type: &'a str,
  pub account: &'a str,
  /// 接收方名称明文（MERCHANT_ID 必传——内部 OAEP 加密；None = 不传）。
  pub name_plaintext: Option<&'a str>,
  pub amount: i64,
  pub description: &'a str,
}

/// 分账腿结果（result 官方枚举：PENDING / SUCCESS / **CLOSED**——CLOSED 时
/// `fail_reason` 八值原文：ACCOUNT_ABNORMAL / NO_RELATION / RECEIVER_HIGH_RISK /
/// RECEIVER_REAL_NAME_NOT_VERIFIED / NO_AUTH / RECEIVER_RECEIPT_LIMIT /
/// PAYER_ACCOUNT_ABNORMAL / INVALID_REQUEST）。
#[derive(Debug, Deserialize)]
pub struct ShareReceiverResult {
  #[serde(rename = "type")]
  pub receiver_type: Option<String>,
  pub account: Option<String>,
  pub amount: Option<i64>,
  pub description: Option<String>,
  pub result: Option<String>,
  pub fail_reason: Option<String>,
  pub detail_id: Option<String>,
  pub create_time: Option<String>,
  pub finish_time: Option<String>,
}

/// 分账单应答（请求分账 / 查询分账结果 / 解冻共用形态）。
#[derive(Debug, Deserialize)]
pub struct ShareOrderReply {
  pub sub_mchid: Option<String>,
  pub order_id: Option<String>,
  pub out_order_no: Option<String>,
  pub transaction_id: Option<String>,
  /// PROCESSING / FINISHED。
  pub state: Option<String>,
  #[serde(default)]
  pub receivers: Vec<ShareReceiverResult>,
}

/// 查询剩余待分金额应答。
#[derive(Debug, Deserialize)]
pub struct UnsplitAmountReply {
  pub transaction_id: Option<String>,
  pub unsplit_amount: Option<i64>,
}

/// 分账回退参数（`POST /v3/profitsharing/return-orders`——仅原分账单 FINISHED 且
/// 该腿 result=SUCCESS 可回退；仅 MERCHANT_ID；180 天时限；同单上限 50 次；
/// `out_return_no` 新生成唯一、PROCESSING 勿换号重发）。
pub struct ReturnOrderParams<'a> {
  pub sub_mchid: &'a str,
  /// 原分账单号（order_id 与 out_order_no 二选一）。
  pub out_order_no: &'a str,
  pub out_return_no: &'a str,
  /// 原接收方账号（逐腿回退）。
  pub return_mchid: &'a str,
  pub amount: i64,
  pub description: &'a str,
}

/// 分账回退应答（result：PROCESSING / SUCCESS / **FAILED**——含 5 天未终态自动失败；
/// PROCESSING MUST 查询回退结果、勿变更商户回退单号重发）。
#[derive(Debug, Deserialize)]
pub struct ReturnOrderReply {
  pub order_id: Option<String>,
  pub out_return_no: Option<String>,
  pub out_order_no: Option<String>,
  pub return_mchid: Option<String>,
  pub amount: Option<i64>,
  pub result: Option<String>,
  pub fail_reason: Option<String>,
  pub finish_time: Option<String>,
  pub create_time: Option<String>,
}

/// 查询最大分账比例应答（max_ratio = **integer 万分比**，如 2000 = 20%——
/// 与本仓 `max_share_ratio_bp` 口径天然一致）。
#[derive(Debug, Deserialize)]
pub struct MaxShareRatioReply {
  pub sub_mchid: Option<String>,
  pub max_ratio: Option<i64>,
}

impl WxpayClient {
  /// 添加分账接收方（官方：添加分账接收方-4012690944）。
  pub async fn add_profitsharing_receiver(&self, p: &ReceiverAddParams<'_>) -> Result<(), WxpayError> {
    let encrypted = self.encrypt_sensitive(p.name_plaintext)?;
    let mut body = json!({
      "sub_mchid": p.sub_mchid,
      "appid": p.appid,
      "type": "MERCHANT_ID",
      "account": p.account,
      "name": encrypted.ciphertext_b64,
      "relation_type": p.relation_type,
    });
    if let Some(sub_appid) = p.sub_appid {
      body["sub_appid"] = json!(sub_appid);
    }
    if let Some(custom) = p.custom_relation {
      body["custom_relation"] = json!(custom);
    }
    self
      .execute_json(reqwest::Method::POST, "/v3/profitsharing/receivers/add", Some(&body), Some(&encrypted.serial))
      .await?;
    Ok(())
  }

  /// 删除分账接收方（官方：删除分账接收方-4012466868）。
  pub async fn delete_profitsharing_receiver(&self, p: &ReceiverDeleteParams<'_>) -> Result<(), WxpayError> {
    let body = json!({
      "sub_mchid": p.sub_mchid,
      "appid": p.appid,
      "type": "MERCHANT_ID",
      "account": p.account,
    });
    self
      .execute_json(reqwest::Method::POST, "/v3/profitsharing/receivers/delete", Some(&body), None)
      .await?;
    Ok(())
  }

  /// 请求分账（官方：请求分账-4012690683）。
  pub async fn create_share_order(&self, p: &ShareOrderParams<'_>) -> Result<ShareOrderReply, WxpayError> {
    let mut receivers = Vec::with_capacity(p.receivers.len());
    let mut serial_for_request: Option<String> = None;
    for receiver in &p.receivers {
      let mut leg = json!({
        "type": receiver.receiver_type,
        "account": receiver.account,
        "amount": receiver.amount,
        "description": receiver.description,
      });
      if let Some(name) = receiver.name_plaintext {
        let encrypted = self.encrypt_sensitive(name)?;
        leg["name"] = json!(encrypted.ciphertext_b64);
        serial_for_request = Some(encrypted.serial);
      }
      receivers.push(leg);
    }
    let body = json!({
      "sub_mchid": p.sub_mchid,
      "appid": p.appid,
      "transaction_id": p.transaction_id,
      "out_order_no": p.out_order_no,
      "unfreeze_unsplit": p.unfreeze_unsplit,
      "receivers": receivers,
    });
    let value = self
      .execute_json(reqwest::Method::POST, "/v3/profitsharing/orders", Some(&body), serial_for_request.as_deref())
      .await?;
    serde_json::from_value(value).map_err(|_| WxpayError::malformed("share order reply"))
  }

  /// 查询分账结果（官方：查询分账结果-4012466850——服务商主动查询 = 恢复主链权威）。
  pub async fn query_share_order(
    &self,
    out_order_no: &str,
    transaction_id: &str,
    sub_mchid: &str,
  ) -> Result<ShareOrderReply, WxpayError> {
    let path = format!("/v3/profitsharing/orders/{out_order_no}?sub_mchid={sub_mchid}&transaction_id={transaction_id}");
    let value = self.execute_json(reqwest::Method::GET, &path, None, None).await?;
    serde_json::from_value(value).map_err(|_| WxpayError::malformed("share query reply"))
  }

  /// 解冻剩余资金（官方：解冻剩余资金-4012466860——零费用订单不调分账直接解冻的
  /// unfreeze-only 单执行位）。
  pub async fn unfreeze_remaining(
    &self,
    sub_mchid: &str,
    transaction_id: &str,
    out_order_no: &str,
    description: &str,
  ) -> Result<ShareOrderReply, WxpayError> {
    let body = json!({
      "sub_mchid": sub_mchid,
      "transaction_id": transaction_id,
      "out_order_no": out_order_no,
      "description": description,
    });
    let value = self
      .execute_json(reqwest::Method::POST, "/v3/profitsharing/orders/unfreeze", Some(&body), None)
      .await?;
    serde_json::from_value(value).map_err(|_| WxpayError::malformed("unfreeze reply"))
  }

  /// 查询剩余待分金额（官方：查询剩余待分金额-4012457927——30 天窗口 / 自动解冻
  /// 对账口径的 `unsplit_amount`）。
  pub async fn query_unsplit_amount(
    &self,
    transaction_id: &str,
    sub_mchid: &str,
  ) -> Result<UnsplitAmountReply, WxpayError> {
    let path = format!("/v3/profitsharing/transactions/{transaction_id}/amounts?sub_mchid={sub_mchid}");
    let value = self.execute_json(reqwest::Method::GET, &path, None, None).await?;
    serde_json::from_value(value).map_err(|_| WxpayError::malformed("unsplit reply"))
  }

  /// 请求分账回退（官方：请求分账回退-4012466854）。
  pub async fn create_return_order(&self, p: &ReturnOrderParams<'_>) -> Result<ReturnOrderReply, WxpayError> {
    let body = json!({
      "sub_mchid": p.sub_mchid,
      "out_order_no": p.out_order_no,
      "out_return_no": p.out_return_no,
      "return_mchid": p.return_mchid,
      "amount": p.amount,
      "description": p.description,
    });
    let value = self
      .execute_json(reqwest::Method::POST, "/v3/profitsharing/return-orders", Some(&body), None)
      .await?;
    serde_json::from_value(value).map_err(|_| WxpayError::malformed("return order reply"))
  }

  /// 查询分账回退结果（官方：查询分账回退结果-4012466858）。
  pub async fn query_return_order(
    &self,
    out_return_no: &str,
    out_order_no: &str,
    sub_mchid: &str,
  ) -> Result<ReturnOrderReply, WxpayError> {
    let path =
      format!("/v3/profitsharing/return-orders/{out_return_no}?sub_mchid={sub_mchid}&out_order_no={out_order_no}");
    let value = self.execute_json(reqwest::Method::GET, &path, None, None).await?;
    serde_json::from_value(value).map_err(|_| WxpayError::malformed("return query reply"))
  }

  /// 查询最大分账比例（官方：查询最大分账比例-4012466864——max_ratio 万分比整数，
  /// 镜像同步 `max_share_ratio_bp` 的数据源）。
  pub async fn query_max_share_ratio(&self, sub_mchid: &str) -> Result<MaxShareRatioReply, WxpayError> {
    let path = format!("/v3/profitsharing/merchant-configs/{sub_mchid}");
    let value = self.execute_json(reqwest::Method::GET, &path, None, None).await?;
    serde_json::from_value(value).map_err(|_| WxpayError::malformed("max ratio reply"))
  }
}

// ---------------------------------------------------------------------------
// 账单族（官方：下载账单 / 申请所有-单个特约商户交易账单-4013080595 /
// 申请单个子商户资金账单-4012760249 / 下载账单-4013080597）
// ---------------------------------------------------------------------------

/// 交易账单应答（单对象形态；download_url 5 分钟有效；sub_mchid 可空 = 全量——
/// 小微商户无法按 sub_mchid 指定，只能全量拉取后过滤）。
#[derive(Debug, Deserialize)]
pub struct TradeBillReply {
  pub hash_type: Option<String>,
  pub hash_value: Option<String>,
  pub download_url: String,
}

/// 资金账单单文件项（多文件按 bill_sequence 顺序合并；encrypt_key 用商户证书公钥
/// 加密 + Base64——商户私钥解密见 [`super::bill::decrypt_bill_key`]）。
#[derive(Debug, Deserialize)]
pub struct FundflowBillItem {
  pub bill_sequence: Option<i64>,
  pub hash_type: Option<String>,
  pub hash_value: Option<String>,
  pub download_url: String,
  pub encrypt_key: Option<String>,
  pub nonce: Option<String>,
}

/// 资金账单应答（多文件列表形态）。
#[derive(Debug, Deserialize)]
pub struct FundflowBillReply {
  pub download_bill_count: Option<i64>,
  #[serde(default)]
  pub download_bill_list: Vec<FundflowBillItem>,
}

impl WxpayClient {
  /// 申请交易账单（官方：申请所有-单个特约商户交易账单-4013080595；tar_type 缺省
  /// 不压缩——`None`）。
  pub async fn get_tradebill(
    &self,
    bill_date: &str,
    sub_mchid: Option<&str>,
    bill_type: &str,
    tar_type: Option<&str>,
  ) -> Result<TradeBillReply, WxpayError> {
    let mut path = format!("/v3/bill/tradebill?bill_date={bill_date}&bill_type={bill_type}");
    if let Some(sub_mchid) = sub_mchid {
      path.push_str(&format!("&sub_mchid={sub_mchid}"));
    }
    if let Some(tar_type) = tar_type {
      path.push_str(&format!("&tar_type={tar_type}"));
    }
    let value = self.execute_json(reqwest::Method::GET, &path, None, None).await?;
    serde_json::from_value(value).map_err(|_| WxpayError::malformed("tradebill reply"))
  }

  /// 申请单个子商户资金账单（官方：申请单个子商户资金账单-4012760249——sub_mchid
  /// 必填；account_type：BASIC / OPERATION / FEES / DEPOSIT）。
  pub async fn get_sub_fundflow_bill(
    &self,
    bill_date: &str,
    sub_mchid: &str,
    account_type: &str,
    algorithm: BillAlgorithm,
    tar_type: Option<&str>,
  ) -> Result<FundflowBillReply, WxpayError> {
    let mut path = format!(
      "/v3/bill/sub-merchant-fundflowbill?sub_mchid={sub_mchid}&bill_date={bill_date}&account_type={account_type}&algorithm={}",
      algorithm.as_str()
    );
    if let Some(tar_type) = tar_type {
      path.push_str(&format!("&tar_type={tar_type}"));
    }
    let value = self.execute_json(reqwest::Method::GET, &path, None, None).await?;
    serde_json::from_value(value).map_err(|_| WxpayError::malformed("fundflowbill reply"))
  }

  /// 下载账单文件（官方：下载账单-4013080597——GET download_url，签名头随附；
  /// 返回原始字节，GZIP 解压 / 解密归消费方）。
  pub async fn download_bill(&self, download_url: &str) -> Result<Vec<u8>, WxpayError> {
    self.download_bytes(download_url).await
  }
}
