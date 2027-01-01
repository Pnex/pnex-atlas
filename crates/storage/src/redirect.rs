//! Keeps the last address of a file. GitHub sends each read of a release to another server, and it refuses a client (`403`) that
//! asks for this address too many times. The next reads of the file go directly to the last address.
use std::collections::HashMap;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use http::{HeaderMap, Uri, header};
use object_store::client::{ClientOptions, HttpClient, HttpConnector, HttpError, HttpErrorKind, HttpRequest, HttpResponse, HttpService};

/// GitHub signs an address for some tens of minutes.
const KEEP: Duration = Duration::from_secs(300);

/// The headers are the credentials of the server: only its own requests have them.
#[derive(Debug)]
pub struct Connector(pub HeaderMap);

impl HttpConnector for Connector {
    fn connect(&self, _: &ClientOptions) -> object_store::Result<HttpClient> {
        // The limits are the default ones of `object_store`.
        let client = reqwest::Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .https_only(true)
            .user_agent("pnex-atlas")
            .http1_only()
            .connect_timeout(Duration::from_secs(5))
            .timeout(Duration::from_secs(30));
        let client = client.build().map_err(|e| object_store::Error::Generic { store: "HTTP", source: e.into() })?;
        Ok(HttpClient::new(Redirects { client: HttpClient::new(client), headers: self.0.clone(), known: Mutex::default() }))
    }
}

#[derive(Debug)]
struct Redirects {
    client: HttpClient,
    headers: HeaderMap,
    known: Mutex<HashMap<Uri, (Uri, Instant)>>,
}

#[async_trait::async_trait]
impl HttpService for Redirects {
    async fn call(&self, request: HttpRequest) -> Result<HttpResponse, HttpError> {
        let first = request.uri().clone();
        // A read of a range is a read of an Artifact, which never changes. A Channel changes, and its old address can still answer.
        let keeps = request.headers().contains_key(header::RANGE);
        let known = self.known.lock().expect("addresses lock").get(&first).filter(|(_, at)| keeps && at.elapsed() < KEEP).map(|(uri, _)| uri.clone());
        if let Some(uri) = known {
            // An error too: the first address can send to another server, and a retry would ask the same one.
            if let Ok(response) = self.client.execute(self.to(&request, uri)).await
                && response.status().is_success()
            {
                return Ok(response);
            }
            self.known.lock().expect("addresses lock").remove(&first);
        }
        let mut uri = first.clone();
        for _ in 0..10 {
            let response = self.client.execute(self.to(&request, uri.clone())).await?;
            let Some(next) = response.headers().get(header::LOCATION).filter(|_| response.status().is_redirection()) else {
                if keeps && uri != first && response.status().is_success() {
                    self.known.lock().expect("addresses lock").insert(first, (uri, Instant::now()));
                }
                return Ok(response);
            };
            let next = next.to_str().ok().and_then(|next| url::Url::parse(&uri.to_string()).ok()?.join(next).ok()?.as_str().parse().ok());
            uri = next.ok_or_else(|| HttpError::new(HttpErrorKind::Unknown, std::io::Error::other("incorrect redirect")))?;
        }
        Err(HttpError::new(HttpErrorKind::Unknown, std::io::Error::other("too many redirects")))
    }
}

impl Redirects {
    /// The request at another address. Another server does not get the credentials.
    fn to(&self, request: &HttpRequest, uri: Uri) -> HttpRequest {
        let mut request = request.clone();
        if (uri.scheme(), uri.authority()) == (request.uri().scheme(), request.uri().authority()) {
            request.headers_mut().extend(self.headers.clone());
        }
        *request.uri_mut() = uri;
        request
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicU32, Ordering::Relaxed};

    /// `/a` sends to `/signed<n>`. Only the signature `valid` is correct.
    #[derive(Clone, Debug, Default)]
    struct Origin {
        asked: Arc<AtomicU32>,
        valid: Arc<AtomicU32>,
    }

    #[async_trait::async_trait]
    impl HttpService for Origin {
        async fn call(&self, request: HttpRequest) -> Result<HttpResponse, HttpError> {
            let response = http::Response::builder();
            let valid = self.valid.load(Relaxed);
            let response = if request.uri().path() == "/a" {
                self.asked.fetch_add(1, Relaxed);
                response.status(302).header(header::LOCATION, format!("/signed{valid}"))
            } else {
                response.status(if request.uri().path() == format!("/signed{valid}") { 206 } else { 403 })
            };
            Ok(response.body(String::new().into()).unwrap())
        }
    }

    #[test]
    fn another_server_does_not_get_the_credentials() {
        let headers = HeaderMap::from_iter([(header::AUTHORIZATION, "Bearer x".parse().unwrap())]);
        let redirects = Redirects { client: HttpClient::new(Origin::default()), headers, known: Mutex::default() };
        let request = http::Request::get("https://host/a").body(Vec::new().into()).unwrap();
        let has = |uri: &str| redirects.to(&request, uri.parse().unwrap()).headers().contains_key(header::AUTHORIZATION);
        assert!(has("https://host/a") && has("https://host/b"));
        assert!(!has("https://other/a") && !has("https://host:8443/a") && !has("https://host.other/a"));
    }

    #[tokio::test]
    async fn the_reads_of_a_range_ask_for_the_address_one_time() {
        let origin = Origin::default();
        let redirects = Redirects { client: HttpClient::new(origin.clone()), headers: HeaderMap::new(), known: Mutex::default() };
        let read = async |range: bool| {
            let mut request = http::Request::get("https://host/a");
            if range {
                request = request.header(header::RANGE, "bytes=0-1");
            }
            let status = redirects.call(request.body(Vec::new().into()).unwrap()).await.unwrap().status();
            (status.as_u16(), origin.asked.load(Relaxed))
        };
        assert_eq!(read(true).await, (206, 1));
        assert_eq!(read(true).await, (206, 1));
        // The signature is too old: the read asks again.
        origin.valid.store(1, Relaxed);
        assert_eq!(read(true).await, (206, 2));
        assert_eq!(read(true).await, (206, 2));
        // A Channel always asks.
        assert_eq!(read(false).await, (206, 3));
    }
}
