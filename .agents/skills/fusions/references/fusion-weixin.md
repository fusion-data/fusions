# fusion-weixin

微信登录编排 crate：多凭据面 + 锚定策略 + xpay 虚拟支付 / 消息推送 /
werun 步数解密 / wxpay 微信支付 APIv3（服务商模式）原语。

> Open this file when working on WeChat login (App / Web / MiniProgram)、
> xpay 支付签名 / 对账、微信推送回调验签解析、werun 步数解密、或
> wxpay 微信支付 APIv3 协议面（签名 / 验签 / 加解密 / 账单 / typed API）。

## Import Boundary

聚合面经 `fusions` 的 `weixin` feature（`full` 组合已含）：
`fusions::weixin::*`；或直接依赖 `fusion_weixin`。`WeixinError` 在聚合
`fusions::error` 有 `From` 转换（`weixin` feature gate）：
`Invalid` → `unauthorized` 401 · `Unavailable` → `unavailable` 503（瞬态）·
`MissingUnionid` → `server_error`。

分层（owner 技术要求）：**认证原语**（HTTP 换码 + errcode 映射）在
`fusion-security::wechat`（feature `with-wechat`，见
[fusion-security reference](fusion-security.md)）；本 crate 只做**多凭据面
编排 + 锚定策略**，不含业务语义。

## 三凭据面与锚定策略

| 凭据面 | 换码入口 | 产出 | 锚定 |
| ------ | -------- | ---- | ---- |
| App（移动应用，RN-iOS / OHOS SDK 流） | `exchange(WeixinChannel::App, code)` | `WeixinToken { unionid, openid }` | **unionid 强锚**：响应缺 unionid → `WeixinError::MissingUnionid` fail-closed，MUST NOT 回退 openid（应用未绑定开放平台是配置缺陷，不降级为弱锚定） |
| Web（网站应用，扫码 / 快速登录流） | `exchange(WeixinChannel::Web, code)` | 同上 | 同上 |
| MiniProgram（`wx.login` code） | `exchange_mp(js_code)` | `MpToken { openid, unionid: Option }` | **锚 openid**、unionid 可选随附——小程序可独立于开放平台存在，未绑定时 unionid 结构性缺失是合法常态，不是 `MissingUnionid` 故障 |

```rust
use fusions::weixin::{WeixinLoginClient, WeixinCredentials};

// 双面（既有形态，签名不变）；三面用 new_with_mp；仅小程序用 mp_only
let client = WeixinLoginClient::new_with_mp(
    WeixinCredentials::new(app_appid, app_secret),
    WeixinCredentials::new(web_appid, web_secret),
    Some(WeixinCredentials::new(mp_appid, mp_secret)),  // None = mp 面未启用
    "",                       // endpoint_base 空 = 官方端点
    Duration::from_secs(10),  // reqwest 请求级 + tokio future 级双层超时
);

let token = client.exchange(WeixinChannel::Web, &code).await?;   // unionid 锚定
let mp = client.exchange_mp(&js_code).await?;                    // openid 锚定
```

- **入口自检**：`exchange` / `exchange_mp` 对未配置通道直接 `Unavailable`——
  防空凭据出站被微信 40013 误映射成 `Invalid`（凭据错误与通道未启用是两类故障）。
- `WeixinCredentials` 携密纪律：手写脱敏 `Debug`（secret 恒 `<REDACTED>`，appid
  是前端可见公开标识保留）；全空（未启用）或全配（可用）才合法，**半配由消费方
  启动期断言拒**（`is_configured` / `is_configured_mp` 分面判定）。

## session_key 纪律（隐私红线）

jscode2session 的 `session_key` 在 `fusion-security::wechat` 原语层**解析即弃**
——`MpSession` / 日志 / 错误面均不出现该字段。两个显式例外（透出均须隐私评审）：
`exchange_mp_with_session_key` → `MpSigningSession { openid, session_key }`
（xpay 双签名消费面）与 `werun::decrypt_werun_snapshot`（步数快照解密，见下）：

- `SessionKey` 是 `Zeroize + ZeroizeOnDrop` 新类型，`Debug` 恒
  `SessionKey(<REDACTED>)`；物理保证 = Drop 清零宿主内存。
- `expose_for_signing()` 返回**借用**——签名处即用即弃；经它复制出的副本不在
  清零纪律内，须调用方自持约束（本 crate 消费路径均为瞬时生命周期入参）。
- MUST NOT 落库 / 落日志。

## werun 步数解密原语（`werun` 模块，g048）

`wx.getWeRunData` 出参解密 → 目标业务日期的**步数展示快照**：

```rust
use fusions::weixin::werun::{decrypt_werun_snapshot, WeRunSnapshot};

let snap: WeRunSnapshot = decrypt_werun_snapshot(
    &session_key,          // &SessionKey（jscode2session 携密原语产出，即用即弃）
    encrypted_data, iv,    // wx.getWeRunData 出参（base64）
    &mp_appid,             // 水印校验锚（跨应用数据 → WeRunError::Watermark）
    "2026-11-21",          // 目标业务日期（Asia/Shanghai 折算由调用方承载）
)?;
snap.step_count;           // 当日步数（i32）
snap.step_date;            // 快照日期（yyyy-MM-dd）
```

- **解密即弃纪律**：session_key / 明文 JSON / stepInfoList 全量 / 水印仅函数
  栈内瞬态存在——不落库 / 不入日志 / 不入错误面（错误只含类别，不携解密片段）；
  产出仅两条展示值。
- **步数 MUST NOT 参与完赛判定与排行榜排序**（消费方约束——仅展示快照）。
- 形态：AES-128-CBC（key = session_key base64 解码 16 字节）+ PKCS#7，与
  `push::decrypt_aes_message` 同线。
- `WeRunError` 三变体：`Malformed`（密文 / IV 解析）/ `Watermark`(跨应用) /
  `NoEntry`（目标日期无快照条目）。
- 组合原语 `WeixinLoginClient::decrypt_werun_steps(code, encrypted_data, iv,
  today)`：code → 携密会话 → 解密 → 快照一气呵成（appid 不外泄、水印校验
  crate 内闭合）；分步控制时才用上面的 `decrypt_werun_snapshot`。

## xpay 虚拟支付原语（`xpay` 模块）

双签名体系（`app_key` 签 API 侧、`session_key` 签用户态）+ 对账面：

```rust
use fusions::weixin::xpay::*;

// 签名件（纯函数）
build_sign_data(&SignDataParams {
    offer_id, env, product_id, goods_price_cents,
    out_trade_no, buy_quantity, attach,   // attach 必填，发货时原样透传
});                                       // → 键名字典序 JSON 串
pay_sig_for_client(&app_key, &sign_data);            // 客户端拉起支付的 pay_sig
pay_sig_for_api(&app_key, uri, post_body);           // 服务端 API 调用签名
signature_with_session_key(&session_key, &sign_data); // 用户态签名（xpay 要求双签）

// stable_token（access_token 换取与缓存）
let tokens = StableTokenManager::new(endpoint_base, appid, secret, timeout);
let token = tokens.token().await?;
// 微信侧判令牌非法（40001 / 40014 / 42001）后由消费方强制失效——
// 下一次 token() 必走 refresh（提前 300s 的余量不覆盖「已被作废」形态）
tokens.invalidate();

// 对账（openid + env 是必参）
let xpay = XpayClient::new(endpoint_base, app_key, timeout);
let order: Option<QueriedOrder> = xpay
    .query_order(&token, &openid, env, OrderRef::OutTradeNo(no)).await?;
let order = order.ok_or(...)?;
order.is_paid();      // status 2..=4（支付成功面）
order.is_refunded();  // status 5 | 8 或 order_type 8（苹果退款）
order.is_closed();    // status 6
```

## push 推送原语（`push` 模块）

微信服务器推送回调的验签 / 解密 / 解析 / 应答：

```rust
use fusions::weixin::push::*;

verify_sha1_signature(&token, timestamp, nonce, &signature);            // GET 校验
verify_sha1_msg_signature(&token, timestamp, nonce, &encrypt, &msg_sig); // 消息体签名
let plaintext = decrypt_aes_message(&encoding_aes_key, &ciphertext_b64, &expected_appid)?;

let format = sniff_format(content_type, &body);   // Xml | Json
let event: XpayEvent = parse_event(format, &body)?; // XML 亦支持（Other 留痕面）
let reply = success_reply(format);                // "success" / {"errcode":0}
```

`XpayEvent` 三变体：`GoodsDeliverNotify`（发货）、`RefundNotify`（退款，Apple
IAP 退款亦推）、`Other { event, fields }`（投诉等人工面——XML 格式下顶层字段
平铺进 `fields`、CDATA 剥除，未分类事件不丢留痕）。

`decrypt_aes_message` 的 EncodingAESKey 解码走**宽松尾位口径**：43 位 key 尾
字符低 2 位是 trailing bits，MP 后台「随机生成」值约 3/4 概率非全零——严格
STANDARD base64 会拒绝、微信官方 SDK（Python/PHP/Node）按掩码接受；本 crate
对 key 解码允许 trailing bits（pad 仍要求规范），密文本体仍是标准 base64。

## wxpay 原语（微信支付 APIv3 · 服务商模式，`wxpay` 模块）

业务无关协议层（官方口径锚定见模块 doc）；**业务编排在消费方应用 crate**
（操作单族 / 状态映射 / 灰度闸均不在本层）。跨渠道拆分（`fusion-wxpay` /
`fusion-pay-core` / `fusion-pay` 三 crate）= 框架规格 `docs/designs/pay.md`
（trait 面已建未冻结；拆分未落库前消费方仍经本模块）。

### 密钥三件（全部手写脱敏 Debug）

| 类型 | 构造 | 用途 |
| ---- | ---- | ---- |
| `MerchantPrivateKey` | `from_pkcs8_pem` | 商户 API 证书私钥：请求签名 + 账单 `encrypt_key` 解密 |
| `WechatpayVerifierKey` | `from_public_key_pem(pem, pub_key_id)` ∥ `from_platform_cert_pem(pem)` | 应答 / 回调验签-加密钥；公钥模式 serial 固定 `PUB_KEY_ID_数字串` 格式，否则按平台证书验签 |
| `ApiV3Key` | `from_str_key`（32 字节） | 回调 AES-256-GCM 解密 |

### 客户端

```rust
use fusions::weixin::wxpay::*;

let config = WxpayConfig::new(
    sp_mchid, cert_serial_no,
    MerchantPrivateKey::from_pkcs8_pem(&pem)?,
    WechatpayVerifierKey::from_public_key_pem(&pub_pem, pub_key_id)?,
    ApiV3Key::from_str_key(&v3_key)?,
);   // 端点 / 超时缺省：主 api.mch / 备 api2.mch / 探测 60s / 超时 10s
let client = WxpayClient::new(config)?;
let sf: SensitiveField = client.encrypt_sensitive(plaintext)?; // OAEP 密文 + serial
```

- **应答验签三分类**：`Authenticated`（头族齐备且验签过——可解析）/
  `Anonymous`（无头族——按状态码分流：账单下载官方明示无验签头族〔完整性走
  SHA1 摘要〕、204 无应答体无验签对象）/ `Untrusted`（错签 / 篡改 / 未知序列
  号——fail-closed 不解析，消费方 403）。
- **主备域名切换**（跨城冗灾）：仅连接 / 读写超时等**未知结果类**传输失败
  同参同号换 `api2.mch.weixin.qq.com` 重试一次；HTTP 应答（含 4xx 业务拒绝）
  = 已知结果**不跨域**；驻备域按 `backup_probe_interval` 回探主域、成功回切。
- 官方 `WECHATPAY/SIGNTEST/` 签名探测流量天然被验签 fail-closed 拒掉。
- 日志仅打状态码 / 类别 / Request-ID / 路径，MUST NOT 打请求 / 响应体。

### 协议原语（不经 client 也可单用）

- `sign`：`build_request_message`（`METHOD\nURL(去域名)\n时间戳\n随机串\n体\n`）
  / `build_authorization`（`WECHATPAY2-SHA256-RSA2048` 头）/ `miniapp_pay_sign`
  （小程序调起支付二次签名）；官方算例向量已收录。
- `verify::verify_callback_signature`：回调验签（`timestamp\nnonce\nbody\n`，
  按 `Wechatpay-Serial` 选钥；消息串构造单点 `sign::build_callback_message`）。
- `xpay::hmac_sha256_hex`：公开 HMAC-SHA256 hex 助手（xpay 签名族同源，可复用）。
- `crypt`：`decrypt_callback_resource`（AES-256-GCM，nonce 为 12 字节明文串非
  Base64）/ `encrypt_sensitive_field` / `decrypt_oaep`——**OAEP = SHA-1 +
  MGF1-SHA-1（官方 Java SDK 口径，MUST NOT 换 SHA-256）**，明文 ≤ 214 字节。
- `bill`：`decrypt_bill_key`（商户私钥 OAEP 解 encrypt_key）+ `decrypt_bill_bytes`
  （`AEAD_AES_256_GCM` ∥ `SM4_GCM` 两算法）+ `sha1_hex` / `verify_sha1` 摘要校验。

### typed API 面（`WxpayClient` 方法，partner 服务商路径族）

partner JSAPI 下单 / 按单号·事务号查单 / 关单；退款 `create_refund` /
`query_refund` / `apply_abnormal_refund`（异常退款通道）；进件
`submit_applyment` / 按 id·business_code 查申请单（八态视图）；媒体上传
`upload_media`（multipart，签名串 body 计空串）；分账接收方添加 / 删除、
请求分账 / 查分账 / 解冻剩余 / 查剩余待分 / 回退 / 查回退 / 最大分账比例；
账单 `get_tradebill` / `get_sub_fundflow_bill`（多文件形态）+ `download_bill`
（二进制下载）。下单 payer = `PayerOpenid`（sp_appid 下 openid ∥ sub_appid 下
openid 二选一，0130c1f 复核口径）；`sp_appid` 必填。

### 错误分类

`WxpayError` 四变体（消费方映射口径同 `WeixinError`）：`Invalid { code, message }`
（4xx → unauthorized 语义）/ `Unavailable`（网络 / 超时 / 5xx / 429 → 503 可
重试面）/ `Signature`（fail-closed，不细分原因防侧信道 → 403）/ `Malformed`
（PEM / DER / JSON / 长度约束）。错误消息不携密文 / 密钥片段。

## Code locations

- `crates/fusion-weixin/src/lib.rs` — `WeixinLoginClient` / 凭据面 / `SessionKey` / `MpSigningSession`
- `crates/fusion-weixin/src/xpay.rs` — 签名件 / `StableTokenManager`（含 `invalidate`）/ `XpayClient::query_order`
- `crates/fusion-weixin/src/push.rs` — 验签 / AES 解密（EncodingAESKey 宽松尾位）/ `XpayEvent` 解析 / 应答
- `crates/fusion-weixin/src/werun.rs` — `decrypt_werun_snapshot` / `WeRunSnapshot` / `WeRunError`
- `crates/fusion-weixin/src/wxpay/` — `mod`（re-export）/ `client`（`WxpayClient` / 主备切换）/ `apis`（typed 端点）/ `sign` / `verify` / `crypt` / `bill` / `keys` / `error`
- 认证原语在 `crates/fusion-security/src/wechat.rs`（`WechatAuthClient`）
- 聚合 `From`：`repos/fusions/crates/fusions/src/error.rs`（`weixin` feature）
