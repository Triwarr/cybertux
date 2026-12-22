//! Cloud object storage (S3, Azure Blob, Google Cloud Storage, Backblaze B2), Cyberduck style:
//! the top level shows your buckets (Azure: containers) as folders, and the first path
//! segment selects the bucket. `/photos/2024/a.jpg` = bucket `photos`, object `2024/a.jpg`.
//!
//! Bucket listing / creation / deletion is done with signed HTTP calls here (OpenDAL works on
//! one bucket at a time); everything inside a bucket goes through a per-bucket OpenDAL Operator.

use crate::model::{norm_path, Bookmark, Protocol, RemoteEntry};
use crate::net::{lost, root_cause, untrusted_certificate, LoginRefused};
use anyhow::{anyhow, bail, Context, Result};
use opendal::layers::{RetryLayer, TimeoutLayer};
use opendal::Operator;
use quick_xml::events::Event as XmlEvent;
use reqsign_core::{Context as SignCtx, OsEnv, Signer};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::time::Duration;
use tokio::sync::Mutex;

const GCS_SCOPE: &str = "https://www.googleapis.com/auth/devstorage.read_write";
const AZURE_VERSION: &str = "2021-12-02";

enum Sig {
    None,
    Aws, // signer is built per region, see `aws_signer`
    Azure(Signer<reqsign_azure_storage::Credential>),
    Gcs(Signer<reqsign_google::Credential>),
}

#[derive(Clone)]
struct B2Auth {
    account_id: String,
    token: String,
    api_url: String,
    allowed_bucket: Option<String>,
}

pub struct CloudRemote {
    kind: Protocol,
    /// Service base URL without trailing slash, e.g. `https://s3.amazonaws.com`.
    base: String,
    user: String,
    secret: String,
    region: String,
    project: String,
    credential_path: String,
    anonymous: bool,
    http: reqwest::Client,
    sig: Sig,
    ops: Mutex<HashMap<String, Operator>>,
    b2: Mutex<Option<B2Auth>>,
    b2_ids: Mutex<HashMap<String, String>>,
}

/// Default server for each cloud protocol (shown in the Server field).
pub fn default_host(p: Protocol) -> &'static str {
    match p {
        Protocol::S3 => "s3.amazonaws.com",
        Protocol::AzureBlob => "",
        Protocol::Gcs => "storage.googleapis.com",
        Protocol::B2 => "api.backblazeb2.com",
        _ => "",
    }
}

/// Base URL of a cloud bookmark. A Server value that contains `://` is used as-is
/// (handy for MinIO or emulators, e.g. `http://127.0.0.1:9000`).
pub fn base_url(bm: &Bookmark) -> String {
    let host = bm.host.trim().trim_end_matches('/');
    if host.contains("://") {
        return host.to_string();
    }
    let host = if host.is_empty() {
        match bm.protocol {
            Protocol::AzureBlob => format!("{}.blob.core.windows.net", bm.username.trim()),
            p => default_host(p).to_string(),
        }
    } else {
        host.to_string()
    };
    if bm.port == 0 || bm.port == 443 {
        format!("https://{host}")
    } else if bm.port == 80 {
        format!("http://{host}")
    } else {
        format!("https://{host}:{}", bm.port)
    }
}

fn is_aws(base: &str) -> bool {
    base.ends_with(".amazonaws.com") || base.ends_with("//s3.amazonaws.com")
}

impl CloudRemote {
    pub fn id(&self) -> String {
        format!("{}|{}", self.base, self.user)
    }

    pub fn new(bm: &Bookmark, secret: Option<&str>) -> Result<CloudRemote> {
        let secret = secret.unwrap_or("").to_string();
        let user = bm.username.trim().to_string();
        let credential_path = if bm.protocol == Protocol::Gcs { crate::sftp::expand_tilde(&user) } else { String::new() };
        let anonymous = match bm.protocol {
            Protocol::Gcs => credential_path.is_empty() && secret.is_empty(),
            _ => user.is_empty(),
        };
        let sig = if anonymous {
            Sig::None
        } else {
            match bm.protocol {
                Protocol::S3 => Sig::Aws,
                Protocol::AzureBlob => Sig::Azure(Signer::new(
                    SignCtx::new(),
                    reqsign_azure_storage::StaticCredentialProvider::new_shared_key(&user, &secret),
                    reqsign_azure_storage::RequestSigner::new(),
                )),
                Protocol::Gcs => {
                    let ctx = SignCtx::new()
                        .with_file_read(reqsign_file_read_tokio::TokioFileRead)
                        .with_http_send(opendal::HttpTransporter::default())
                        .with_env(OsEnv);
                    let signer = reqsign_google::RequestSigner::new("storage").with_scope(GCS_SCOPE);
                    if !secret.is_empty() {
                        Sig::Gcs(Signer::new(ctx, reqsign_google::TokenCredentialProvider::new(secret.clone()), signer))
                    } else {
                        Sig::Gcs(Signer::new(
                            ctx,
                            reqsign_google::FileCredentialProvider::new(credential_path.clone()).with_scope(GCS_SCOPE),
                            signer,
                        ))
                    }
                }
                _ => Sig::None,
            }
        };
        let mut project = bm.project.trim().to_string();
        if project.is_empty() && !credential_path.is_empty() {
            if let Ok(s) = std::fs::read_to_string(&credential_path) {
                if let Ok(v) = serde_json::from_str::<Value>(&s) {
                    project = v["project_id"].as_str().unwrap_or_default().to_string();
                }
            }
        }
        let http = reqwest::Client::builder()
            .connect_timeout(Duration::from_secs(20))
            .timeout(Duration::from_secs(60))
            .user_agent(concat!("CyberTux/", env!("CARGO_PKG_VERSION")))
            .build()?;
        Ok(CloudRemote {
            kind: bm.protocol,
            base: base_url(bm),
            user,
            secret,
            region: bm.region.trim().to_string(),
            project,
            credential_path,
            anonymous,
            http,
            sig,
            ops: Mutex::new(HashMap::new()),
            b2: Mutex::new(None),
            b2_ids: Mutex::new(HashMap::new()),
        })
    }

    pub fn bucket_word(&self) -> &'static str {
        if self.kind == Protocol::AzureBlob { "container" } else { "bucket" }
    }

    /// `/bucket/a/b` → (`bucket`, `/a/b`). Errors at the top level.
    pub fn split(path: &str) -> Option<(String, String)> {
        let p = norm_path(path);
        let rest = p.trim_start_matches('/');
        if rest.is_empty() {
            return None;
        }
        Some(match rest.split_once('/') {
            Some((b, r)) => (b.to_string(), format!("/{r}")),
            None => (rest.to_string(), "/".to_string()),
        })
    }

    // ------------------------------------------------------------------ signed HTTP

    fn aws_signer(&self, region: &str) -> Signer<reqsign_aws_v4::Credential> {
        Signer::new(
            SignCtx::new(),
            reqsign_aws_v4::StaticCredentialProvider::new(&self.user, &self.secret),
            reqsign_aws_v4::RequestSigner::new("s3", region),
        )
    }

    async fn send(&self, method: http::Method, url: &str, headers: &[(&str, String)], body: Vec<u8>, region: &str) -> Result<reqwest::Response> {
        let mut b = http::Request::builder().method(method).uri(url);
        for (k, v) in headers {
            b = b.header(*k, v);
        }
        if self.kind == Protocol::AzureBlob {
            b = b.header("x-ms-version", AZURE_VERSION);
        }
        let req = b.body(body).map_err(|e| anyhow!("bad request: {e}"))?;
        let (mut parts, body) = req.into_parts();
        let signed = match &self.sig {
            Sig::None => Ok(()),
            Sig::Aws => self.aws_signer(region).sign(&mut parts, None).await,
            Sig::Azure(s) => s.sign(&mut parts, None).await,
            Sig::Gcs(s) => s.sign(&mut parts, None).await,
        };
        signed.map_err(|e| anyhow!("Could not sign the request: {e}"))?;
        let req = reqwest::Request::try_from(http::Request::from_parts(parts, body))?;
        self.http.execute(req).await.map_err(|e| self.out_of_reach(e))
    }

    fn out_of_reach(&self, e: reqwest::Error) -> anyhow::Error {
        if untrusted_certificate(&e) {
            return anyhow!("The TLS certificate of {} is not trusted ({})", self.base, root_cause(&e));
        }
        let why = if e.is_timeout() { "the connection timed out".to_string() } else { root_cause(&e) };
        lost(format!("Could not reach {}: {why}", self.base))
    }

    /// Is there a server at all? (Everything else is tried several times, which takes long.)
    pub async fn reach(&self) -> Result<()> {
        self.http.head(&self.base).send().await.map(|_| ()).map_err(|e| self.out_of_reach(e))
    }

    async fn check(&self, resp: reqwest::Response, what: &str) -> Result<String> {
        let st = resp.status();
        let body = resp.text().await;
        if st.is_success() {
            // Half an answer would look like a shorter list.
            return body.map_err(|e| lost(format!("{what}: the connection was lost ({e})")));
        }
        let body = body.unwrap_or_default();
        let code = xml_text(&body, "Code").or_else(|| {
            serde_json::from_str::<Value>(&body).ok().and_then(|v| v["code"].as_str().map(String::from).or(v["error"]["message"].as_str().map(String::from)))
        });
        let detail = code.clone().unwrap_or_else(|| st.to_string());
        Err(match (st.as_u16(), code.as_deref()) {
            (401, _) | (403, Some("InvalidAccessKeyId" | "SignatureDoesNotMatch" | "AuthenticationFailed" | "AuthorizationFailure" | "InvalidAuthenticationInfo" | "unauthorized" | "bad_auth_token")) => {
                LoginRefused(format!("Authentication failed: the server rejected your keys ({detail}).")).into()
            }
            (403, _) => anyhow!("{what}: access denied ({detail}). Your keys may not be allowed to do this."),
            (404, _) => anyhow!("{what}: not found ({detail})."),
            (409, Some("BucketAlreadyExists")) => anyhow!("{what}: that name is already taken by someone else. Bucket names are global; pick another."),
            (409, Some("BucketNotEmpty" | "ContainerBeingDeleted")) => anyhow!("{what}: the {} is not empty.", self.bucket_word()),
            (409, _) => anyhow!("{what}: conflict ({detail})."),
            _ => anyhow!("{what}: {detail}"),
        })
    }

    fn s3_region(&self) -> String {
        if self.region.is_empty() { "us-east-1".into() } else { self.region.clone() }
    }

    /// The region a bucket lives in (AWS tells us in a header, even on 301/403).
    async fn s3_bucket_region(&self, bucket: &str) -> Result<String> {
        if !self.region.is_empty() {
            return Ok(self.region.clone());
        }
        if !is_aws(&self.base) {
            return Ok("us-east-1".into());
        }
        // Not knowing is an error: every request would go to the wrong place.
        let r = self.http.head(format!("{}/{}", self.base, bucket)).send().await.map_err(|e| self.out_of_reach(e))?;
        Ok(r.headers().get("x-amz-bucket-region").and_then(|v| v.to_str().ok()).unwrap_or("us-east-1").to_string())
    }

    // ------------------------------------------------------------------ B2

    async fn b2_auth(&self) -> Result<B2Auth> {
        let mut g = self.b2.lock().await;
        if let Some(a) = &*g {
            return Ok(a.clone());
        }
        let resp = self
            .http
            .get(format!("{}/b2api/v2/b2_authorize_account", self.base))
            .basic_auth(&self.user, Some(&self.secret))
            .send()
            .await
            .map_err(|e| self.out_of_reach(e))?;
        let v: Value = serde_json::from_str(&self.check(resp, "Login").await?)?;
        let a = B2Auth {
            account_id: v["accountId"].as_str().unwrap_or_default().into(),
            token: v["authorizationToken"].as_str().unwrap_or_default().into(),
            api_url: v["apiUrl"].as_str().unwrap_or_default().into(),
            allowed_bucket: v["allowed"]["bucketName"].as_str().map(String::from),
        };
        *g = Some(a.clone());
        Ok(a)
    }

    async fn b2_call(&self, api: &str, body: Value, what: &str) -> Result<Value> {
        let mut again = true;
        loop {
            let a = self.b2_auth().await?;
            let url = format!("{}/b2api/v2/{api}", a.api_url);
            let resp = self.http.post(url).header("Authorization", &a.token).header("content-type", "application/json").body(body.to_string()).send().await;
            let resp = resp.map_err(|e| self.out_of_reach(e))?;
            // A login is valid for a day.
            if resp.status() == reqwest::StatusCode::UNAUTHORIZED && std::mem::take(&mut again) {
                let mut g = self.b2.lock().await;
                // Something else may have logged in again already.
                if g.as_ref().is_some_and(|now| now.token == a.token) {
                    *g = None;
                }
                continue;
            }
            return Ok(serde_json::from_str(&self.check(resp, what).await?)?);
        }
    }

    async fn b2_account(&self) -> Result<(String, Option<String>)> {
        let a = self.b2_auth().await?;
        Ok((a.account_id, a.allowed_bucket))
    }

    async fn b2_bucket_id(&self, bucket: &str) -> Result<String> {
        if let Some(id) = self.b2_ids.lock().await.get(bucket) {
            return Ok(id.clone());
        }
        let (account, _) = self.b2_account().await?;
        let v = self.b2_call("b2_list_buckets", json!({"accountId": account, "bucketName": bucket}), "Opening bucket").await?;
        let id = v["buckets"][0]["bucketId"].as_str().ok_or_else(|| anyhow!("Bucket “{bucket}” not found"))?.to_string();
        self.b2_ids.lock().await.insert(bucket.into(), id.clone());
        Ok(id)
    }

    // ------------------------------------------------------------------ buckets

    pub async fn list_buckets(&self) -> Result<Vec<RemoteEntry>> {
        if self.anonymous {
            bail!("Anonymous access can't list buckets. Put the bucket name in Path (e.g. /my-bucket).");
        }
        let what = format!("Listing {}s", self.bucket_word());
        let mut names: Vec<(String, Option<i64>)> = Vec::new();
        match self.kind {
            Protocol::S3 => {
                let region = if is_aws(&self.base) { "us-east-1".to_string() } else { self.s3_region() };
                let resp = self.send(http::Method::GET, &format!("{}/", self.base), &[], vec![], &region).await?;
                let body = self.check(resp, &what).await?;
                for (n, d) in xml_pairs(&body, "Bucket", "Name", "CreationDate") {
                    names.push((n, d.and_then(|d| chrono::DateTime::parse_from_rfc3339(&d).ok()).map(|t| t.timestamp())));
                }
            }
            Protocol::AzureBlob => {
                let mut marker = String::new();
                loop {
                    let url = if marker.is_empty() { format!("{}/?comp=list", self.base) } else { format!("{}/?comp=list&marker={}", self.base, marker) };
                    let resp = self.send(http::Method::GET, &url, &[], vec![], "").await?;
                    let body = self.check(resp, &what).await?;
                    for (n, d) in xml_pairs(&body, "Container", "Name", "Last-Modified") {
                        names.push((n, d.and_then(|d| chrono::DateTime::parse_from_rfc2822(&d).ok()).map(|t| t.timestamp())));
                    }
                    marker = xml_text(&body, "NextMarker").unwrap_or_default();
                    if marker.is_empty() {
                        break;
                    }
                }
            }
            Protocol::Gcs => {
                if self.project.is_empty() {
                    bail!("To list buckets, Google Cloud needs a Project ID (More Options), or open a bucket directly via Path.");
                }
                let mut token = String::new();
                loop {
                    let mut url = format!("{}/storage/v1/b?project={}", self.base, self.project);
                    if !token.is_empty() {
                        url.push_str(&format!("&pageToken={token}"));
                    }
                    let resp = self.send(http::Method::GET, &url, &[], vec![], "").await?;
                    let v: Value = serde_json::from_str(&self.check(resp, &what).await?)?;
                    for b in v["items"].as_array().cloned().unwrap_or_default() {
                        let t = b["updated"].as_str().and_then(|d| chrono::DateTime::parse_from_rfc3339(d).ok()).map(|t| t.timestamp());
                        names.push((b["name"].as_str().unwrap_or_default().to_string(), t));
                    }
                    token = v["nextPageToken"].as_str().unwrap_or_default().to_string();
                    if token.is_empty() {
                        break;
                    }
                }
            }
            Protocol::B2 => {
                let (account, allowed) = self.b2_account().await?;
                let mut body = json!({"accountId": account});
                if let Some(b) = allowed {
                    body["bucketName"] = json!(b);
                }
                let v = self.b2_call("b2_list_buckets", body, &what).await?;
                let mut ids = self.b2_ids.lock().await;
                for b in v["buckets"].as_array().cloned().unwrap_or_default() {
                    let n = b["bucketName"].as_str().unwrap_or_default().to_string();
                    ids.insert(n.clone(), b["bucketId"].as_str().unwrap_or_default().to_string());
                    names.push((n, None));
                }
            }
            _ => unreachable!(),
        }
        Ok(names
            .into_iter()
            .filter(|(n, _)| !n.is_empty())
            .map(|(name, modified)| RemoteEntry { path: format!("/{name}"), name, is_dir: true, size: None, modified, permissions: None, is_link: false, prec: 1 })
            .collect())
    }

    pub async fn create_bucket(&self, name: &str) -> Result<()> {
        let what = format!("Creating {} “{name}”", self.bucket_word());
        match self.kind {
            Protocol::S3 => {
                let region = self.s3_region();
                let (url, body) = if is_aws(&self.base) && region != "us-east-1" {
                    (
                        format!("https://s3.{region}.amazonaws.com/{name}"),
                        format!("<CreateBucketConfiguration xmlns=\"http://s3.amazonaws.com/doc/2006-03-01/\"><LocationConstraint>{region}</LocationConstraint></CreateBucketConfiguration>").into_bytes(),
                    )
                } else {
                    (format!("{}/{name}", self.base), vec![])
                };
                let resp = self.send(http::Method::PUT, &url, &[], body, &region).await?;
                self.check(resp, &what).await?;
            }
            Protocol::AzureBlob => {
                let resp = self.send(http::Method::PUT, &format!("{}/{name}?restype=container", self.base), &[("content-length", "0".into())], vec![], "").await?;
                self.check(resp, &what).await?;
            }
            Protocol::Gcs => {
                if self.project.is_empty() {
                    bail!("Creating a bucket needs a Project ID (More Options).");
                }
                let resp = self
                    .send(
                        http::Method::POST,
                        &format!("{}/storage/v1/b?project={}", self.base, self.project),
                        &[("content-type", "application/json".into())],
                        json!({"name": name}).to_string().into_bytes(),
                        "",
                    )
                    .await?;
                self.check(resp, &what).await?;
            }
            Protocol::B2 => {
                let (account, _) = self.b2_account().await?;
                let v = self.b2_call("b2_create_bucket", json!({"accountId": account, "bucketName": name, "bucketType": "allPrivate"}), &what).await?;
                if let Some(id) = v["bucketId"].as_str() {
                    self.b2_ids.lock().await.insert(name.into(), id.into());
                }
            }
            _ => unreachable!(),
        }
        Ok(())
    }

    /// Empty a bucket and delete it.
    pub async fn delete_bucket(&self, name: &str) -> Result<()> {
        let what = format!("Deleting {} “{name}”", self.bucket_word());
        let op = self.op(name).await?;
        op.delete_with("/").recursive(true).await.with_context(|| format!("{what}: could not empty it"))?;
        match self.kind {
            Protocol::S3 => {
                let region = self.s3_bucket_region(name).await?;
                let ep = if is_aws(&self.base) { format!("https://s3.{region}.amazonaws.com") } else { self.base.clone() };
                let resp = self.send(http::Method::DELETE, &format!("{ep}/{name}"), &[], vec![], &region).await?;
                self.check(resp, &what).await?;
            }
            Protocol::AzureBlob => {
                let resp = self.send(http::Method::DELETE, &format!("{}/{name}?restype=container", self.base), &[], vec![], "").await?;
                self.check(resp, &what).await?;
            }
            Protocol::Gcs => {
                let resp = self.send(http::Method::DELETE, &format!("{}/storage/v1/b/{name}", self.base), &[], vec![], "").await?;
                self.check(resp, &what).await?;
            }
            Protocol::B2 => {
                let (account, _) = self.b2_account().await?;
                let id = self.b2_bucket_id(name).await?;
                self.b2_call("b2_delete_bucket", json!({"accountId": account, "bucketId": id}), &what).await?;
                self.b2_ids.lock().await.remove(name);
            }
            _ => unreachable!(),
        }
        self.ops.lock().await.retain(|k, _| k.trim_end_matches('/') != name);
        Ok(())
    }

    /// The OpenDAL operator for one bucket (created once, then cached).
    pub async fn op(&self, bucket: &str) -> Result<Operator> {
        self.operator(bucket, false).await
    }

    /// For copies made by the server: with a large file its answer can take long.
    pub async fn patient_op(&self, bucket: &str) -> Result<Operator> {
        self.operator(bucket, true).await
    }

    async fn operator(&self, bucket: &str, patient: bool) -> Result<Operator> {
        // A bucket name has no slash.
        let key = if patient { format!("{bucket}/") } else { bucket.to_string() };
        if let Some(op) = self.ops.lock().await.get(&key) {
            return Ok(op.clone());
        }
        let mut cfg: Vec<(String, String)> = vec![("root".into(), "/".into())];
        let mut put = |k: &str, v: &str| {
            if !v.trim().is_empty() {
                cfg.push((k.into(), v.trim().into()));
            }
        };
        let scheme = match self.kind {
            Protocol::S3 => {
                let region = self.s3_bucket_region(bucket).await?;
                let ep = if is_aws(&self.base) { format!("https://s3.{region}.amazonaws.com") } else { self.base.clone() };
                put("bucket", bucket);
                put("region", &region);
                put("endpoint", &ep);
                put("access_key_id", &self.user);
                put("secret_access_key", &self.secret);
                put("disable_config_load", "true");
                if self.anonymous {
                    put("allow_anonymous", "true");
                }
                "s3"
            }
            Protocol::AzureBlob => {
                put("container", bucket);
                put("endpoint", &self.base);
                put("account_name", &self.user);
                put("account_key", &self.secret);
                "azblob"
            }
            Protocol::Gcs => {
                put("bucket", bucket);
                put("endpoint", &self.base);
                put("credential_path", &self.credential_path);
                put("token", &self.secret);
                put("disable_config_load", "true");
                put("disable_vm_metadata", "true");
                if self.anonymous {
                    put("allow_anonymous", "true");
                }
                "gcs"
            }
            Protocol::B2 => {
                let id = self.b2_bucket_id(bucket).await?;
                put("bucket", bucket);
                put("bucket_id", &id);
                put("application_key_id", &self.user);
                put("application_key", &self.secret);
                "b2"
            }
            _ => unreachable!(),
        };
        let op = Operator::via_iter(scheme, cfg)
            .map_err(|e| anyhow!("Invalid settings: {e}"))?
            // Generous, so slow connections aren't cut off: an upload part is 8 MB.
            // Parts of a file can take long on a slow line; a line that's dead is noticed
            // before that.
            .layer(TimeoutLayer::new().with_timeout(Duration::from_secs(if patient { 1800 } else { 60 })).with_io_timeout(Duration::from_secs(1800)))
            .layer(RetryLayer::new().with_max_times(4).with_jitter());
        self.ops.lock().await.insert(key, op.clone());
        Ok(op)
    }
}

// ------------------------------------------------------------------ tiny XML helpers

/// First text of `<tag>` anywhere in the document.
fn xml_text(xml: &str, tag: &str) -> Option<String> {
    let mut r = quick_xml::Reader::from_str(xml);
    let mut inside = false;
    loop {
        match r.read_event().ok()? {
            XmlEvent::Start(e) if e.local_name().as_ref() == tag.as_bytes() => inside = true,
            XmlEvent::Text(t) if inside => return Some(t.decode().ok()?.trim().to_string()),
            XmlEvent::End(_) if inside => return Some(String::new()),
            XmlEvent::Eof => return None,
            _ => {}
        }
    }
}

/// For each `<item>`, the text of its `<a>` and (optional) `<b>` children (searched at any depth).
fn xml_pairs(xml: &str, item: &str, a: &str, b: &str) -> Vec<(String, Option<String>)> {
    let mut r = quick_xml::Reader::from_str(xml);
    let mut out = Vec::new();
    let mut cur: Option<(String, Option<String>)> = None;
    let mut field: Option<u8> = None;
    let mut text = String::new();
    loop {
        match r.read_event() {
            Ok(XmlEvent::Start(e)) => {
                let n = e.local_name();
                if n.as_ref() == item.as_bytes() {
                    cur = Some((String::new(), None));
                } else if cur.is_some() && n.as_ref() == a.as_bytes() {
                    field = Some(0);
                    text.clear();
                } else if cur.is_some() && n.as_ref() == b.as_bytes() {
                    field = Some(1);
                    text.clear();
                }
            }
            Ok(XmlEvent::Text(t)) if field.is_some() => text.push_str(&t.decode().unwrap_or_default()),
            Ok(XmlEvent::GeneralRef(g)) if field.is_some() => {
                text.push_str(match g.decode().unwrap_or_default().as_ref() { "amp" => "&", "lt" => "<", "gt" => ">", "quot" => "\"", "apos" => "'", _ => "" })
            }
            Ok(XmlEvent::End(e)) => {
                let n = e.local_name();
                if let (Some(f), Some(c)) = (field, cur.as_mut()) {
                    if (f == 0 && n.as_ref() == a.as_bytes()) || (f == 1 && n.as_ref() == b.as_bytes()) {
                        if f == 0 { c.0 = text.trim().to_string() } else { c.1 = Some(text.trim().to_string()) }
                        field = None;
                    }
                }
                if n.as_ref() == item.as_bytes() {
                    if let Some(c) = cur.take() {
                        out.push(c);
                    }
                }
            }
            Ok(XmlEvent::Eof) | Err(_) => break,
            _ => {}
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn split_paths() {
        assert_eq!(CloudRemote::split("/"), None);
        assert_eq!(CloudRemote::split("/b"), Some(("b".into(), "/".into())));
        assert_eq!(CloudRemote::split("/b/x/y.txt"), Some(("b".into(), "/x/y.txt".into())));
    }

    #[test]
    fn s3_list_xml() {
        let x = r#"<ListAllMyBucketsResult><Owner><ID>1</ID></Owner><Buckets><Bucket><Name>one</Name><CreationDate>2024-01-02T03:04:05.000Z</CreationDate></Bucket><Bucket><Name>t&amp;wo</Name></Bucket></Buckets></ListAllMyBucketsResult>"#;
        let v = xml_pairs(x, "Bucket", "Name", "CreationDate");
        assert_eq!(v.len(), 2);
        assert_eq!(v[0].0, "one");
        assert!(v[0].1.is_some());
        assert_eq!(v[1].0, "t&wo");
        assert_eq!(xml_text("<Error><Code>NoSuchBucket</Code></Error>", "Code").as_deref(), Some("NoSuchBucket"));
    }
}
