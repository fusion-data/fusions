# fusion-mail

邮件发送**机制层** crate：lettre 之上的 SMTP（rustls）/ 文件 / 录制 / 丢弃传输。
只收机制不收业务——文案与模板 i18n、场景方法、重试与告警策略、DKIM 密钥装配、
配置来源与装配分流**全部留在消费方**。

> Open this file when working on 邮件发送、SMTP 配置、或邮件相关的测试替身。

## Import Boundary

直接依赖 `fusion_mail`；或经聚合 `fusions` 的 `mail` feature（`full` 已含）->
`fusions::mail`。**`fusions::error` 无 `From<MailError> for DataError`**——
消费方在应用边界自行 map_err。

## Cargo features

| Feature    | 内容 |
| ---------- | ---- |
| default    | `file` + `tokio1`（Message 构造面 + 文件/丢弃传输 + 异步 trait；file 零外联依赖） |
| `smtp`     | SMTP 传输（lettre `smtp-transport` + `tokio1-rustls-tls` + `pool`——rustls 单 TLS 栈与 workspace sqlx 一致；pool 是 lettre default feature，workspace 模板 default-features=false 将其关闭，故在此显式补回：漏补 = 每次发送重建 TCP+TLS） |
| `file`     | 文件传输（MIME 全文落 `.eml`，本地走查 / 调试） |
| `dkim`     | DKIM 签名原语（lettre 内建；密钥装配与签名域归消费方） |
| `tokio1`   | 异步 trait 面（`AsyncMailSender` + 异步 SMTP 发送器） |

## 核心面

```rust
use fusions::mail::{
    MailSender, AsyncMailSender,                 // trait
    build_smtp_sender, build_async_smtp_sender,  // 工厂（cfg smtp 门控）
    SmtpSender, AsyncSmtpSender, FileSender, StubSender, RecordingSender,
    SmtpConfig, TlsMode, SentMessage, MailError, BoxedMailError,
};
use fusions::mail::{Message, Mailbox, message};  // lettre re-export
```

```rust
pub trait MailSender: Send + Sync {
    fn send(&self, message: &Message) -> Result<SentMessage, MailError>;
}

#[cfg(feature = "tokio1")]        // 异步版；Message 按值
pub trait AsyncMailSender: Send + Sync {
    async fn send(&self, message: Message) -> Result<SentMessage, MailError>;
}
```

> 工厂是 **cfg 门控**：feature 关闭时函数不存在（编译期 not found），不是运行期
> 报错——装配面按 feature 分流。

### Sender 实现

| 实现 | 形态 | SentMessage |
| ---- | ---- | ----------- |
| `SmtpSender::new(&SmtpConfig)` | 同步 SMTP（构造一次发送多次，lettre pool 复用；async 上下文高频面须 `spawn_blocking` 或改异步版） | SMTP 2xx 应答 |
| `AsyncSmtpSender::new(&SmtpConfig)` | 异步 SMTP（cfg smtp+tokio1） | 同上 |
| `FileSender::new(dir)?` | MIME 全文落 `<dir>/<id>.eml`（自动 `create_dir_all`） | `{code: 0, message: <文件 id>}` |
| `RecordingSender` | 测试替身：`sent() -> Vec<RecordedMessage>` / `clear()`（同步 + tokio1 双 impl） | `{250, "recorded"}` |
| `StubSender` | unit struct，丢弃恒成功（双 impl） | `{250, "dropped"}` |

`SentMessage { pub code: u16, pub message: String }`。
`RecordedMessage { from, to, subject, raw }`——envelope + Subject 头 + MIME 全文，
测试断言面。

### SmtpConfig / TlsMode

```rust
pub struct SmtpConfig {
    pub host: String, pub port: u16, pub tls: TlsMode,
    pub username: String, pub password: String, pub from: Mailbox,
}
pub enum TlsMode { Plain, /*#[default]*/ StartTls, Wrapper }
```

- 手写 `Debug`：password 恒 `<REDACTED>`（`tracing::debug!(?config)` 不泄密）。
- `TlsMode::common_port()` -> 25 / 587 / 465；`from_port()`：465 = Wrapper，
  其余 StartTls（25 明文须显式声明）。

## 错误

```rust
pub type BoxedMailError = Box<dyn std::error::Error + Send + Sync>;

pub enum MailError {
    Transient { message, #[source] source },  // 4xx / 网络——可重试
    Permanent { message, #[source] source },  // 5xx——重试无意义
    Transport { #[source] source },           // 未分级 / 信封构造失败
    Config(String),                           // 本地装配缺陷
}
// is_transient() / is_permanent() / transport(source)
// From<lettre smtp Error>（cfg smtp）按 lettre transient/permanent 自动分级，
// 源错误链保留
```

## Gotchas

- **MUST NOT 自带 lettre 依赖**：`Message` / `Mailbox` 经本 crate re-export 消费；
  下游另引一份版本偏斜的 lettre 会产出 `expected Message, found Message` 式编译
  误诊（与 fusion-ai 的 bytes/async-trait re-export 纪律同构）。
- `Message` 构造面直接用 lettre 的 builder API（`Message::builder().from(...)...`）。

## Code locations

- `crates/fusion-mail/src/lib.rs` — trait / 工厂 / `SentMessage` / lettre re-export
- `crates/fusion-mail/src/smtp.rs` — `SmtpSender` / `AsyncSmtpSender`
- `crates/fusion-mail/src/file.rs` — `FileSender`
- `crates/fusion-mail/src/stub.rs` — `StubSender` / `RecordingSender` / `RecordedMessage`
- `crates/fusion-mail/src/config.rs` — `SmtpConfig` / `TlsMode`（脱敏 Debug）
- `crates/fusion-mail/src/error.rs` — `MailError` / `BoxedMailError`
