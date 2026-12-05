use std::{
    env,
    sync::Arc,
    time::{Duration, SystemTime},
};

use reqwest::{Method, Request, Response, StatusCode, header};
use url::Url;

use crate::{Credential, EnvCredential, Error, Problem};

const RETRIES: u32 = 3;
const RETRY_DELAY: Duration = Duration::from_millis(250);
const MAX_RETRY_AFTER: Duration = Duration::from_secs(30);
const MAX_PROBLEM_BYTES: usize = 64 * 1024;

/// Sends requests to a single Loamz service. Clones share the connection pool.
#[derive(Clone)]
pub struct Transport {
    base: Url,
    workspace: String,
    http: reqwest::Client,
    credential: Arc<dyn Credential>,
}

impl Transport {
    pub fn new(
        base: &str,
        workspace: impl Into<String>,
        credential: impl Credential + 'static,
    ) -> Result<Self, Error> {
        let mut base = Url::parse(base).map_err(|_| Error::Config("invalid base URL"))?;
        if !matches!(base.scheme(), "http" | "https")
            || base.host_str().is_none()
            || !base.username().is_empty()
            || base.password().is_some()
            || base.query().is_some()
            || base.fragment().is_some()
        {
            return Err(Error::Config(
                "expected an HTTP(S) service URL without credentials, query or fragment",
            ));
        }
        base.path_segments_mut()
            .map_err(|_| Error::Config("expected a hierarchical base URL"))?
            .pop_if_empty();
        let workspace = workspace.into();
        validate_segment(&workspace)?;
        let http = reqwest::Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .retry(reqwest::retry::never())
            .connect_timeout(Duration::from_secs(10))
            .read_timeout(Duration::from_secs(120))
            .build()?;
        Ok(Self {
            base,
            workspace,
            http,
            credential: Arc::new(credential),
        })
    }

    pub fn from_env() -> Result<Self, Error> {
        let base = env::var("LOAMZ_URL").map_err(|_| Error::Config("set LOAMZ_URL"))?;
        let workspace =
            env::var("LOAMZ_WORKSPACE").map_err(|_| Error::Config("set LOAMZ_WORKSPACE"))?;
        Self::new(&base, workspace, EnvCredential)
    }

    pub fn base_url(&self) -> &Url {
        &self.base
    }

    pub fn workspace(&self) -> &str {
        &self.workspace
    }

    pub fn request(&self, method: Method, url: impl reqwest::IntoUrl) -> reqwest::RequestBuilder {
        self.http.request(method, url)
    }

    /// Authenticates, retries eligible responses, and decodes errors for both SDKs.
    /// Redirects are returned to the caller without forwarding the bearer token.
    pub async fn execute(&self, request: Request) -> Result<Response, Error> {
        self.send(request, true).await
    }

    /// Sends an operation the service explicitly declares public.
    #[doc(hidden)]
    pub async fn execute_public(&self, request: Request) -> Result<Response, Error> {
        self.send(request, false).await
    }

    async fn send(&self, request: Request, authenticate: bool) -> Result<Response, Error> {
        if request.url().origin() != self.base.origin()
            || !request.url().username().is_empty()
            || request.url().password().is_some()
        {
            return Err(Error::Config(
                "request must stay on the configured service origin",
            ));
        }
        let replayable = matches!(
            *request.method(),
            Method::GET | Method::HEAD | Method::OPTIONS | Method::PUT | Method::DELETE
        );
        let mut retry = if replayable {
            request.try_clone()
        } else {
            None
        };
        let mut request = request;
        let mut attempts = 0;
        loop {
            if authenticate {
                let token = self.credential.token().await?;
                let token = token.trim();
                if token.is_empty() || token.bytes().any(|byte| byte.is_ascii_whitespace()) {
                    return Err(Error::Credential("invalid bearer token"));
                }
                let mut value = header::HeaderValue::from_str(&format!("Bearer {token}"))
                    .map_err(|_| Error::Credential("invalid bearer token"))?;
                value.set_sensitive(true);
                request.headers_mut().insert(header::AUTHORIZATION, value);
            } else {
                request.headers_mut().remove(header::AUTHORIZATION);
            }
            let response = self.http.execute(request).await?;
            let status = response.status();
            if !status.is_client_error() && !status.is_server_error() {
                return Ok(response);
            }

            let retry_after = response
                .headers()
                .get(header::RETRY_AFTER)
                .and_then(parse_retry_after);
            let problem = read_problem(response).await;
            let quota_spent = status == StatusCode::TOO_MANY_REQUESTS
                && problem.as_deref().is_some_and(is_quota_problem);
            let error = Error::Http {
                status,
                problem,
                retry_after,
            };
            let retryable = status.is_server_error()
                || (status == StatusCode::TOO_MANY_REQUESTS && !quota_spent);
            let delay = (RETRY_DELAY * 2u32.pow(attempts)).max(retry_after.unwrap_or_default());
            if !retryable || attempts == RETRIES || delay > MAX_RETRY_AFTER {
                return Err(error);
            }
            let Some(next) = retry.take() else {
                return Err(error);
            };
            attempts += 1;
            retry = next.try_clone();
            tokio::time::sleep(delay).await;
            request = next;
        }
    }
}

fn validate_segment(segment: &str) -> Result<(), Error> {
    if segment.is_empty()
        || matches!(segment, "." | "..")
        || segment.contains(['/', '\\'])
        || segment.chars().any(char::is_control)
    {
        return Err(Error::Config("invalid URL path segment"));
    }
    Ok(())
}

fn parse_retry_after(value: &header::HeaderValue) -> Option<Duration> {
    let value = value.to_str().ok()?.trim();
    if let Ok(seconds) = value.parse::<u64>() {
        return Some(Duration::from_secs(seconds));
    }
    let when = httpdate::parse_http_date(value).ok()?;
    Some(when.duration_since(SystemTime::now()).unwrap_or_default())
}

fn is_quota_problem(problem: &Problem) -> bool {
    matches!(
        problem.kind.rsplit('/').next(),
        Some("quota-exceeded" | "budget-exceeded")
    ) || problem.extensions.contains_key("budget")
        // Current Agents uses about:blank for these refusals.
        || problem.detail.as_deref().is_some_and(|detail| {
            detail == "the workspace's file storage is full"
                || (detail.starts_with("the workspace has used its ") && detail.ends_with(" token limit"))
                || (detail.contains(" budget of $") && detail.contains(" is used up; it resets "))
        })
}

async fn read_problem(mut response: Response) -> Option<Box<Problem>> {
    let mut body = Vec::new();
    while let Some(chunk) = response.chunk().await.ok()? {
        if chunk.len() > MAX_PROBLEM_BYTES - body.len() {
            return None;
        }
        body.extend_from_slice(&chunk);
    }
    serde_json::from_slice(&body).ok().map(Box::new)
}

/// Percent-encode a router path parameter. A file path may span several segments.
#[doc(hidden)]
pub fn encode_path(file_path: bool, value: impl AsRef<str>) -> Result<String, Error> {
    let value = value.as_ref();
    let encode = |part: &str| {
        validate_segment(part)?;
        Ok(url::form_urlencoded::byte_serialize(part.as_bytes())
            .collect::<String>()
            .replace('+', "%20"))
    };
    if file_path {
        value
            .split('/')
            .map(encode)
            .collect::<Result<Vec<_>, _>>()
            .map(|parts| parts.join("/"))
    } else {
        encode(value)
    }
}
