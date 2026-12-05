use std::{net::IpAddr, time::Duration};

use base64::{Engine, engine::general_purpose::STANDARD};
use hyper_util::client::legacy::connect::{
    HttpConnector,
    proxy::{SocksV5, Tunnel},
};
use reqwest::{Proxy, Url, header::HeaderValue};
use tokio::net::TcpStream;
use tower_service::Service;
use zeroize::Zeroizing;

use crate::{DirectoryError, ServerOrigin};

/// An explicitly chosen directory proxy. Never format or serialize its credentials.
pub struct DirectoryProxy {
    endpoint: Url,
    port: u16,
    socks5: bool,
    username: String,
    password: Zeroizing<String>,
}

impl DirectoryProxy {
    pub fn new(
        socks5: bool,
        host: &str,
        port: u16,
        username: String,
        password: Zeroizing<String>,
    ) -> Result<Self, DirectoryError> {
        if host.is_empty()
            || port == 0
            || username.len() > 128
            || password.len() > if socks5 { 255 } else { 512 }
            || username
                .chars()
                .chain(password.chars())
                .any(char::is_control)
            || !socks5 && username.contains(':')
            || username.is_empty() && !password.is_empty()
        {
            return Err(DirectoryError::Proxy);
        }
        let mut endpoint = Url::parse("http://localhost").map_err(|_| DirectoryError::Proxy)?;
        if let Ok(address) = host.trim_matches(['[', ']']).parse::<IpAddr>() {
            endpoint
                .set_ip_host(address)
                .map_err(|_| DirectoryError::Proxy)?;
        } else {
            endpoint
                .set_host(Some(host))
                .map_err(|_| DirectoryError::Proxy)?;
        }
        endpoint
            .set_port(Some(port))
            .map_err(|_| DirectoryError::Proxy)?;
        Ok(Self {
            endpoint,
            port,
            socks5,
            username,
            password,
        })
    }

    pub(crate) fn http_proxy(&self) -> Result<Proxy, DirectoryError> {
        let url = if self.socks5 {
            let host = self.endpoint.host_str().ok_or(DirectoryError::Proxy)?;
            format!("socks5h://{host}:{}", self.port)
        } else {
            self.endpoint.as_str().to_owned()
        };
        let proxy = Proxy::all(url).map_err(|_| DirectoryError::Proxy)?;
        Ok(if self.username.is_empty() {
            proxy
        } else {
            proxy.basic_auth(&self.username, &self.password)
        })
    }

    /// Tunnel the host's WebSocket transport to the original origin.
    pub async fn tunnel(&self, origin: &ServerOrigin) -> Result<TcpStream, DirectoryError> {
        self.tunnel_with_deadline(origin, Duration::from_secs(10))
            .await
    }

    async fn tunnel_with_deadline(
        &self,
        origin: &ServerOrigin,
        deadline: Duration,
    ) -> Result<TcpStream, DirectoryError> {
        let endpoint = self
            .endpoint
            .as_str()
            .parse()
            .map_err(|_| DirectoryError::Proxy)?;
        let origin = Url::parse(origin.as_str()).map_err(|_| DirectoryError::Origin)?;
        let host = origin.host_str().ok_or(DirectoryError::Origin)?;
        let port = origin
            .port_or_known_default()
            .ok_or(DirectoryError::Origin)?;
        let target = format!("http://{host}:{port}/")
            .parse()
            .map_err(|_| DirectoryError::Origin)?;
        let connector = HttpConnector::new();
        let transport = if self.socks5 {
            let mut socks = SocksV5::new(endpoint, connector);
            if !self.username.is_empty() {
                socks = socks.with_auth(self.username.clone(), self.password.to_string());
            }
            tokio::time::timeout(deadline, socks.call(target))
                .await
                .map_err(|_| DirectoryError::Proxy)?
                .map_err(|_| DirectoryError::Proxy)?
        } else {
            let mut tunnel = Tunnel::new(endpoint, connector);
            if !self.username.is_empty() {
                let credentials =
                    Zeroizing::new(format!("{}:{}", self.username, self.password.as_str()));
                let encoded = Zeroizing::new(STANDARD.encode(credentials.as_bytes()));
                let header = Zeroizing::new(format!("Basic {}", encoded.as_str()));
                let header = HeaderValue::from_str(&header).map_err(|_| DirectoryError::Proxy)?;
                tunnel = tunnel.with_auth(header);
            }
            tokio::time::timeout(deadline, tunnel.call(target))
                .await
                .map_err(|_| DirectoryError::Proxy)?
                .map_err(|_| DirectoryError::Proxy)?
        };
        Ok(transport.into_inner())
    }
}

#[cfg(test)]
mod tests {
    use tokio::{
        io::{AsyncReadExt, AsyncWriteExt},
        net::TcpListener,
        time::{Duration, timeout},
    };

    use crate::{DirectoryClient, DirectoryHealth};

    use super::*;

    async fn headers(stream: &mut TcpStream) -> String {
        let mut data = Vec::new();
        while data.len() < 4096 && !data.ends_with(b"\r\n\r\n") {
            data.push(stream.read_u8().await.unwrap());
        }
        String::from_utf8(data).unwrap()
    }

    fn proxy(listener: &TcpListener, socks5: bool) -> DirectoryProxy {
        DirectoryProxy::new(
            socks5,
            "127.0.0.1",
            listener.local_addr().unwrap().port(),
            "fixture".into(),
            Zeroizing::new("test:proxy".into()),
        )
        .unwrap()
    }

    #[tokio::test]
    async fn http_connect_authenticates_and_preserves_the_original_authority() {
        timeout(Duration::from_secs(5), async {
            let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
            let proxy = proxy(&listener, false);
            let target = "https://directory.test:8443".parse().unwrap();
            let relay = tokio::spawn(async move {
                let (mut stream, _) = listener.accept().await.unwrap();
                let request = headers(&mut stream).await;
                assert!(request.starts_with("CONNECT directory.test:8443 HTTP/1.1\r\n"));
                let basic = STANDARD.encode("fixture:test:proxy");
                assert!(request.lines().any(|header| {
                    header.split_once(':').is_some_and(|(name, value)| {
                        name.eq_ignore_ascii_case("proxy-authorization")
                            && value.trim() == format!("Basic {basic}")
                    })
                }));
                stream
                    .write_all(b"HTTP/1.1 200 Connection established\r\n\r\n")
                    .await
                    .unwrap();
                assert_eq!(stream.read_u8().await.unwrap(), b'A');
                stream.write_all(b"B").await.unwrap();
            });
            let mut tunnel = proxy.tunnel(&target).await.unwrap();
            tunnel.write_all(b"A").await.unwrap();
            assert_eq!(tunnel.read_u8().await.unwrap(), b'B');
            relay.await.unwrap();
        })
        .await
        .unwrap();
    }

    #[tokio::test]
    async fn socks5_authenticates_and_resolves_the_directory_on_the_proxy() {
        timeout(Duration::from_secs(5), async {
            let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
            let proxy = proxy(&listener, true);
            let target = "https://directory.test".parse().unwrap();
            let relay = tokio::spawn(async move {
                let (mut stream, _) = listener.accept().await.unwrap();
                let mut greeting = [0; 3];
                stream.read_exact(&mut greeting).await.unwrap();
                assert_eq!(greeting, [5, 1, 2]);
                stream.write_all(&[5, 2]).await.unwrap();
                let mut auth = [0; 20];
                stream.read_exact(&mut auth).await.unwrap();
                assert_eq!(&auth, b"\x01\x07fixture\x0atest:proxy");
                stream.write_all(&[1, 0]).await.unwrap();
                let mut request = [0; 21];
                stream.read_exact(&mut request).await.unwrap();
                assert_eq!(&request, b"\x05\x01\x00\x03\x0edirectory.test\x01\xbb");
                stream
                    .write_all(&[5, 0, 0, 1, 127, 0, 0, 1, 0, 1])
                    .await
                    .unwrap();
                assert_eq!(stream.read_u8().await.unwrap(), b'A');
            });
            let mut tunnel = proxy.tunnel(&target).await.unwrap();
            tunnel.write_all(b"A").await.unwrap();
            relay.await.unwrap();
        })
        .await
        .unwrap();
    }

    #[tokio::test]
    async fn both_proxy_handshakes_expire_if_the_proxy_stops_responding() {
        for socks5 in [false, true] {
            let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
            let proxy = proxy(&listener, socks5);
            let target = "https://directory.test".parse().unwrap();
            let (result, accepted) = tokio::join!(
                proxy.tunnel_with_deadline(&target, Duration::from_millis(100)),
                timeout(Duration::from_secs(2), listener.accept()),
            );
            assert!(accepted.unwrap().is_ok());
            assert!(matches!(result, Err(DirectoryError::Proxy)));
        }
    }

    #[tokio::test]
    async fn directory_health_uses_the_explicit_proxy() {
        timeout(Duration::from_secs(5), async {
            let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
            let proxy = proxy(&listener, false);
            let target = "http://127.0.0.1:1".parse().unwrap();
            let relay = tokio::spawn(async move {
                let (mut stream, _) = listener.accept().await.unwrap();
                let request = headers(&mut stream).await;
                assert!(request.starts_with("GET http://127.0.0.1:1/healthz HTTP/1.1\r\n"));
                let body = r#"{"ok":true,"protocol":1}"#;
                let response = format!(
                    "HTTP/1.1 200 OK\r\nContent-Length: {}\r\n\r\n{body}",
                    body.len()
                );
                stream.write_all(response.as_bytes()).await.unwrap();
            });
            let client = DirectoryClient::with_proxy(target, Some(&proxy)).unwrap();
            assert!(matches!(client.health().await, DirectoryHealth::Ready));
            relay.await.unwrap();
        })
        .await
        .unwrap();
    }
}
