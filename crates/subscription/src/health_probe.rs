use std::net::SocketAddr;
use std::time::Duration;

use v2ray_rs_core::models::parse_probe_target;
use v2ray_rs_process::session::{BoxHealthProbeFuture, HealthProber};

#[derive(Debug, Default)]
pub struct HttpHealthProber {
    #[cfg(test)]
    extra_root_der: Option<Vec<u8>>,
}

impl HttpHealthProber {
    pub fn new() -> Self {
        Self::default()
    }

    #[cfg(test)]
    fn with_root_cert_der(der: Vec<u8>) -> Self {
        Self {
            extra_root_der: Some(der),
        }
    }

    fn build_client(
        &self,
        proxy: SocketAddr,
        timeout: Duration,
    ) -> Result<reqwest::Client, String> {
        let req_proxy = reqwest::Proxy::all(format!("http://{proxy}"))
            .map_err(|err| err.without_url().to_string())?;
        let builder = reqwest::Client::builder()
            .no_proxy()
            .proxy(req_proxy)
            .redirect(reqwest::redirect::Policy::none())
            .pool_max_idle_per_host(0)
            .timeout(timeout);
        #[cfg(test)]
        let builder = match &self.extra_root_der {
            Some(der) => {
                let cert = reqwest::Certificate::from_der(der).map_err(|err| err.to_string())?;
                builder.add_root_certificate(cert)
            }
            None => builder,
        };
        builder.build().map_err(|err| err.without_url().to_string())
    }
}

impl HealthProber for HttpHealthProber {
    fn probe(&self, proxy: SocketAddr, url: String, timeout: Duration) -> BoxHealthProbeFuture {
        let client_result = parse_probe_target(&url)
            .map_err(|err| err.to_string())
            .and_then(|_| {
                let _ = rustls::crypto::ring::default_provider().install_default();
                self.build_client(proxy, timeout)
            });

        Box::pin(async move {
            let client = client_result?;
            let response = match tokio::time::timeout(timeout, client.get(&url).send()).await {
                Ok(Ok(response)) => response,
                Ok(Err(err)) => {
                    if err.is_timeout() {
                        return Err("timed out".to_string());
                    }
                    let err = err.without_url();
                    let mut msg = err.to_string();
                    let mut src = std::error::Error::source(&err);
                    while let Some(cause) = src {
                        msg.push_str(": ");
                        msg.push_str(&cause.to_string());
                        src = cause.source();
                    }
                    return Err(msg);
                }
                Err(_) => return Err("timed out".to_string()),
            };
            let status = response.status().as_u16();
            if (200..=399).contains(&status) {
                Ok(())
            } else {
                Err(status.to_string())
            }
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustls::pki_types::{CertificateDer, PrivateKeyDer, PrivatePkcs8KeyDer};
    use std::io::{Read, Write};
    use std::net::TcpListener;
    use std::process::Command;
    use std::sync::Arc;

    struct TestTlsMaterial {
        _dir: tempfile::TempDir,
        ca_cert_der: Vec<u8>,
        leaf_cert_der: Vec<u8>,
        leaf_key_der: Vec<u8>,
    }

    fn generate_test_tls_material() -> TestTlsMaterial {
        let dir = tempfile::TempDir::new().unwrap();
        let ca_key_pem = dir.path().join("ca_key.pem");
        let ca_cert_pem = dir.path().join("ca_cert.pem");
        let ca_cert_der_path = dir.path().join("ca_cert.der");
        let leaf_key_pem = dir.path().join("leaf_key.pem");
        let leaf_csr = dir.path().join("leaf.csr");
        let leaf_ext = dir.path().join("leaf_ext.cnf");
        let leaf_cert_pem = dir.path().join("leaf_cert.pem");
        let leaf_cert_der_path = dir.path().join("leaf_cert.der");
        let leaf_key_der_path = dir.path().join("leaf_key.der");

        let status = Command::new("openssl")
            .args([
                "req",
                "-x509",
                "-newkey",
                "rsa:2048",
                "-keyout",
                ca_key_pem.to_str().unwrap(),
                "-out",
                ca_cert_pem.to_str().unwrap(),
                "-days",
                "2",
                "-nodes",
                "-subj",
                "/CN=probe-test-ca",
                "-addext",
                "basicConstraints=critical,CA:TRUE",
                "-addext",
                "keyUsage=critical,keyCertSign",
            ])
            .status()
            .expect("openssl req ca");
        assert!(status.success(), "openssl req ca failed");

        let status = Command::new("openssl")
            .args([
                "req",
                "-new",
                "-newkey",
                "rsa:2048",
                "-keyout",
                leaf_key_pem.to_str().unwrap(),
                "-out",
                leaf_csr.to_str().unwrap(),
                "-nodes",
                "-subj",
                "/CN=probe.test",
            ])
            .status()
            .expect("openssl req leaf");
        assert!(status.success(), "openssl req leaf failed");

        std::fs::write(
            &leaf_ext,
            "basicConstraints=critical,CA:FALSE\nkeyUsage=critical,digitalSignature\nextendedKeyUsage=serverAuth\nsubjectAltName=DNS:probe.test\n",
        )
        .unwrap();

        let status = Command::new("openssl")
            .args([
                "x509",
                "-req",
                "-in",
                leaf_csr.to_str().unwrap(),
                "-CA",
                ca_cert_pem.to_str().unwrap(),
                "-CAkey",
                ca_key_pem.to_str().unwrap(),
                "-CAcreateserial",
                "-out",
                leaf_cert_pem.to_str().unwrap(),
                "-days",
                "2",
                "-extfile",
                leaf_ext.to_str().unwrap(),
            ])
            .status()
            .expect("openssl x509 sign leaf");
        assert!(status.success(), "openssl x509 sign leaf failed");

        let status = Command::new("openssl")
            .args([
                "x509",
                "-in",
                ca_cert_pem.to_str().unwrap(),
                "-outform",
                "DER",
                "-out",
                ca_cert_der_path.to_str().unwrap(),
            ])
            .status()
            .expect("openssl x509 ca der");
        assert!(status.success(), "openssl x509 ca der failed");

        let status = Command::new("openssl")
            .args([
                "x509",
                "-in",
                leaf_cert_pem.to_str().unwrap(),
                "-outform",
                "DER",
                "-out",
                leaf_cert_der_path.to_str().unwrap(),
            ])
            .status()
            .expect("openssl x509 leaf der");
        assert!(status.success(), "openssl x509 leaf der failed");

        let status = Command::new("openssl")
            .args([
                "pkcs8",
                "-topk8",
                "-nocrypt",
                "-in",
                leaf_key_pem.to_str().unwrap(),
                "-outform",
                "DER",
                "-out",
                leaf_key_der_path.to_str().unwrap(),
            ])
            .status()
            .expect("openssl pkcs8");
        assert!(status.success(), "openssl pkcs8 failed");

        TestTlsMaterial {
            ca_cert_der: std::fs::read(ca_cert_der_path).unwrap(),
            leaf_cert_der: std::fs::read(leaf_cert_der_path).unwrap(),
            leaf_key_der: std::fs::read(leaf_key_der_path).unwrap(),
            _dir: dir,
        }
    }

    fn server_config(material: &TestTlsMaterial) -> Arc<rustls::ServerConfig> {
        let _ = rustls::crypto::ring::default_provider().install_default();
        let cert = CertificateDer::from(material.leaf_cert_der.clone());
        let key = PrivateKeyDer::Pkcs8(PrivatePkcs8KeyDer::from(material.leaf_key_der.clone()));
        let cfg = rustls::ServerConfig::builder()
            .with_no_client_auth()
            .with_single_cert(vec![cert], key)
            .unwrap();
        Arc::new(cfg)
    }

    fn read_http_head(stream: &mut impl Read) -> Vec<u8> {
        let mut buf = Vec::with_capacity(1024);
        let mut byte = [0u8; 256];
        while !buf.windows(4).any(|w| w == b"\r\n\r\n") && buf.len() < 8192 {
            match stream.read(&mut byte) {
                Ok(0) | Err(_) => break,
                Ok(n) => buf.extend_from_slice(&byte[..n]),
            }
        }
        buf
    }

    fn spawn_raw_connect_proxy(reply: &'static str, hold: Option<Duration>) -> SocketAddr {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        std::thread::spawn(move || {
            if let Ok((mut sock, _)) = listener.accept() {
                let _ = read_http_head(&mut sock);
                let _ = sock.write_all(reply.as_bytes());
                let _ = sock.flush();
                if let Some(d) = hold {
                    std::thread::sleep(d);
                }
            }
        });
        addr
    }

    fn spawn_tls_connect_proxy(
        tls: Arc<rustls::ServerConfig>,
        http_response: &'static str,
    ) -> SocketAddr {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        std::thread::spawn(move || {
            if let Ok((mut sock, _)) = listener.accept() {
                let _ = read_http_head(&mut sock);
                let _ = sock.write_all(b"HTTP/1.1 200 Connection Established\r\n\r\n");
                let _ = sock.flush();
                let Ok(conn) = rustls::ServerConnection::new(tls) else {
                    return;
                };
                let mut stream = rustls::StreamOwned::new(conn, sock);
                let _ = read_http_head(&mut stream);
                let _ = stream.write_all(http_response.as_bytes());
                let _ = stream.flush();
            }
        });
        addr
    }

    #[tokio::test]
    async fn dead_tunnel_after_connect_200_fails() {
        let proxy = spawn_raw_connect_proxy("HTTP/1.1 200 Connection Established\r\n\r\n", None);
        let err = HttpHealthProber::new()
            .probe(
                proxy,
                "https://probe.test/generate_204".into(),
                Duration::from_secs(5),
            )
            .await
            .unwrap_err();
        assert!(!err.is_empty());
    }

    #[tokio::test]
    async fn timeout_after_connect_200_reports_timed_out() {
        let proxy = spawn_raw_connect_proxy(
            "HTTP/1.1 200 Connection Established\r\n\r\n",
            Some(Duration::from_secs(2)),
        );
        let err = HttpHealthProber::new()
            .probe(
                proxy,
                "https://probe.test/generate_204".into(),
                Duration::from_millis(250),
            )
            .await
            .unwrap_err();
        assert!(err.contains("timed out"), "{err}");
    }

    #[tokio::test]
    async fn untrusted_tls_certificate_fails() {
        let material = generate_test_tls_material();
        let proxy = spawn_tls_connect_proxy(
            server_config(&material),
            "HTTP/1.1 204 No Content\r\nConnection: close\r\n\r\n",
        );
        let err = HttpHealthProber::new()
            .probe(
                proxy,
                "https://probe.test/generate_204".into(),
                Duration::from_secs(5),
            )
            .await
            .unwrap_err();
        assert!(!err.is_empty());
    }

    #[tokio::test]
    async fn redirected_connect_and_interim_100_fail() {
        let redirect = spawn_raw_connect_proxy(
            "HTTP/1.1 302 Found\r\nLocation: https://example.com/\r\nContent-Length: 0\r\n\r\n",
            None,
        );
        assert!(
            HttpHealthProber::new()
                .probe(
                    redirect,
                    "https://probe.test/generate_204".into(),
                    Duration::from_secs(5),
                )
                .await
                .is_err()
        );

        let interim = spawn_raw_connect_proxy(
            "HTTP/1.1 100 Continue\r\n\r\n",
            Some(Duration::from_millis(300)),
        );
        assert!(
            HttpHealthProber::new()
                .probe(
                    interim,
                    "https://probe.test/generate_204".into(),
                    Duration::from_millis(250),
                )
                .await
                .is_err()
        );
    }

    #[tokio::test]
    async fn upstream_status_inside_verified_tls_tunnel() {
        let material = generate_test_tls_material();
        let tls = server_config(&material);
        let prober = HttpHealthProber::with_root_cert_der(material.ca_cert_der.clone());

        let proxy_502 = spawn_tls_connect_proxy(
            Arc::clone(&tls),
            "HTTP/1.1 502 Bad Gateway\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
        );
        let err = prober
            .probe(
                proxy_502,
                "https://probe.test/generate_204".into(),
                Duration::from_secs(5),
            )
            .await
            .unwrap_err();
        assert!(err.contains("502"), "{err}");

        let proxy_204 = spawn_tls_connect_proxy(
            Arc::clone(&tls),
            "HTTP/1.1 204 No Content\r\nConnection: close\r\n\r\n",
        );
        assert_eq!(
            prober
                .probe(
                    proxy_204,
                    "https://probe.test/generate_204".into(),
                    Duration::from_secs(5),
                )
                .await,
            Ok(())
        );

        let proxy_302 = spawn_tls_connect_proxy(
            tls,
            "HTTP/1.1 302 Found\r\nLocation: https://127.0.0.1:1/never\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
        );
        assert_eq!(
            prober
                .probe(
                    proxy_302,
                    "https://probe.test/generate_204".into(),
                    Duration::from_secs(5),
                )
                .await,
            Ok(())
        );
    }

    #[tokio::test]
    async fn invalid_urls_fail_before_dialing() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        drop(listener);
        let prober = HttpHealthProber::new();
        for bad in [
            "https://user:pass@example.com/",
            "https://[::1]extra/path",
            "https://example.com/path#frag",
        ] {
            let err = prober
                .probe(addr, bad.into(), Duration::from_secs(5))
                .await
                .unwrap_err();
            assert!(err.contains("invalid test URL"), "{bad}: {err}");
        }
    }
}
