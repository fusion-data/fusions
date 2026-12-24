# fusion-pay 渠道库设计候选

> 三个 crate、统一模型与 trait 均未实现。微信支付协议仍位于 `fusion-weixin::wxpay`。拆分须复证协议等价，公共接口须有第二渠道正式协议和可复现样本才能冻结。宿主负责订单、选钥、路由、重试与资金记录。

## 1. 三 crate 拓扑与依赖方向契约（E10 红线）

| crate | 职责 | 依赖 |
| --- | --- | --- |
| `fusion-wxpay` | 微信支付 APIv3 服务商模式协议原语（自 `fusion-weixin::wxpay` `git mv` 整体迁出，测试零重写） | 零 `fusion-*`（与 fusion-storage 同形态）；rsa / aes-gcm / sha2 等密码学块 |
| `fusion-pay-core` | 统一抽象 trait 面 + 统一模型（`ChannelOutcome` / `PayError` / 回调信封 / 调起载荷） | 零渠道依赖、零 `fusion-*`（`cargo tree` 自证） |
| `fusion-pay` | wxpay adapter（官方状态映射 + 回调信封包装）+ feature 聚合门面 | 单向依赖 `fusion-wxpay` ∥ `fusion-pay-core`；后两者互不知晓、不知 `fusion-pay` 存在 |

- **依赖方向契约**：`fusion-pay → fusion-wxpay ∥ fusion-pay-core` 是唯一聚合方向；
  fusions MUST NOT 反向依赖消费方。外部适配器可单向依赖 `fusion-pay-core`。
- **业务无关红线**（framework-conventions §7 同源）：库层 MUST NOT 含租户表 /
  选路 / 凭据池 / 白名单 / 佣金语义。多租户的库层承载 = 三项能力原语：
  ① 凭据按配置实例化（`WxpayConfig` per-provider 构造、无全局单例）；
  ② 逐请求传递经核实的商户及付款身份，微信按 partner 接口校验子商户和应用。
  ③ 回调验真前由宿主限定候选凭据，验真后交付可信身份字段。微信商户信息在解密体内。
- 不预建未实现渠道的 feature。
- D7：openid 获取不建依赖（jscode2session 在登录域 `fusion-weixin`）；`fusion-wxpay`
  只收 `PayerOpenid` 参数，支付库不依赖登录库。
- 微信支付公钥与平台证书是不同验签路径。现有静态单钥解析不包含证书下载、轮换及多钥调度。

## 2. manifest / 版本线 / feature 面（D10–D12）

- 三 crate manifest：`version.workspace = true` / `[lints] workspace = true` /
  publish 不写（承继 workspace `publish = false`——standalone 家族，对齐
  fusion-storage / fusion-mail）；description 覆写。
- **依赖清单拆分纪律**：wxpay 专用 dep 自 `fusion-weixin` 现货清单一分为二，
  以拆分后 `cargo check` / `cargo tree` 实测收敛，MUST NOT 手抄清单臆断归属。
- 版本线：fusion-weixin 移除 wxpay = breaking → fusions workspace `0.3.x → 0.4.0`
  （0.x minor 升位）；`[workspace.dependencies]` 族内 path 行 req 同步 0.4.0 +
  `cargo update --workspace` 锁同步（req 不匹配 = provider 解析失败）。
- feature 面：`fusion-pay` 拟仅支持 `wxpay`（`= dep:fusion-wxpay + dep:fusion-pay-core`）；
  **default = `["wxpay"]`**（单渠道期零配置消费——fusion-storage `fs` default 同
  判据；第二渠道 feature 加入时是否移出 default 随其立项定档）。不入 fusions
  聚合 feature 矩阵（standalone）；`WxpayError` 聚合 From 不建（错误映射在消费
  方应用边界）。

## 3. 统一抽象面（fusion-pay-core——签名级规格）

> 以下签名用于协议验证，未知能力须保留待证状态。

### 3.0 借鉴映射表（提案 §6.3 全量收编——采纳面 ∥ 不搬的平台重量）

| 借鉴源（E6/E7/E12） | 采纳的库级形态 | 不搬的平台重量 |
| --- | --- | --- |
| hyperswitch Flow 标记类型 × `ConnectorIntegration` 组合 | 最小 trait 面按**方法**承载（§3.4——必选四方法 + 关单可选能力位），无泛型信封与注册 match | `RouterData` 信封 / 路由引擎 / MCA 商户树 / v1v2 双版本层 |
| hyperswitch 回调 body → PSync 三路收敛 | 统一回执枚举使回调与查询驱动**同一投影**（§3.1） | outgoing webhook 重试管道 / Kafka 事件面 |
| hyperswitch 验签算法插拔 | 回调信封抽象（§3.3——验签 + 解密 → 渠道中立事件） | mTLS / IP 白名单 / Redis 锁 / 未验签限流 |
| jeepay `ChannelRetMsg` 六态 | `ChannelOutcome` 七态 + `need_query`（§3.1） | — |
| jeepay 渠道参数三态类层次 | 凭据两层：服务商级凭据实例 + 逐请求子商户身份位（允许缺席，§3.6） | 配置管理端 / JSON Schema 动态表单 / 参数缓存广播失效 |
| jeepay CAS 条件更新幂等 | 宿主按支付单与退款单分别处理重放和终态，库提供明确的状态映射 | 库内幂等状态机 |
| jeepay 订单表即商户上下文快照 | 宿主订单快照承载——库不持久化任何单据 | 操作单 / 补单 / 关单调度 |
| yansongda/pay ∥ sz-rust-pay-facade [D] | 库级聚合门面 + 按渠道 feature 启停（中国生态先例） | — |
| labrador [D] | 反面佐证 D8：feature 聚合无 trait 冻结纪律 = 渠道 API 无收敛堆砌 | — |
| KillBill PluginProperty [D] | 不采纳：渠道特有参数走 `fusion-wxpay` 原生 API 直连（类型安全），无 property bag 透传 | 插件动态加载 / 支付方式账户抽象 |
| OIP-Pay [D] | 佐证 §1 三能力原语：凭据按配置实例化 / 无全局单例 / 库不碰资金 | 网关内幂等状态机 / RLS 六边形壳 |

### 3.1 渠道回执 `ChannelOutcome`（七态与查询标志）

```rust
/// 渠道回执七态。回调与查询驱动同一投影——宿主订单状态机只消费本枚举，
/// 不消费渠道原始状态串（raw 留证 / 对账用）。
pub enum ChannelOutcome {
  /// 渠道确认成功终态（trade SUCCESS / refund SUCCESS）。
  ConfirmSuccess,
  /// 支付单转入退款，停止支付操作。退款进度和实际退回金额须另查退款单。
  RefundTransferred,
  /// 渠道确认失败终态（refund CLOSED / trade CLOSED·PAYERROR 族）——不可经
  /// 重试恢复；补救 = 渠道规则新单（宿主 retry_of 审计链）。
  ConfirmFail,
  /// 受理中、渠道侧可继续推进（NOTPAY / USERPAYING / PROCESSING）——回调或
  /// 再查询驱动，MUST NOT 当失败。
  Waiting,
  /// 超时或结果不明时按原单号查证。
  Unknown,
  /// 渠道业务错误（确定性拒绝：参数 / 权限 / 限额——重试无意义）。
  ApiError,
  /// 本方系统侧故障（序列化 / 配置——修复后可同参重试）。
  SysError,
}

pub struct ChannelReceipt {
  pub outcome: ChannelOutcome,
  /// 渠道原始状态串官方原文透传（留证 / 对账；MUST NOT 参与宿主状态判定）。
  pub raw_status: Option<Cow<'static, str>>,
  /// 渠道确认的支付完成时间，缺失时不得用受理或通知时间补值。
  pub channel_success_at: Option<DateTime<Utc>>,
  pub channel_accepted_at: Option<DateTime<Utc>>,
  /// 渠道单号（transaction_id / refund_id——宿主两阶段一致性锚）。
  pub channel_no: Option<Cow<'static, str>>,
  /// 渠道建议查询确认（受理应答未携终态 / ABNORMAL 类需查询 + 人工面）。
  pub need_query: bool,
}
```

### 3.2 金额与错误

```rust
// 金额 = i64 分、`*_cents` 后缀（消费仓既有惯例；hyperswitch MinorUnit(i64)
// 同构 E6，其他金额表示仅在精度、币种和舍入规则明确后转换）。库内不引入 Decimal。

pub enum PayError {
  /// 确定性本方错误：参数非法 / 能力不支持（含可选能力位误用）。
  Invalid(String),
  /// 瞬时不可用：网络 / 超时 / 渠道 5xx——恢复协议 = 按原单号查询（宿主侧）。
  Unavailable(String),
  /// 验签 / 解密失败——fail-closed 不解析报文（消费方 4xx）。
  Signature(String),
  /// 渠道应答形态非法（JSON 解析 / 字段缺位）——不可重试。
  Malformed(String),
  /// 渠道业务错误码透传（.ApiError 态的 Err 侧伴生；原文保留）。
  Channel { code: Cow<'static, str>, message: String },
}
```

沿 fusions crate 级 `Invalid · Unavailable` 两分类纪律扩展（E10）；日志 / Debug
MUST NOT 携密钥材料（framework-conventions §2 携密脱敏同源）。

### 3.3 回调信封抽象（渠道中立事件）

```rust
/// 宿主限定凭据范围。只交付验签、解密均成功的事件。
pub struct CallbackEnvelope<'a> {
  /// 仅透传渠道提供的事件标识，缺失时由宿主按已核实的规则去重。
  pub event_id: Option<Cow<'a, str>>,
  pub event_type: Option<Cow<'a, str>>,
  /// 身份与原交易、金额的核对由宿主完成。
  pub identity: Option<ChannelIdentity<'a>>,
  pub biz_no: Option<Cow<'a, str>>,
  pub amount_cents: Option<i64>,
  pub raw_status: Option<Cow<'a, str>>,
  /// 解密后原文——库不落库、不留档；宿主按其最小化白名单纪律消费。
  pub plaintext: Cow<'a, str>,
}

pub trait CallbackFace {
  /// 验签 + 解密一体：任一失败 = `PayError::Signature`（fail-closed，不部分
  /// 解析）。headers 以渠道中立结构传入。
  fn verify_and_decrypt<'a>(&self, headers: &CallbackHeaders<'_>, body: &'a [u8])
    -> Result<CallbackEnvelope<'a>, PayError>;
  /// 仅按已核实的通知契约构造成功应答。
  fn ack_success(&self) -> AckBody;
  /// 失败应答及重试语义须逐渠道验证。
  fn ack_rejected(&self) -> AckBody;
}
```

### 3.4 trait 面 `PaymentChannel`（必选四方法 + 可选关单能力位）

```rust
pub trait PaymentChannel {
  /// 渠道标识（日志 / 留痕；MUST NOT 参与宿主业务分派）。
  const CHANNEL: &'static str;

  /// 按已核实的渠道幂等契约提交，结果不明由宿主按原单号查证。
  async fn create_payment(&self, req: &CreatePayment<'_>) -> Result<PaymentCreated, PayError>;
  /// 查单（幂等可重试——恢复主链）。
  async fn query_payment(&self, merchant_no: &str) -> Result<ChannelReceipt, PayError>;
  /// 退款发起。仅在确认渠道幂等约束后允许按原退款单号重试。
  async fn create_refund(&self, req: &CreateRefund<'_>) -> Result<ChannelReceipt, PayError>;
  /// 退款查询（幂等可重试）。
  async fn query_refund(&self, refund_no: &str) -> Result<ChannelReceipt, PayError>;

  /// 未取证时返回 None，明确不支持时返回 Some(false)。只有 Some(true) 可发起关单。
  fn supports_close(&self) -> Option<bool> { None }
  async fn close_payment(&self, merchant_no: &str) -> Result<ChannelReceipt, PayError>;
}

/// 候选下单参数，适配器按渠道校验必填字段。
pub struct CreatePayment<'a> {
  pub merchant_no: &'a str,
  pub amount_cents: i64,
  pub description: &'a str,
  pub notify_url: &'a str,         // 通知能力未核实时不得静默忽略。
  pub payer_openid: &'a str,
  pub time_expire: Option<DateTime<Utc>>,
}

/// 微信小程序调起参数由 prepay_id 二次签名生成，其他渠道待证。
pub struct PaymentCreated {
  pub invoke: MiniappInvokeParams,  // timeStamp / nonceStr / package / signType / paySign
  pub channel_receipt: ChannelReceipt,
}
```

**微信特有能力（进件 / 分账 / 回退 / 账单 / 媒体上传）不入 trait**——
`fusion-wxpay` 原生 API 直连（类型安全，无 property bag 透传——KillBill
PluginProperty 形态落选）；跨渠道收敛性待第二渠道实证后再议（最低公分母抽象
禁令）。

### 3.5 失败分支 BDD（trait 语义冻结候选面）

| # | Given / When | Then（库行为） | 宿主承接 |
| --- | --- | --- | --- |
| B1 | 回调验签失败（错签 / 篡改 / 未知序列号） | `PayError::Signature`，不解析 body | 4xx + `ack_rejected` 约定 |
| B2 | 验签通过、解密失败（密钥配错） | `PayError::Signature`（fail-closed 不部分解析） | 4xx；运维定位密钥 |
| B3 | 下单 / 退款 transport 超时 / 连接失败 | `Err(PayError::Unavailable)`——**不虚构终态** | 按原单号查询恢复（换号禁止） |
| B4 | 渠道 5xx / 受理应答无终态 | `Ok(receipt{ outcome: Unknown, need_query: true })` | 查询驱动（主动调度） |
| B5 | 渠道 4xx 业务拒绝（参数 / 权限 / 限额） | `Err(PayError::Channel{code,message})`（原文透传） | 应用边界映射人话 |
| B6 | 应答 JSON 解析 / 必要字段缺位 | `Err(PayError::Malformed)`——不可重试 | 告警留痕 |
| B7 | 关单未知或不支持 | 拒绝调用，区分未核实与不支持 | 不推定关单，须有不可再付和最终未付证据 |
| B8 | 同号同参重复下单 | 按已证契约返回结果，未知不推定成功 | 宿主操作单去重，查明前不得另开支付 |
| B9 | 回调缺少可选事件标识 | `event_id: None` | 仅按已验证的渠道去重规则处理 |
| B10 | 密钥材料入 Debug / 日志路径 | 携密脱敏（framework-conventions §2） | — |
| B11 | 支付查询从 SUCCESS 转为 REFUND，随后重放成功通知 | 交易回执为 RefundTransferred，退款查询独立映射 | 禁止关单、重复认领或推定退款成功 |

### 3.6 第二渠道差异维度（trait 冻结前 MUST 保持显式建模——E9/E14/E15）

津彩生活的关单与强制失效、支付和退款通知、原生事件 ID、选钥与凭据层级、ACK 与重试、防重放、单号幂等、金额精度及调起载荷均未知。每项须有正式答复和可复现 POC 才能标注支持或不支持。未取证时禁止忽略 `notify_url`、固定 ACK、预设每商户独立凭据或以旧样例推断能力。

## 4. wxpay adapter（fusion-pay）

- **官方状态映射**（fixture 全覆盖对拍——消费仓 `contracts/fixtures/wxpay.ts`
  官方原文枚举族）：

| 微信官方态 | ChannelOutcome / 备注 |
| --- | --- |
| trade `SUCCESS` | ConfirmSuccess |
| trade `NOTPAY` / `USERPAYING` | Waiting（need_query：NOTPAY=true） |
| trade `REFUND` | RefundTransferred（支付终态，停止支付查询，按退款单查进度） |
| trade `CLOSED` / `REVOKED` / `PAYERROR` | ConfirmFail（raw 透传） |
| refund `SUCCESS` | ConfirmSuccess |
| refund `PROCESSING` | Waiting |
| refund `CLOSED` | ConfirmFail（补救 = 新 out_refund_no，宿主 retry_of） |
| refund `ABNORMAL` | Waiting（need_query=true，raw=ABNORMAL）——非死终态，宿主人工处置门（消费仓验收 9） |

- **回调信封包装**：`fusion-wxpay::{verify_callback_signature, decrypt_callback_resource}`
  包一层实现 `CallbackFace`；密钥选择输入外置（`WechatpayVerifierKey + ApiV3Key`
  由宿主传入）。
- [小程序支付开发指引 §4](https://pay.weixin.qq.com/doc/v3/partner/4012076732)区分支付单和退款单。支付成功后可转入退款，退款处理中只由退款单的 PROCESSING 表示。ABNORMAL 需单独跟踪异常。

## 5. 库与宿主交接

库交付签名、验签、解密、状态映射、错误与调起载荷样例。协议层逐次返回可用的 Request-ID、域名和耗时，未获响应时保留失败类别。宿主负责接入、授权、凭据轮换、回调持久化和业务幂等。库测试不证明宿主已切换或撤权。

## 6. Acceptance → Oracle → Evidence

| # | Acceptance | Verification Oracle | Evidence |
| --- | --- | --- | --- |
| A1 | 拆分零行为变更 | wxpay 族测试随迁零重写、计数与拆分前对拍不减（同一命令对） | `cargo test -p fusion-wxpay` 原始输出 + 退出码（落盘文件——Agent 自述不算 gate 证据） |
| A2 | 官方状态映射全覆盖 | trade 七态 / refund 四态 fixture 全型对拍（消费仓 fixtures 官方原文枚举族） | `cargo test -p fusion-pay` 输出 |
| A3 | adapter 契约 | mock http TcpListener 家族：B1–B11 失败分支逐一命中 | 同上 |
| A4 | 依赖方向 | `cargo tree -p fusion-pay-core` 零渠道 / 零 fusion-* dep；`fusion-wxpay` 同 | 命令输出 |
| A5 | 业务无关 | 按 framework-conventions §7 检查业务标识 | 检查输出 |
| A6 | 协议等价 | 原模块和独立库使用同组签名、回调、错误向量，核对结果与拒绝行为 | 两组测试输出与退出码 |
| A7 | 文档登记 | 框架模块表和接口样例可用 | 链接与示例检查输出 |

## 7. 现在不做清单（渠道维度 YAGNI 边界）

- 不做智能路由 / 重试编排 / 成本观测（hyperswitch 平台面）；
- 不做 vault / PCI / 支付方式 tokenization；
- 不做单据持久化 / sweeper / 重试调度（宿主冻结模型承载）；
- 不做进件 / 分账 / 回退 / 账单的统一抽象（§3.4 禁令）；
- 不做商户通知（outgoing webhook）抽象；
- 不预建空 crate / 空 feature（`jincai` / `alipay` / `unionpay`）；
- 不做证书模式轮换编排（§1 登记位——恢复另批）。
