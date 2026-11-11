# fusion-pay 语义真相源（渠道维度框架规格）

> `fusion-wxpay` / `fusion-pay-core` / `fusion-pay` 三 crate 的框架级语义：微信支付
> APIv3 协议原语、跨渠道统一抽象面（trait + 统一模型）、wxpay adapter 与 feature
> 聚合门面。业务侧的一切——订单 / 快照 / 操作单 / 回调路由 / 选路 / 凭据池 /
> 白名单——归消费仓（baoming b059 / 支付平台提案 §5 服务商维度），本稿零承载。
> 裁决与迁移记录 = baoming 仓执行计划 `docs/exec-plans/active/b102-fusion-pay-split.md`
>（跨仓引用取稳定路径锚点，不随行号；提案 §6 渠道维度 D6–D13 落地）；借鉴映射
> 与渠道实证 = 提案 §6.3/§6.6。
>
> **状态：trait 面与统一模型「已建、未冻结」**（D8 裁决——冻结前置 = 第二渠道
> 协议实证；津彩正式规格 ∥ 支付宝官方取证任一到位并完成对拍前，MUST NOT 宣称
> 稳定契约，变更窗口敞开）。签名级规格（§3）= M2 实现对拍锚，语义先行、
> 实现微调随批登记本稿。

## 1. 三 crate 拓扑与依赖方向契约（E10 红线）

| crate | 职责 | 依赖 |
| --- | --- | --- |
| `fusion-wxpay` | 微信支付 APIv3 服务商模式协议原语（自 `fusion-weixin::wxpay` `git mv` 整体迁出，测试零重写） | 零 `fusion-*`（与 fusion-storage 同形态）；rsa / aes-gcm / sha2 等密码学块 |
| `fusion-pay-core` | 统一抽象 trait 面 + 统一模型（`ChannelOutcome` / `PayError` / 回调信封 / 调起载荷） | 零渠道依赖、零 `fusion-*`（`cargo tree` 自证） |
| `fusion-pay` | wxpay adapter（官方状态映射 + 回调信封包装）+ feature 聚合门面 | 单向依赖 `fusion-wxpay` ∥ `fusion-pay-core`；后两者互不知晓、不知 `fusion-pay` 存在 |

- **依赖方向契约**：`fusion-pay → fusion-wxpay ∥ fusion-pay-core` 是唯一聚合方向；
  fusions MUST NOT 反向依赖消费方任何 crate。消费方仓渠道 crate（D13：津彩 =
  baoming `crates/` 独立 crate，建议名 `jincai-pay`）feature-gate 依赖
  `fusion-pay-core` 实现 trait——依赖方向 baoming → fusions 单向。
- **业务无关红线**（framework-conventions §7 同源）：库层 MUST NOT 含租户表 /
  选路 / 凭据池 / 白名单 / 佣金语义。多租户的库层承载 = 三项能力原语：
  ① 凭据按配置实例化（`WxpayConfig` per-provider 构造、无全局单例）；
  ② 逐请求子商户身份（partner 路径族 sub_mchid / sub_appid 参数位 + `PayerOpenid`；
  津彩形态 = 每商户独立完整凭证，无子商户位——身份输入允许缺席）；
  ③ 回调信封携带渠道侧身份字段（微信 = 解密体内商户四号；津彩 = 信封无身份、
  密钥按订单反查——验签解密一律以宿主选定凭据为前置输入，兼容宿主回调分流）。
- `fusion-pay` 侧 MUST NOT 预建 `jincai` / `alipay` / `unionpay` feature（空
  feature 禁建——D13 / owner 指令；feature 随其 crate 创建而加）。
- D7：openid 获取不建依赖（jscode2session 在登录域 `fusion-weixin`）；`fusion-wxpay`
  只收 `PayerOpenid` 参数。解除条件 = 微信生态出现真实跨 crate 共享原语，以真实
  共享代码出现为准。
- **平台证书模式登记（E13 + 消费仓 R2 对表）**：证书获取 / 轮换编排（<12h 定期
  下载、`serial→key` 多钥、最新证书加密）**未交付**——库现状 = 静态配置单验签钥
  （公钥 ∥ 证书 PEM 二选一解析原语保留）；消费仓 baoming R2 裁决（2026-11-10）=
  仅公钥形态可配置（cert 配置显式拒起）。证书模式完整能力恢复 = 另批交付。

## 2. manifest / 版本线 / feature 面（D10–D12）

- 三 crate manifest：`version.workspace = true` / `[lints] workspace = true` /
  publish 不写（承继 workspace `publish = false`——standalone 家族，对齐
  fusion-storage / fusion-mail）；description 覆写。
- **依赖清单拆分纪律**：wxpay 专用 dep 自 `fusion-weixin` 现货清单一分为二，
  以拆分后 `cargo check` / `cargo tree` 实测收敛，MUST NOT 手抄清单臆断归属。
- 版本线：fusion-weixin 移除 wxpay = breaking → fusions workspace `0.3.x → 0.4.0`
  （0.x minor 升位）；`[workspace.dependencies]` 族内 path 行 req 同步 0.4.0 +
  `cargo update --workspace` 锁同步（req 不匹配 = provider 解析失败）。
- feature 面：`fusion-pay` 现仅 `wxpay`（`= dep:fusion-wxpay + dep:fusion-pay-core`）；
  **default = `["wxpay"]`**（单渠道期零配置消费——fusion-storage `fs` default 同
  判据；第二渠道 feature 加入时是否移出 default 随其立项定档）。不入 fusions
  聚合 feature 矩阵（standalone）；`WxpayError` 聚合 From 不建（错误映射在消费
  方应用边界）。

## 3. 统一抽象面（fusion-pay-core——签名级规格）

> 已建未冻结（D8）。方法语义与失败分支（§3.5）是冻结候选面；字段扩展窗口敞开，
> 收敛判据 = 第二渠道实证对拍。

### 3.0 借鉴映射表（提案 §6.3 全量收编——采纳面 ∥ 不搬的平台重量）

| 借鉴源（E6/E7/E12） | 采纳的库级形态 | 不搬的平台重量 |
| --- | --- | --- |
| hyperswitch Flow 标记类型 × `ConnectorIntegration` 组合 | 最小 trait 面按**方法**承载（§3.4——必选四方法 + 关单可选能力位），无泛型信封与注册 match | `RouterData` 信封 / 路由引擎 / MCA 商户树 / v1v2 双版本层 |
| hyperswitch 回调 body → PSync 三路收敛 | 统一回执枚举使回调与查询驱动**同一投影**（§3.1） | outgoing webhook 重试管道 / Kafka 事件面 |
| hyperswitch 验签算法插拔 | 回调信封抽象（§3.3——验签 + 解密 → 渠道中立事件） | mTLS / IP 白名单 / Redis 锁 / 未验签限流 |
| jeepay `ChannelRetMsg` 六态 | `ChannelOutcome` 六态 + `need_query`（§3.1） | — |
| jeepay 渠道参数三态类层次 | 凭据两层：服务商级凭据实例 + 逐请求子商户身份位（允许缺席，§3.6） | 配置管理端 / JSON Schema 动态表单 / 参数缓存广播失效 |
| jeepay CAS 条件更新幂等 | 宿主职责（消费仓认领加固冻结条款）——库仅以 Waiting / Unknown 区分支撑恢复协议 | 库内幂等状态机 |
| jeepay 订单表即商户上下文快照 | 宿主订单快照承载——库不持久化任何单据 | 操作单 / 补单 / 关单调度 |
| yansongda/pay ∥ sz-rust-pay-facade [D] | 库级聚合门面 + 按渠道 feature 启停（中国生态先例） | — |
| labrador [D] | 反面佐证 D8：feature 聚合无 trait 冻结纪律 = 渠道 API 无收敛堆砌 | — |
| KillBill PluginProperty [D] | 不采纳：渠道特有参数走 `fusion-wxpay` 原生 API 直连（类型安全），无 property bag 透传 | 插件动态加载 / 支付方式账户抽象 |
| OIP-Pay [D] | 佐证 §1 三能力原语：凭据按配置实例化 / 无全局单例 / 库不碰资金 | 网关内幂等状态机 / RLS 六边形壳 |

### 3.1 渠道回执 `ChannelOutcome`（六态 + need_query；jeepay `ChannelRetMsg` 同构 E7）

```rust
/// 渠道回执六态。回调与查询驱动同一投影——宿主订单状态机只消费本枚举，
/// 不消费渠道原始状态串（raw 留证 / 对账用）。
pub enum ChannelOutcome {
  /// 渠道确认成功终态（trade SUCCESS / refund SUCCESS）。
  ConfirmSuccess,
  /// 渠道确认失败终态（refund CLOSED / trade CLOSED·PAYERROR 族）——不可经
  /// 重试恢复；补救 = 渠道规则新单（宿主 retry_of 审计链）。
  ConfirmFail,
  /// 受理中、渠道侧可继续推进（NOTPAY / USERPAYING / PROCESSING）——回调或
  /// 再查询驱动，MUST NOT 当失败。
  Waiting,
  /// 超时 / 状态不明——恢复 = **按原单号查询**（换号重试禁止 = 宿主冻结条款
  /// b059 D4；walk 反面教训：结果不明直置 FAILED 无恢复）。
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
  /// 渠道单号（transaction_id / refund_id——宿主两阶段一致性锚）。
  pub channel_no: Option<Cow<'static, str>>,
  /// 渠道建议查询确认（受理应答未携终态 / ABNORMAL 类需查询 + 人工面）。
  pub need_query: bool,
}
```

### 3.2 金额与错误

```rust
// 金额 = i64 分、`*_cents` 后缀（消费仓既有惯例；hyperswitch MinorUnit(i64)
// 同构 E6；津彩两位小数字符串在 adapter 归一 E9）。库内不引入 Decimal。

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
/// 验签 + 解密后的渠道中立事件。前置输入 = 宿主选定凭据（两渠道信封均不
/// 携带密钥选择信息——微信解密前无商户号 E25；津彩按订单反查 E9）。
pub struct CallbackEnvelope<'a> {
  /// 渠道事件标识（微信 event_id）；**允许缺席**——津彩无原生事件 ID，
  /// 幂等锚由宿主以商户单号 + 状态派生承担（E9）。
  pub event_id: Option<Cow<'a, str>>,
  pub event_type: Option<Cow<'a, str>>,
  /// 渠道侧身份字段（微信 = 解密体内商户四号 + out_trade_no；津彩 = None，
  /// 宿主按订单反查）。身份五参 / 金额校验 = 宿主职责（消费仓冻结矩阵）。
  pub identity: Option<ChannelIdentity<'a>>,
  pub biz_no: Option<Cow<'a, str>>,
  pub amount_cents: Option<i64>,
  pub raw_status: Option<Cow<'a, str>>,
  /// 解密后原文——库不落库、不留档；宿主按其最小化白名单纪律消费。
  pub plaintext: Cow<'a, str>,
}

pub trait CallbackFace {
  /// 验签 + 解密一体：任一失败 = `PayError::Signature`（fail-closed，不部分
  /// 解析）。headers 以渠道中立结构传入（微信头族四键；津彩 MD5 参数形态）。
  fn verify_and_decrypt<'a>(&self, headers: &CallbackHeaders<'_>, body: &'a [u8])
    -> Result<CallbackEnvelope<'a>, PayError>;
  /// 成功 ACK 应答体（微信 = 2xx 空体 {"code":"SUCCESS"}；津彩 = {"code":"10000"}）。
  fn ack_success(&self) -> AckBody;
  /// 验签失败 ACK 应答体（fail-closed 语义下的失败 ACK 同为渠道约定——津彩
  /// 10001 触发上游重试；微信 = 4xx）。
  fn ack_rejected(&self) -> AckBody;
}
```

### 3.4 trait 面 `PaymentChannel`（必选四方法 + 可选关单能力位）

```rust
pub trait PaymentChannel {
  /// 渠道标识（日志 / 留痕；MUST NOT 参与宿主业务分派）。
  const CHANNEL: &'static str;

  /// 下单。非幂等语义位由渠道以商户单号承担（同号同参 = 返回原单；同号异参
  /// = 渠道报错）——库不重试（重试编排 = 宿主 D4 操作单协议）。
  async fn create_payment(&self, req: &CreatePayment<'_>) -> Result<PaymentCreated, PayError>;
  /// 查单（幂等可重试——恢复主链）。
  async fn query_payment(&self, merchant_no: &str) -> Result<ChannelReceipt, PayError>;
  /// 退款发起（非幂等语义位同 create——商户退款单号幂等）。
  async fn create_refund(&self, req: &CreateRefund<'_>) -> Result<ChannelReceipt, PayError>;
  /// 退款查询（幂等可重试）。
  async fn query_refund(&self, refund_no: &str) -> Result<ChannelReceipt, PayError>;

  /// 渠道侧关单 = **可选能力位**（津彩无渠道关单 E9）。`supports_close` false
  /// 时调用 close_payment 必返 `PayError::Invalid("close unsupported by channel")`。
  fn supports_close(&self) -> bool { false }
  async fn close_payment(&self, _merchant_no: &str) -> Result<ChannelReceipt, PayError> {
    Err(PayError::Invalid("close unsupported by channel".into()))
  }
}

/// 下单入参最小已知集（微信 jsapi / 津彩金彩下单公共面；字段扩展窗口敞开）。
pub struct CreatePayment<'a> {
  pub merchant_no: &'a str,        // 商户单号（微信 out_trade_no / 津彩 outTradeNo）
  pub amount_cents: i64,
  pub description: &'a str,
  pub notify_url: &'a str,         // 津彩无服务端回调——adapter 忽略位（幂等锚走查询）
  pub payer_openid: &'a str,
  pub time_expire: Option<DateTime<Utc>>,
}

/// 下单出参：收敛为**渠道中立小程序调起载荷**（两渠道终态同为 wx.requestPayment
/// 参数族——正式设计定档；微信 = prepay_id 二次签名组参，津彩 = 响应直取）。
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
| B7 | `supports_close()==false` 渠道调 close | `Err(PayError::Invalid("close unsupported…"))` | 走超时自然关（津彩形态） |
| B8 | 同号同参重复下单 | 返回原单（渠道幂等位）——库不拦截不重试 | 宿主操作单去重 |
| B9 | 回调信封无事件 ID（津彩） | `event_id: None`——不伪造 | 商户单号 + 状态派生幂等 |
| B10 | 密钥材料入 Debug / 日志路径 | 携密脱敏（framework-conventions §2） | — |

### 3.6 第二渠道差异维度（trait 冻结前 MUST 保持显式建模——E9/E14/E15）

| 维度 | 微信·服务商（b059 冻结） | 津彩·金彩网关（实证） | 抽象面承载 |
| --- | --- | --- | --- |
| 能力可选性 | 渠道关单 API / 退款回调 | 无关单 / 无退款回调（查询推进） | `supports_close` 能力位；refund 回调缺席 = 信封位允许缺席 |
| 幂等锚 | `event_id` | 无（outTradeNo + 状态派生） | `event_id: Option` |
| 密钥选择 | 解密前无商户号（E25） | 按订单反查 | 验签解密前置输入 = 宿主选定凭据 |
| 凭据拓扑 | sp 主号 + 逐请求子商户位 | 每商户独立完整凭证（无主号） | 凭据按配置实例化 + 身份位允许缺席 |
| ACK 构造 | `{"code":"SUCCESS"}` / 4xx | `10000` / `10001` | `ack_success` / `ack_rejected` |
| 方法幂等分级 | 查询族幂等 | 查单 / 退款查询幂等；下单 / 退款渠道侧单号幂等 | §3.4 语义位注释（宿主重试编排不进库） |
| 下单出参 | prepay_id + 二次组参 | 响应直含调起参数 | `MiniappInvokeParams` 中立载荷 |
| 防重放 | 时间戳 + nonce + 验签 | **无**（walk 实证） | 库不伪造时间戳位；宿主幂等锚为唯一防线 |

## 4. wxpay adapter（fusion-pay）

- **官方状态映射**（fixture 全覆盖对拍——消费仓 `contracts/fixtures/wxpay.ts`
  官方原文枚举族）：

| 微信官方态 | ChannelOutcome / 备注 |
| --- | --- |
| trade `SUCCESS` | ConfirmSuccess |
| trade `NOTPAY` / `USERPAYING` | Waiting（need_query：NOTPAY=true） |
| trade `REFUND` | Waiting（退款处理中——转入宿主退款 saga 域） |
| trade `CLOSED` / `REVOKED` / `PAYERROR` | ConfirmFail（raw 透传） |
| refund `SUCCESS` | ConfirmSuccess |
| refund `PROCESSING` | Waiting |
| refund `CLOSED` | ConfirmFail（补救 = 新 out_refund_no，宿主 retry_of） |
| refund `ABNORMAL` | Waiting（need_query=true，raw=ABNORMAL）——非死终态，宿主人工处置门（消费仓验收 9） |

- **回调信封包装**：`fusion-wxpay::{verify_callback_signature, decrypt_callback_resource}`
  包一层实现 `CallbackFace`；密钥选择输入外置（`WechatpayVerifierKey + ApiV3Key`
  由宿主传入）。
- **直连面并存（D9）**：单渠道期下单 / 退款维持宿主直连 `WxpayClient`（trait
  分派 = 无收益 indirection）；adapter 与门面先行建立 + L1 契约测试覆盖，生产
  分派切换 = 第二渠道实现就位时（提案 §6.5 表）。
- **测试形态**：mock http 沿手写 `TcpListener` 家族判例（b059 M0
  fusion-weixin 测试形态随迁）；官方向量表驱动（签名 / 验签回环）。

## 5. 「统一类型 → 现有调用点」矩阵（2026-11-10 复核轮增——M3 消费面口径）

> 每个统一类型登记其**现有生产调用点**；无则显式挂起——MUST NOT 为证明门面
> 存在而新增转换桩 / dead-code 消费点（YAGNI，design-philosophy §14 同源；
> 消费仓 `support/wxpay.rs` `Outbound` 字段 `allow(dead_code)` = 接线前真实现状）。

| 统一类型 | 现有生产调用点（baoming） | 状态 |
| --- | --- | --- |
| `CallbackEnvelope` / `CallbackFace` | `modules/wxpay_callback`（`verify_callback_signature` + `decrypt_callback_resource` + `CallbackResource` 三件——b102 M3 切换面） | **M3 接线** |
| `ChannelOutcome` / `ChannelReceipt` | 无 | 挂起——b059 M2 真实下单 / 退款接线时消费（adapter 内 L1 测试消费在库侧） |
| `MiniappInvokeParams` | 无（PayOrder 参数组 = 消费仓 proto 冻结五参组） | 挂起——b059 M2 出参接线（adapter 组参） |
| `PayError` | 无（应用边界错误映射在消费仓 errs） | 挂起——b059 M2 接线消费 |
| `*_cents` i64 分 | 全仓既有惯例（`amount_cents` 列族 / 回调抽取） | 形态已一致，无切换面 |
| `PaymentChannel` trait | 无第二实现；下单 / 退款直连（D9） | 建立 + 未冻结（D8 窗口） |

## 6. Acceptance → Oracle → Evidence（b102 验收映射）

| # | Acceptance | Verification Oracle | Evidence |
| --- | --- | --- | --- |
| A1 | 拆分零行为变更 | wxpay 族测试随迁零重写、计数与拆分前对拍不减（同一命令对） | `cargo test -p fusion-wxpay` 原始输出 + 退出码（落盘文件——Agent 自述不算 gate 证据） |
| A2 | 官方状态映射全覆盖 | trade 七态 / refund 四态 fixture 全型对拍（消费仓 fixtures 官方原文枚举族） | `cargo test -p fusion-pay` 输出 |
| A3 | adapter 契约 | mock http TcpListener 家族：B1–B10 失败分支逐一命中 | 同上 |
| A4 | 依赖方向 | `cargo tree -p fusion-pay-core` 零渠道 / 零 fusion-* dep；`fusion-wxpay` 同 | 命令输出 |
| A5 | 业务无关零泄漏 | 消费方标识符（baoming 等）全仓 grep 零命中（E10） | grep 输出 |
| A6 | 消费面零行为 | 消费仓 `cargo build --workspace` / clippy 0 警告 / `check:commit` / `check:push`（含 cargo deny）/ `test:api` 全绿（wxpay-m0 零漂移）；无新增 dead-code 消费桩 | 命令输出（消费仓 b102 台账） |
| A7 | 文档登记 | fusions skills 三新档 + SKILL/README 模块表；两仓链接检查 | 输出 / 核对记录 |

## 7. 现在不做清单（渠道维度 YAGNI 边界）

- 不做智能路由 / 重试编排 / 成本观测（hyperswitch 平台面）；
- 不做 vault / PCI / 支付方式 tokenization；
- 不做单据持久化 / sweeper / 重试调度（宿主冻结模型承载）；
- 不做进件 / 分账 / 回退 / 账单的统一抽象（§3.4 禁令）；
- 不做商户通知（outgoing webhook）抽象；
- 不预建空 crate / 空 feature（`jincai` / `alipay` / `unionpay`）；
- 不做证书模式轮换编排（§1 登记位——恢复另批）。
