use std::{
    sync::Arc,
    time::{Duration, SystemTime},
};

use reqwest::{Method, Request, Response, StatusCode, header};
use url::{Origin, Url};

use crate::{Credential, Error};

const RETRIES: u32 = 3;
const RETRY_DELAY: Duration = Duration::from_millis(250);
const MAX_RETRY_AFTER: Duration = Duration::from_secs(30);

/// What generated clients need from a service connection: the origin the token may
/// go to, the credential, and the retry rules. One session per service.
#[derive(Clone)]
pub struct Session {
    base: Url,
    origin: Origin,
    credential: Arc<dyn Credential>,
}

impl std::fmt::Debug for Session {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Session")
            .field("base", &self.base.as_str())
            .finish_non_exhaustive()
    }
}

impl Session {
    /// `base` is the service URL: HTTP(S), a host, and no credentials, query or fragment.
    pub fn new(base: &str, credential: impl Credential + 'static) -> Result<Self, Error> {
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
        Ok(Self {
            origin: base.origin(),
            base,
            credential: Arc::new(credential),
        })
    }

    /// The URL generated clients are built with, without a trailing slash.
    pub fn base_url(&self) -> &str {
        self.base.as_str().trim_end_matches('/')
    }

    /// An HTTP client for this session. It does not follow redirects, so a token never
    /// leaves the origin, and has no total timeout, so a long event stream is not cut off.
    pub fn http_client() -> Result<reqwest::Client, Error> {
        Ok(reqwest::Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .retry(reqwest::retry::never())
            .connect_timeout(Duration::from_secs(10))
            .read_timeout(Duration::from_secs(120))
            .build()?)
    }

    /// Sets the bearer token, read anew from the credential. Refuses another origin.
    pub async fn authorize(&self, request: &mut Request) -> Result<(), Error> {
        let url = request.url();
        if url.origin() != self.origin || !url.username().is_empty() || url.password().is_some() {
            return Err(Error::Config(
                "request must stay on the configured service origin",
            ));
        }
        let token = self.credential.token().await?;
        let token = token.trim();
        if token.is_empty() || token.bytes().any(|byte| byte.is_ascii_whitespace()) {
            return Err(Error::Credential("invalid bearer token"));
        }
        let mut value = header::HeaderValue::from_str(&format!("Bearer {token}"))
            .map_err(|_| Error::Credential("invalid bearer token"))?;
        value.set_sensitive(true);
        request.headers_mut().insert(header::AUTHORIZATION, value);
        Ok(())
    }

    /// Sends the request, retrying what is safe to repeat. The token is read again before each retry.
    ///
    /// Only idempotent methods are retried (a message POST is sent once), on 502, 503
    /// and 504, on 429 when the server says when to come back (`Retry-After`), and when
    /// the connection could not be made. The wait grows from 250 ms and follows
    /// `Retry-After`; a longer wait than 30 s is handed back to the caller.
    pub async fn send(
        &self,
        http: &reqwest::Client,
        request: Request,
    ) -> reqwest::Result<Response> {
        let mut spare = idempotent(request.method())
            .then(|| request.try_clone())
            .flatten();
        let mut request = request;
        let mut attempt = 0u32;
        loop {
            let result = http.execute(request).await;
            let wait = match &result {
                Ok(response) => retry_wait(response, attempt),
                Err(error) if error.is_connect() => Some(backoff(attempt)),
                Err(_) => None,
            };
            let (Some(wait), Some(mut next)) = (wait, spare.take()) else {
                return result;
            };
            if attempt == RETRIES || wait > MAX_RETRY_AFTER {
                return result;
            }
            attempt += 1;
            tokio::time::sleep(wait).await;
            // A rotated token is picked up; if the credential fails now, the last answer stands.
            if self.authorize(&mut next).await.is_err() {
                return result;
            }
            spare = next.try_clone();
            request = next;
        }
    }
}

fn idempotent(method: &Method) -> bool {
    matches!(
        *method,
        Method::GET | Method::HEAD | Method::OPTIONS | Method::PUT | Method::DELETE
    )
}

fn backoff(attempt: u32) -> Duration {
    RETRY_DELAY * 2u32.pow(attempt)
}

/// How long to wait before the next try, or `None` when the response is final.
fn retry_wait(response: &Response, attempt: u32) -> Option<Duration> {
    let retry_after = response
        .headers()
        .get(header::RETRY_AFTER)
        .and_then(|value| parse_retry_after(value.to_str().ok()?));
    match response.status() {
        StatusCode::BAD_GATEWAY | StatusCode::SERVICE_UNAVAILABLE | StatusCode::GATEWAY_TIMEOUT => {
            Some(backoff(attempt).max(retry_after.unwrap_or_default()))
        }
        StatusCode::TOO_MANY_REQUESTS => retry_after.map(|after| backoff(attempt).max(after)),
        _ => None,
    }
}

fn parse_retry_after(value: &str) -> Option<Duration> {
    let value = value.trim();
    if let Ok(seconds) = value.parse::<u64>() {
        return Some(Duration::from_secs(seconds));
    }
    let when = httpdate::parse_http_date(value).ok()?;
    Some(when.duration_since(SystemTime::now()).unwrap_or_default())
}
