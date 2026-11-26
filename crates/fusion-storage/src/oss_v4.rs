//! OSS V4 签名层（opendal 0.59 尚未将 reqsign V4 接入 OSS builder）。

use std::fmt;
use std::sync::Arc;
use std::time::Duration;

use http::header::AUTHORIZATION;
use http::{HeaderMap, HeaderValue, Request, Response};
use opendal::raw::{
  Layer, OpCompose, OpCopy, OpCreateDir, OpList, OpPresign, OpRead, OpRename, OpRestore, OpStat, OpWrite,
  PresignedRequest, RpCreateDir, RpPresign, RpRename, RpRestore, RpStat, Service, ServiceInfo, Servicer, oio,
};
use opendal::{
  Buffer, Capability, Error, ErrorKind, HttpBody, HttpTransport, HttpTransporter, OperationContext, Result,
};
use reqsign_aliyun_oss::{Credential, RequestSigner, SigningVersion};
use reqsign_core::{Context, SignRequest};

#[derive(Clone)]
pub(crate) struct OssV4Layer {
  signer: Arc<OssV4Signer>,
}

impl OssV4Layer {
  pub(crate) fn new(bucket: &str, region: &str, access_key_id: &str, access_key_secret: &str) -> Self {
    let credential = Credential {
      access_key_id: access_key_id.to_owned(),
      access_key_secret: access_key_secret.to_owned(),
      security_token: None,
      expires_in: None,
    };
    let request_signer = RequestSigner::new(bucket).with_region(region).with_signing_version(SigningVersion::V4);
    Self { signer: Arc::new(OssV4Signer { credential, request_signer, context: Context::new() }) }
  }
}

impl fmt::Debug for OssV4Layer {
  fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
    f.debug_struct("OssV4Layer").finish_non_exhaustive()
  }
}

impl Layer for OssV4Layer {
  fn apply_service(&self, srv: Servicer) -> Servicer {
    Arc::new(OssV4Service { inner: srv, signer: self.signer.clone() })
  }

  fn apply_context(&self, _srv: Servicer, inner: OperationContext) -> OperationContext {
    let transport = OssV4Transport { inner: inner.http_transport().clone(), signer: self.signer.clone() };
    inner.with_http_transport(HttpTransporter::new(transport))
  }
}

struct OssV4Signer {
  credential: Credential,
  request_signer: RequestSigner,
  context: Context,
}

impl OssV4Signer {
  async fn sign(&self, parts: &mut http::request::Parts, expires_in: Option<Duration>) -> Result<()> {
    self
      .request_signer
      .sign_request(&self.context, parts, Some(&self.credential), expires_in)
      .await
      .map_err(|e| {
        Error::new(ErrorKind::Unexpected, "OSS V4 request signing failed")
          .with_context("signing_version", "OSS4-HMAC-SHA256")
          .set_source(e)
      })?;
    if expires_in.is_none() {
      omit_empty_additional_headers(&mut parts.headers)?;
    }
    Ok(())
  }
}

// OSS rejects reqsign's empty AdditionalHeaders with x-oss-ec 0002-00000209.
fn omit_empty_additional_headers(headers: &mut HeaderMap) -> Result<()> {
  let Some(value) = headers.get_mut(AUTHORIZATION) else { return Ok(()) };
  let Ok(text) = value.to_str() else { return Ok(()) };
  if !text.starts_with("OSS4-HMAC-SHA256 ") || !text.contains("AdditionalHeaders=, ") {
    return Ok(());
  }
  let mut normalized = HeaderValue::from_str(&text.replace("AdditionalHeaders=, ", ""))
    .map_err(|e| Error::new(ErrorKind::Unexpected, "failed to normalize OSS V4 Authorization header").set_source(e))?;
  normalized.set_sensitive(true);
  *value = normalized;
  Ok(())
}

struct OssV4Transport {
  inner: HttpTransporter,
  signer: Arc<OssV4Signer>,
}

impl HttpTransport for OssV4Transport {
  async fn fetch(&self, req: Request<Buffer>) -> Result<Response<HttpBody>> {
    let (mut parts, body) = req.into_parts();
    self.signer.sign(&mut parts, None).await?;
    self.inner.fetch(Request::from_parts(parts, body)).await
  }
}

struct OssV4Service {
  inner: Servicer,
  signer: Arc<OssV4Signer>,
}

impl fmt::Debug for OssV4Service {
  fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
    f.debug_struct("OssV4Service").field("inner", &self.inner).finish_non_exhaustive()
  }
}

impl Service for OssV4Service {
  type Reader = oio::Reader;
  type Writer = oio::Writer;
  type Lister = oio::Lister;
  type Deleter = oio::Deleter;
  type Copier = oio::Copier;
  type Composer = oio::Composer;

  fn info(&self) -> ServiceInfo {
    self.inner.info()
  }

  fn capability(&self) -> Capability {
    self.inner.capability()
  }

  async fn create_dir(&self, ctx: &OperationContext, path: &str, args: OpCreateDir) -> Result<RpCreateDir> {
    self.inner.create_dir(ctx, path, args).await
  }

  async fn stat(&self, ctx: &OperationContext, path: &str, args: OpStat) -> Result<RpStat> {
    self.inner.stat(ctx, path, args).await
  }

  fn read(&self, ctx: &OperationContext, path: &str, args: OpRead) -> Result<Self::Reader> {
    self.inner.read(ctx, path, args)
  }

  fn write(&self, ctx: &OperationContext, path: &str, args: OpWrite) -> Result<Self::Writer> {
    self.inner.write(ctx, path, args)
  }

  fn delete(&self, ctx: &OperationContext) -> Result<Self::Deleter> {
    self.inner.delete(ctx)
  }

  fn list(&self, ctx: &OperationContext, path: &str, args: OpList) -> Result<Self::Lister> {
    self.inner.list(ctx, path, args)
  }

  fn copy(&self, ctx: &OperationContext, from: &str, to: &str, args: OpCopy) -> Result<Self::Copier> {
    self.inner.copy(ctx, from, to, args)
  }

  fn compose(&self, ctx: &OperationContext, to: &str, args: OpCompose) -> Result<Self::Composer> {
    self.inner.compose(ctx, to, args)
  }

  async fn rename(&self, ctx: &OperationContext, from: &str, to: &str, args: OpRename) -> Result<RpRename> {
    self.inner.rename(ctx, from, to, args).await
  }

  async fn restore(&self, ctx: &OperationContext, path: &str, args: OpRestore) -> Result<RpRestore> {
    self.inner.restore(ctx, path, args).await
  }

  async fn presign(&self, ctx: &OperationContext, path: &str, args: OpPresign) -> Result<RpPresign> {
    let expires_in = args.expire();
    let req = self.inner.presign(ctx, path, args).await?.into_presigned_request();
    let req: Request<()> = req.into();
    let (mut parts, _) = req.into_parts();
    self.signer.sign(&mut parts, Some(expires_in)).await?;
    Ok(RpPresign::new(PresignedRequest::new(parts.method, parts.uri, parts.headers)))
  }
}

pub(crate) fn region_from_endpoint(endpoint: &str) -> Option<&str> {
  let without_scheme = endpoint.split_once("://").map_or(endpoint, |(_, rest)| rest);
  let host = without_scheme.split('/').next()?.split('@').next_back()?;
  let first_label = host.split('.').next()?.split(':').next()?;
  let region = first_label.strip_prefix("oss-")?;
  let region = region.strip_suffix("-internal").unwrap_or(region);
  (!region.is_empty()).then_some(region)
}

#[cfg(test)]
mod tests {
  use std::sync::Mutex;

  use opendal::Operator;

  use super::*;
  use crate::StorageConfig;

  #[test]
  fn region_from_standard_and_internal_endpoints() {
    assert_eq!(region_from_endpoint("https://oss-cn-hangzhou.aliyuncs.com"), Some("cn-hangzhou"));
    assert_eq!(region_from_endpoint("oss-cn-beijing-internal.aliyuncs.com"), Some("cn-beijing"));
    assert_eq!(region_from_endpoint("https://cdn.example.com"), None);
  }

  #[tokio::test]
  async fn presigned_url_uses_oss_v4() {
    let op = test_operator();
    let req = op.presign_read_with("test.txt", Duration::from_secs(60)).await.expect("V4 presign");
    let query = req.uri().query().expect("signed query");
    assert!(query.contains("x-oss-signature-version=OSS4-HMAC-SHA256"), "query: {query}");
    assert!(query.contains("%2Fcn-hangzhou%2Foss%2Faliyun_v4_request"), "query: {query}");
    assert!(!query.contains("OSSAccessKeyId="), "V1 field must be absent: {query}");
  }

  #[tokio::test]
  async fn http_request_uses_oss_v4() {
    #[derive(Clone, Debug)]
    struct RecordingTransport {
      authorization: Arc<Mutex<Option<String>>>,
    }

    impl HttpTransport for RecordingTransport {
      async fn fetch(&self, req: Request<Buffer>) -> Result<Response<HttpBody>> {
        let authorization =
          req.headers().get(http::header::AUTHORIZATION).and_then(|v| v.to_str().ok()).map(str::to_owned);
        *self.authorization.lock().expect("authorization lock") = authorization;
        let body = HttpBody::new(futures::stream::empty::<Result<Buffer>>(), Some(0));
        Ok(Response::builder().status(204).body(body).expect("empty response"))
      }
    }

    let authorization = Arc::new(Mutex::new(None));
    let transport = RecordingTransport { authorization: authorization.clone() };
    let op = test_operator().with_context(OperationContext::new().with_http_transport(HttpTransporter::new(transport)));
    op.delete("test.txt").await.expect("signed delete");

    let authorization = authorization.lock().expect("authorization lock");
    let value = authorization.as_deref().expect("authorization header");
    assert!(value.starts_with("OSS4-HMAC-SHA256 "), "authorization: {value}");
    assert!(value.contains("/cn-hangzhou/oss/aliyun_v4_request"), "authorization: {value}");
    assert!(!value.contains("AdditionalHeaders=,"), "OSS rejects an empty AdditionalHeaders field: {value}");
    assert!(
      value.contains(", Signature="),
      "Signature must follow Credential when no additional headers exist: {value}"
    );
  }

  #[tokio::test]
  async fn http_read_uses_oss_v4() {
    #[derive(Clone, Debug)]
    struct ReadTransport {
      authorization: Arc<Mutex<Option<String>>>,
    }

    impl HttpTransport for ReadTransport {
      async fn fetch(&self, req: Request<Buffer>) -> Result<Response<HttpBody>> {
        let authorization =
          req.headers().get(http::header::AUTHORIZATION).and_then(|v| v.to_str().ok()).map(str::to_owned);
        *self.authorization.lock().expect("authorization lock") = authorization;
        let body = HttpBody::new(futures::stream::iter([Ok(Buffer::from("test"))]), Some(4));
        Ok(
          Response::builder()
            .status(200)
            .header(http::header::CONTENT_LENGTH, "4")
            .body(body)
            .expect("read response"),
        )
      }
    }

    let authorization = Arc::new(Mutex::new(None));
    let transport = ReadTransport { authorization: authorization.clone() };
    let op = test_operator().with_context(OperationContext::new().with_http_transport(HttpTransporter::new(transport)));
    let content = op.read("test.txt").await.expect("signed read");
    assert_eq!(content.to_vec(), b"test");

    let authorization = authorization.lock().expect("authorization lock");
    let value = authorization.as_deref().expect("authorization header");
    assert!(value.starts_with("OSS4-HMAC-SHA256 "), "authorization: {value}");
    assert!(!value.contains("AdditionalHeaders=,"), "OSS rejects an empty AdditionalHeaders field: {value}");
  }

  fn test_operator() -> Operator {
    let mut config = StorageConfig::new("oss");
    config.endpoint = Some("https://oss-cn-hangzhou.aliyuncs.com".to_owned());
    config.bucket = Some("test-bucket".to_owned());
    config.access_key = Some("ak".to_owned());
    config.secret_key = Some("sk".to_owned());
    crate::build_operator(&config).expect("OSS operator")
  }
}
