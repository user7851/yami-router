#![forbid(unsafe_code)]

use std::fmt;
use std::future::Future;
use std::time::Duration;

use router_protocol::v1::module_link_client::ModuleLinkClient;
use tonic::transport::{Channel, ClientTlsConfig, Endpoint};

const DEFAULT_CONNECT_TIMEOUT: Duration = Duration::from_secs(15);
const DEFAULT_TLS_TIMEOUT: Duration = Duration::from_secs(10);

#[derive(Clone, Debug)]
pub struct RemoteEndpoint {
    uri: http::Uri,
    tls_domain: String,
    custom_roots: Vec<tonic::transport::Certificate>,
}

impl RemoteEndpoint {
    pub fn parse(value: &str) -> Result<Self, ConnectorError> {
        let normalized_input = value
            .strip_prefix("grpcs://")
            .map(|authority| format!("https://{authority}"));
        let parse_value = if value.starts_with("grpcs://") {
            normalized_input
                .as_deref()
                .expect("grpcs endpoint normalized")
        } else {
            value
        };
        let uri = parse_value
            .parse::<http::Uri>()
            .map_err(|_| ConnectorError::InvalidEndpoint)?;
        let scheme = uri.scheme_str().ok_or(ConnectorError::InvalidEndpoint)?;
        if scheme != "https"
            || uri.authority().is_none()
            || value.contains(['?', '#'])
            || value
                .split_once("://")
                .is_some_and(|(_, rest)| rest.split('/').skip(1).any(|part| !part.is_empty()))
        {
            return Err(ConnectorError::InvalidEndpoint);
        }
        let authority = uri.authority().ok_or(ConnectorError::InvalidEndpoint)?;
        if authority.as_str().contains('@') {
            return Err(ConnectorError::InvalidEndpoint);
        }
        let host = uri.host().ok_or(ConnectorError::InvalidEndpoint)?;
        let tls_domain = host.trim_start_matches('[').trim_end_matches(']');
        if tls_domain.is_empty() || tls_domain.ends_with('.') {
            return Err(ConnectorError::InvalidEndpoint);
        }
        let normalized = if uri.port_u16().is_some() {
            format!("https://{authority}")
        } else {
            format!("https://{authority}:443")
        };
        let normalized = normalized
            .parse::<http::Uri>()
            .map_err(|_| ConnectorError::InvalidEndpoint)?;
        Ok(Self {
            uri: normalized,
            tls_domain: tls_domain.to_owned(),
            custom_roots: Vec::new(),
        })
    }

    pub fn with_ca_pem(mut self, certificate_pem: &str) -> Self {
        self.custom_roots
            .push(tonic::transport::Certificate::from_pem(certificate_pem));
        self
    }

    pub fn uri(&self) -> &http::Uri {
        &self.uri
    }

    pub fn tls_domain(&self) -> &str {
        &self.tls_domain
    }
}

pub trait CredentialProvider: Send + Sync {
    type Error;

    fn resolve<'a>(
        &'a self,
        credential_ref: &'a str,
    ) -> impl Future<Output = Result<SecretToken, Self::Error>> + Send + 'a;
}

pub struct SecretToken(String);

impl SecretToken {
    pub fn new(value: String) -> Result<Self, ConnectorError> {
        if value.is_empty() || value.contains(['\r', '\n']) {
            return Err(ConnectorError::InvalidCredential);
        }
        Ok(Self(value))
    }
}

impl fmt::Debug for SecretToken {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("SecretToken([REDACTED])")
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ConnectorError {
    InvalidEndpoint,
    InvalidCredential,
    CredentialResolution,
    InvalidMetadata,
    Authentication,
    Connect,
    Timeout,
    TaskCancelled,
}

impl fmt::Display for ConnectorError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let message = match self {
            Self::InvalidEndpoint => "remote endpoint is invalid",
            Self::InvalidCredential => "remote credential is invalid",
            Self::CredentialResolution => "remote credential could not be resolved",
            Self::InvalidMetadata => "remote authentication metadata is invalid",
            Self::Authentication => "remote authentication failed",
            Self::Connect => "remote TLS connection failed",
            Self::Timeout => "remote TLS connection timed out",
            Self::TaskCancelled => "remote TLS connection was cancelled",
        };
        f.write_str(message)
    }
}

impl std::error::Error for ConnectorError {}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ConnectTimeouts {
    pub connect: Duration,
    pub tls: Duration,
}

impl Default for ConnectTimeouts {
    fn default() -> Self {
        Self {
            connect: DEFAULT_CONNECT_TIMEOUT,
            tls: DEFAULT_TLS_TIMEOUT,
        }
    }
}

pub struct AuthenticatedRemote {
    client: ModuleLinkClient<Channel>,
    token: tonic::metadata::MetadataValue<tonic::metadata::Ascii>,
}

impl AuthenticatedRemote {
    pub fn client(&self) -> ModuleLinkClient<Channel> {
        self.client.clone()
    }

    pub fn into_client(self) -> ModuleLinkClient<Channel> {
        self.client
    }

    pub fn authenticate<T>(&self, request: &mut tonic::Request<T>) {
        request
            .metadata_mut()
            .insert("authorization", self.token.clone());
    }

    pub fn into_parts(
        self,
    ) -> (
        ModuleLinkClient<Channel>,
        tonic::metadata::MetadataValue<tonic::metadata::Ascii>,
    ) {
        (self.client, self.token)
    }

    pub fn classify_status<T>(
        &self,
        result: &Result<T, tonic::Status>,
    ) -> Result<(), ConnectorError> {
        match result {
            Ok(_) => Ok(()),
            Err(status)
                if status.code() == tonic::Code::Unauthenticated
                    || status.code() == tonic::Code::PermissionDenied =>
            {
                Err(ConnectorError::Authentication)
            }
            Err(_) => Err(ConnectorError::Connect),
        }
    }
}

pub async fn connect_remote<P: CredentialProvider>(
    endpoint: &RemoteEndpoint,
    credential_ref: &str,
    provider: &P,
    timeouts: ConnectTimeouts,
) -> Result<AuthenticatedRemote, ConnectorError> {
    if timeouts.connect.is_zero() || timeouts.tls.is_zero() {
        return Err(ConnectorError::Timeout);
    }
    let credential = tokio::time::timeout(timeouts.connect, provider.resolve(credential_ref))
        .await
        .map_err(|_| ConnectorError::Timeout)?
        .map_err(|_| ConnectorError::CredentialResolution)?;
    let token = format!("Bearer {}", credential.0)
        .parse::<tonic::metadata::MetadataValue<tonic::metadata::Ascii>>()
        .map_err(|_| ConnectorError::InvalidMetadata)?;

    let mut tls = ClientTlsConfig::new()
        .domain_name(endpoint.tls_domain())
        .timeout(timeouts.tls)
        .with_native_roots();
    for certificate in &endpoint.custom_roots {
        tls = tls.ca_certificate(certificate.clone());
    }
    let tonic_endpoint = Endpoint::from(endpoint.uri().clone())
        .connect_timeout(timeouts.connect)
        .tls_config(tls)
        .map_err(|_| ConnectorError::Connect)?;
    let channel = tokio::time::timeout(timeouts.connect, tonic_endpoint.connect())
        .await
        .map_err(|_| ConnectorError::Timeout)?
        .map_err(|_| ConnectorError::Connect)?;

    Ok(AuthenticatedRemote {
        client: ModuleLinkClient::new(channel),
        token,
    })
}

pub async fn connect_remote_cancellable<P, F>(
    endpoint: &RemoteEndpoint,
    credential_ref: &str,
    provider: &P,
    timeouts: ConnectTimeouts,
    cancellation: F,
) -> Result<AuthenticatedRemote, ConnectorError>
where
    P: CredentialProvider,
    F: Future<Output = ()>,
{
    tokio::select! {
        _ = cancellation => Err(ConnectorError::TaskCancelled),
        result = connect_remote(endpoint, credential_ref, provider, timeouts) => result,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::SocketAddr;

    use router_protocol::v1::module_link_server::{ModuleLink, ModuleLinkServer};
    use router_protocol::v1::{HealthRequest, HealthResponse};
    use tonic::{Request, Response, Status};

    struct HealthService {
        authorization: std::sync::Arc<std::sync::Mutex<Vec<String>>>,
    }

    #[tonic::async_trait]
    impl ModuleLink for HealthService {
        type ConnectStream = tokio_stream::wrappers::ReceiverStream<
            Result<router_protocol::v1::ServerFrame, Status>,
        >;
        type TransferStream = tokio_stream::wrappers::ReceiverStream<
            Result<router_protocol::v1::TransferFrame, Status>,
        >;

        async fn connect(
            &self,
            _request: Request<tonic::Streaming<router_protocol::v1::ClientFrame>>,
        ) -> Result<Response<Self::ConnectStream>, Status> {
            Err(Status::unimplemented("not used in connector test"))
        }

        async fn transfer(
            &self,
            _request: Request<tonic::Streaming<router_protocol::v1::TransferFrame>>,
        ) -> Result<Response<Self::TransferStream>, Status> {
            Err(Status::unimplemented("not used in connector test"))
        }

        async fn health(
            &self,
            request: Request<HealthRequest>,
        ) -> Result<Response<HealthResponse>, Status> {
            let authorization = request
                .metadata()
                .get("authorization")
                .and_then(|value| value.to_str().ok())
                .unwrap_or_default()
                .to_owned();
            self.authorization
                .lock()
                .unwrap()
                .push(authorization.clone());
            if authorization != "Bearer test-canary-secret" {
                return Err(Status::unauthenticated("invalid test credential"));
            }
            Ok(Response::new(HealthResponse {
                ready: true,
                state: "ready".into(),
                generation_id: None,
            }))
        }
    }

    #[derive(Debug)]
    struct TestProvider;

    impl CredentialProvider for TestProvider {
        type Error = ();

        async fn resolve(&self, _credential_ref: &str) -> Result<SecretToken, Self::Error> {
            Ok(SecretToken::new("test-canary-secret".into()).unwrap())
        }
    }

    async fn tls_server(
        names: Vec<String>,
    ) -> (
        SocketAddr,
        String,
        tokio::task::JoinHandle<()>,
        std::sync::Arc<std::sync::Mutex<Vec<String>>>,
    ) {
        let certified = rcgen::generate_simple_self_signed(names).unwrap();
        let certificate = certified.cert.pem();
        let key = certified.key_pair.serialize_pem();
        let address = std::net::SocketAddr::from(([127, 0, 0, 1], 0));
        let listener = tokio::net::TcpListener::bind(address).await.unwrap();
        let address = listener.local_addr().unwrap();
        let authorization = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let service = HealthService {
            authorization: authorization.clone(),
        };
        let identity = tonic::transport::Identity::from_pem(&certificate, key);
        let server = tonic::transport::Server::builder()
            .tls_config(tonic::transport::ServerTlsConfig::new().identity(identity))
            .unwrap()
            .add_service(ModuleLinkServer::new(service))
            .serve_with_incoming(tokio_stream::wrappers::TcpListenerStream::new(listener));
        let task = tokio::spawn(async move {
            let _ = server.await;
        });
        (address, certificate, task, authorization)
    }

    #[test]
    fn parses_https_and_grpcs_as_tls_only_endpoints() {
        let https = RemoteEndpoint::parse("https://worker.example:8443").unwrap();
        assert_eq!(
            https.uri().authority().unwrap().as_str(),
            "worker.example:8443"
        );
        assert_eq!(https.tls_domain(), "worker.example");

        let grpcs = RemoteEndpoint::parse("grpcs://[::1]:9443").unwrap();
        assert_eq!(grpcs.uri().authority().unwrap().as_str(), "[::1]:9443");
        assert_eq!(grpcs.tls_domain(), "::1");
    }

    #[test]
    fn rejects_plaintext_malformed_or_ambiguous_endpoint() {
        for endpoint in [
            "http://worker.example:8080",
            "worker.example:443",
            "https://user@worker.example:443",
            "https://worker.example/path",
            "https://worker.example?token=secret",
            "https://worker.example#fragment",
        ] {
            assert!(
                matches!(
                    RemoteEndpoint::parse(endpoint),
                    Err(ConnectorError::InvalidEndpoint)
                ),
                "accepted {endpoint}"
            );
        }
    }

    #[test]
    fn secret_token_debug_is_redacted_and_header_safe() {
        let token = SecretToken::new("test-canary-secret".into()).unwrap();
        assert!(!format!("{token:?}").contains("test-canary-secret"));
        assert_eq!(format!("{token:?}"), "SecretToken([REDACTED])");
        assert!(SecretToken::new("line\nbreak".into()).is_err());
    }

    #[tokio::test]
    async fn trusted_local_tls_host_receives_auth_metadata() {
        let (address, certificate, server, seen) = tls_server(vec!["localhost".into()]).await;
        let endpoint = RemoteEndpoint::parse(&format!("https://localhost:{}", address.port()))
            .unwrap()
            .with_ca_pem(&certificate);
        let remote = connect_remote(
            &endpoint,
            "credential/test",
            &TestProvider,
            ConnectTimeouts {
                connect: Duration::from_secs(2),
                tls: Duration::from_secs(2),
            },
        )
        .await
        .unwrap();
        let mut request = tonic::Request::new(HealthRequest {});
        remote.authenticate(&mut request);
        let result = remote.client().health(request).await;
        remote.classify_status(&result).unwrap();
        assert_eq!(
            seen.lock().unwrap().as_slice(),
            ["Bearer test-canary-secret"]
        );
        server.abort();
    }

    #[tokio::test]
    async fn wrong_hostname_and_untrusted_certificate_fail_before_request() {
        let (address, certificate, server, seen) = tls_server(vec!["localhost".into()]).await;
        let wrong_hostname =
            RemoteEndpoint::parse(&format!("https://127.0.0.1:{}", address.port()))
                .unwrap()
                .with_ca_pem(&certificate);
        let result = connect_remote(
            &wrong_hostname,
            "credential/test",
            &TestProvider,
            ConnectTimeouts::default(),
        )
        .await;
        assert!(matches!(result, Err(ConnectorError::Connect)));
        assert!(seen.lock().unwrap().is_empty());
        server.abort();

        let (address, _certificate, server, seen) = tls_server(vec!["localhost".into()]).await;
        let untrusted =
            RemoteEndpoint::parse(&format!("https://localhost:{}", address.port())).unwrap();
        let result = connect_remote(
            &untrusted,
            "credential/test",
            &TestProvider,
            ConnectTimeouts::default(),
        )
        .await;
        assert!(matches!(result, Err(ConnectorError::Connect)));
        assert!(seen.lock().unwrap().is_empty());
        server.abort();
    }

    #[tokio::test]
    async fn missing_server_token_is_classified_without_status_detail() {
        let (address, certificate, server, seen) = tls_server(vec!["localhost".into()]).await;
        let endpoint = RemoteEndpoint::parse(&format!("https://localhost:{}", address.port()))
            .unwrap()
            .with_ca_pem(&certificate);
        let remote = connect_remote(
            &endpoint,
            "credential/test",
            &TestProvider,
            ConnectTimeouts::default(),
        )
        .await
        .unwrap();
        let result = remote
            .client()
            .health(tonic::Request::new(HealthRequest {}))
            .await;
        let status = result.unwrap_err();
        assert_eq!(
            remote.classify_status::<()>(&Err(status)),
            Err(ConnectorError::Authentication)
        );
        assert_eq!(seen.lock().unwrap().as_slice(), [""]);
        server.abort();
    }

    #[tokio::test]
    async fn invalid_server_token_is_classified_without_status_detail() {
        let (address, certificate, server, seen) = tls_server(vec!["localhost".into()]).await;
        let endpoint = RemoteEndpoint::parse(&format!("https://localhost:{}", address.port()))
            .unwrap()
            .with_ca_pem(&certificate);
        let remote = connect_remote(
            &endpoint,
            "credential/test",
            &TestProvider,
            ConnectTimeouts::default(),
        )
        .await
        .unwrap();
        let mut request = tonic::Request::new(HealthRequest {});
        request.metadata_mut().insert(
            "authorization",
            "Bearer deliberately-invalid".parse().unwrap(),
        );
        let status = remote.client().health(request).await.unwrap_err();
        let classification = remote.classify_status::<()>(&Err(status));
        assert_eq!(classification, Err(ConnectorError::Authentication));
        assert!(!format!("{classification:?}").contains("deliberately-invalid"));
        assert_eq!(
            seen.lock().unwrap().as_slice(),
            ["Bearer deliberately-invalid"]
        );
        server.abort();
    }

    #[tokio::test]
    async fn cancel_interrupts_connect_and_provider_timeout_is_bounded() {
        struct SlowProvider;
        impl CredentialProvider for SlowProvider {
            type Error = ();
            async fn resolve(&self, _: &str) -> Result<SecretToken, Self::Error> {
                std::future::pending().await
            }
        }

        let endpoint = RemoteEndpoint::parse("https://localhost:443").unwrap();
        let result = connect_remote_cancellable(
            &endpoint,
            "credential/test",
            &SlowProvider,
            ConnectTimeouts::default(),
            std::future::ready(()),
        )
        .await;
        assert!(matches!(result, Err(ConnectorError::TaskCancelled)));

        let timed_out = connect_remote(
            &endpoint,
            "credential/test",
            &SlowProvider,
            ConnectTimeouts {
                connect: Duration::from_millis(10),
                tls: Duration::from_secs(1),
            },
        )
        .await;
        assert!(matches!(timed_out, Err(ConnectorError::Timeout)));
    }

    #[tokio::test]
    async fn provider_failure_does_not_expose_provider_error() {
        struct FailingProvider;
        impl CredentialProvider for FailingProvider {
            type Error = &'static str;
            async fn resolve(&self, _: &str) -> Result<SecretToken, Self::Error> {
                Err("test-canary-secret")
            }
        }
        let endpoint = RemoteEndpoint::parse("https://localhost:443").unwrap();
        let error = connect_remote(
            &endpoint,
            "credential/test",
            &FailingProvider,
            ConnectTimeouts::default(),
        )
        .await
        .err()
        .unwrap();
        assert_eq!(error, ConnectorError::CredentialResolution);
        assert!(!format!("{error:?} {error}").contains("test-canary-secret"));
    }

    #[tokio::test]
    async fn invalid_token_is_rejected_without_leaking_value() {
        struct InvalidProvider;
        impl CredentialProvider for InvalidProvider {
            type Error = ();
            async fn resolve(&self, _: &str) -> Result<SecretToken, Self::Error> {
                Ok(SecretToken("bad\ncanary-secret".into()))
            }
        }
        let endpoint = RemoteEndpoint::parse("https://localhost:443").unwrap();
        let error = connect_remote(
            &endpoint,
            "credential/test",
            &InvalidProvider,
            ConnectTimeouts::default(),
        )
        .await
        .err()
        .unwrap();
        assert_eq!(error, ConnectorError::InvalidMetadata);
        assert!(!format!("{error:?} {error}").contains("canary-secret"));
    }
}
