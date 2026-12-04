//! Fake control-server tests of `TControlThread` authentication, framing and demultiplexing.

use super::*;
use tokio::{
    io::{AsyncBufReadExt, AsyncWriteExt, BufReader},
    net::{TcpListener, TcpStream},
};

type TestResult = Result<(), Box<dyn std::error::Error + Send + Sync>>;

async fn command(reader: &mut BufReader<TcpStream>) -> Result<String, std::io::Error> {
    let mut line = String::new();
    reader.read_line(&mut line).await?;
    Ok(line.trim_end_matches("\r\n").to_owned())
}

async fn reply(reader: &mut BufReader<TcpStream>, text: &str) -> Result<(), std::io::Error> {
    reader.get_mut().write_all(text.as_bytes()).await
}

fn no_auth(address: SocketAddr) -> ControlConfig {
    let mut config = ControlConfig::cookie(address, PathBuf::new());
    config.authentication = Authentication::None;
    config.timeout = Duration::from_secs(2);
    config
}

async fn null_handshake(reader: &mut BufReader<TcpStream>) -> TestResult {
    assert_eq!(command(reader).await?, "PROTOCOLINFO 1");
    reply(
        reader,
        "250-PROTOCOLINFO 1\r\n250-AUTH METHODS=NULL\r\n250-VERSION Tor=\"0.4.8.13\"\r\n250 OK\r\n",
    )
    .await?;
    assert_eq!(command(reader).await?, "AUTHENTICATE");
    reply(reader, "250 OK\r\n").await?;
    for expected in ["TAKEOWNERSHIP", "RESETCONF __OwningControllerProcess"] {
        assert_eq!(command(reader).await?, expected);
        reply(reader, "250 OK\r\n").await?;
    }
    assert_eq!(
        command(reader).await?,
        "SETEVENTS BW CIRC CIRC_MINOR STREAM STATUS_CLIENT"
    );
    reply(reader, "250 OK\r\n").await?;
    Ok(())
}

#[tokio::test]
async fn safecookie_and_owning_connection() -> TestResult {
    let cookie = [0x42; 32];
    let cookie_path = PathBuf::from(format!(
        "/tmp/opencode/tcp-cookie-{}-{}",
        std::process::id(),
        rand::random::<u64>()
    ));
    tokio::fs::write(&cookie_path, cookie).await?;
    let listener = TcpListener::bind("127.0.0.1:0").await?;
    let config = ControlConfig::cookie(listener.local_addr()?, cookie_path.clone());
    let server = tokio::spawn(async move {
        let (stream, _) = listener.accept().await?;
        let mut reader = BufReader::new(stream);
        assert_eq!(command(&mut reader).await?, "PROTOCOLINFO 1");
        // A server-advertised path must never override the caller's profile path.
        reply(&mut reader, "250-PROTOCOLINFO 1\r\n250-AUTH METHODS=COOKIE,SAFECOOKIE COOKIEFILE=\"/not/the/profile/cookie\"\r\n250 OK\r\n").await?;
        let challenge = command(&mut reader).await?;
        let nonce = challenge
            .strip_prefix("AUTHCHALLENGE SAFECOOKIE ")
            .ok_or("missing challenge")?;
        let client_nonce = decode_nonce(nonce)?;
        let server_nonce = [0x24; 32];
        let server_hash = authentication_mac(SERVER_KEY, &cookie, &client_nonce, &server_nonce)?
            .finalize()
            .into_bytes();
        reply(
            &mut reader,
            &format!(
                "250 AUTHCHALLENGE SERVERHASH={} SERVERNONCE={}\r\n",
                hex::encode(server_hash),
                hex::encode(server_nonce)
            ),
        )
        .await?;
        let expected = authentication_mac(CLIENT_KEY, &cookie, &client_nonce, &server_nonce)?
            .finalize()
            .into_bytes();
        assert_eq!(
            command(&mut reader).await?,
            format!("AUTHENTICATE {}", hex::encode(expected))
        );
        reply(&mut reader, "250 OK\r\n").await?;
        for expected in [
            "TAKEOWNERSHIP",
            "RESETCONF __OwningControllerProcess",
            "SETEVENTS BW CIRC CIRC_MINOR STREAM STATUS_CLIENT",
            "GETINFO version",
        ] {
            assert_eq!(command(&mut reader).await?, expected);
            reply(
                &mut reader,
                if expected == "GETINFO version" {
                    "650 BW 15 25\r\n250-version=0.4.8.13\r\n250 OK\r\n"
                } else {
                    "250 OK\r\n"
                },
            )
            .await?;
        }
        // Dropping every handle closes the owning connection.
        assert!(command(&mut reader).await?.is_empty());
        Ok::<(), Box<dyn std::error::Error + Send + Sync>>(())
    });
    let (handle, mut events) = ControlClient::connect(config, Arc::new(|| {})).await?;
    assert_eq!(events.recv().await, Some(Event::Connected));
    let response = handle.command("GETINFO version").await?;
    assert_eq!(response.lines[0].text, "version=0.4.8.13");
    assert!(handle.updates().borrow().bandwidth.is_some());
    assert!(handle.cookie_identity().is_some());
    drop(handle);
    server.await??;
    tokio::fs::remove_file(cookie_path).await?;
    Ok(())
}

#[tokio::test]
async fn rejects_spoofed_serverhash_and_downgrades() -> TestResult {
    for methods in ["SAFECOOKIE", "COOKIE,NULL"] {
        let cookie_path = PathBuf::from(format!(
            "/tmp/opencode/tcp-cookie-{}",
            rand::random::<u64>()
        ));
        tokio::fs::write(&cookie_path, [9; 32]).await?;
        let listener = TcpListener::bind("127.0.0.1:0").await?;
        let config = ControlConfig::cookie(listener.local_addr()?, cookie_path.clone());
        let server = tokio::spawn(async move {
            let (stream, _) = listener.accept().await?;
            let mut reader = BufReader::new(stream);
            assert_eq!(command(&mut reader).await?, "PROTOCOLINFO 1");
            reply(
                &mut reader,
                &format!("250-AUTH METHODS={methods}\r\n250 OK\r\n"),
            )
            .await?;
            if methods == "SAFECOOKIE" {
                assert!(
                    command(&mut reader)
                        .await?
                        .starts_with("AUTHCHALLENGE SAFECOOKIE ")
                );
                reply(
                    &mut reader,
                    &format!(
                        "250 AUTHCHALLENGE SERVERHASH={} SERVERNONCE={}\r\n",
                        "00".repeat(32),
                        "11".repeat(32)
                    ),
                )
                .await?;
            }
            assert!(
                command(&mut reader).await?.is_empty(),
                "must not send AUTHENTICATE to unverified server"
            );
            Ok::<(), Box<dyn std::error::Error + Send + Sync>>(())
        });
        let result = ControlClient::connect(config, Arc::new(|| {})).await;
        assert!(matches!(
            result,
            Err(ControlError::ServerAuthenticationFailed | ControlError::AuthenticationUnavailable)
        ));
        server.await??;
        tokio::fs::remove_file(cookie_path).await?;
    }
    Ok(())
}

#[tokio::test]
async fn password_quoting_and_auth_failure() -> TestResult {
    let password = "clear \" password\\\r\n";
    let listener = TcpListener::bind("127.0.0.1:0").await?;
    let mut config = no_auth(listener.local_addr()?);
    config.authentication = Authentication::Password(password.to_owned());
    let server = tokio::spawn(async move {
        let (stream, _) = listener.accept().await?;
        let mut reader = BufReader::new(stream);
        assert_eq!(command(&mut reader).await?, "PROTOCOLINFO 1");
        reply(&mut reader, "250-AUTH METHODS=HASHEDPASSWORD\r\n250 OK\r\n").await?;
        assert_eq!(
            codec::words(&command(&mut reader).await?)?,
            vec!["AUTHENTICATE", password]
        );
        reply(&mut reader, "515 Authentication failed\r\n").await?;
        Ok::<(), Box<dyn std::error::Error + Send + Sync>>(())
    });
    assert!(matches!(
        ControlClient::connect(config, Arc::new(|| {})).await,
        Err(ControlError::Rejected(515))
    ));
    server.await??;
    Ok(())
}

#[tokio::test]
async fn newnym_rate_gate_is_shared_by_clones() -> TestResult {
    let listener = TcpListener::bind("127.0.0.1:0").await?;
    let config = no_auth(listener.local_addr()?);
    let server = tokio::spawn(async move {
        let (stream, _) = listener.accept().await?;
        let mut reader = BufReader::new(stream);
        null_handshake(&mut reader).await?;
        assert_eq!(command(&mut reader).await?, "SIGNAL NEWNYM");
        reply(&mut reader, "250 OK\r\n").await?;
        assert!(command(&mut reader).await?.is_empty());
        Ok::<(), Box<dyn std::error::Error + Send + Sync>>(())
    });
    let (handle, _events) = ControlClient::connect(config, Arc::new(|| {})).await?;
    handle.new_identity().await?;
    assert!(matches!(
        handle.clone().new_identity().await,
        Err(ControlError::RateLimited(_))
    ));
    assert!(matches!(
        handle.command("GETINFO version\r\nSIGNAL HALT").await,
        Err(ControlError::InvalidCommand)
    ));
    drop(handle);
    server.await??;
    Ok(())
}

#[tokio::test]
async fn serial_requests_interleaved_events_and_snapshot() -> TestResult {
    let listener = TcpListener::bind("127.0.0.1:0").await?;
    let config = no_auth(listener.local_addr()?);
    let server = tokio::spawn(async move {
        let (stream, _) = listener.accept().await?;
        let mut reader = BufReader::new(stream);
        null_handshake(&mut reader).await?;
        for _ in 0..2 {
            let request = command(&mut reader).await?;
            assert!(request.starts_with("GETINFO "));
            let key = &request[8..];
            reply(&mut reader, &format!("250-{key}=answer-{key}\r\n650 STREAM 12 NEW 0 example.invalid:443 SOURCE_ADDR=127.0.0.1:4123 PURPOSE=USER CLIENT_PROTOCOL=SOCKS5\r\n250 OK\r\n")).await?;
        }
        assert_eq!(
            command(&mut reader).await?,
            "GETINFO circuit-status stream-status"
        );
        reply(&mut reader, "250+circuit-status=\r\n4 BUILT $AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA~a PURPOSE=GENERAL\r\n.\r\n650 BW 123 456\r\n250+stream-status=\r\n12 SUCCEEDED 4 example.invalid:443\r\n.\r\n250 OK\r\n").await?;
        assert!(command(&mut reader).await?.is_empty());
        Ok::<(), Box<dyn std::error::Error + Send + Sync>>(())
    });
    let (handle, mut events) = ControlClient::connect(config, Arc::new(|| {})).await?;
    let (first, second) = tokio::join!(
        handle.command("GETINFO version"),
        handle.command("GETINFO address")
    );
    assert_eq!(first?.lines[0].text, "version=answer-version");
    assert_eq!(second?.lines[0].text, "address=answer-address");
    let snapshot = handle.snapshot().await?;
    assert!(snapshot.circuit_status.starts_with("4 BUILT"));
    assert!(snapshot.stream_status.starts_with("12 SUCCEEDED"));
    assert_eq!(events.recv().await, Some(Event::Connected));
    assert!(matches!(events.recv().await, Some(Event::Tor(_))));
    drop(handle);
    server.await??;
    Ok(())
}

#[tokio::test]
async fn request_timeout_closes_connection_instead_of_reusing_reply() -> TestResult {
    let listener = TcpListener::bind("127.0.0.1:0").await?;
    let mut config = no_auth(listener.local_addr()?);
    config.timeout = Duration::from_millis(100);
    let server = tokio::spawn(async move {
        let (stream, _) = listener.accept().await?;
        let mut reader = BufReader::new(stream);
        null_handshake(&mut reader).await?;
        assert_eq!(command(&mut reader).await?, "GETINFO version");
        assert!(command(&mut reader).await?.is_empty());
        Ok::<(), Box<dyn std::error::Error + Send + Sync>>(())
    });
    let (handle, _events) = ControlClient::connect(config, Arc::new(|| {})).await?;
    assert!(matches!(
        handle.command("GETINFO version").await,
        Err(ControlError::Disconnected)
    ));
    server.await??;
    assert!(matches!(
        handle.command("GETINFO address").await,
        Err(ControlError::Disconnected)
    ));
    Ok(())
}

#[test]
fn logs_drop_oldest_and_discrete_overflow_requests_resync() -> TestResult {
    let (events, _receiver) = mpsc::channel(1);
    let (updates, receiver) = watch::channel(ControlUpdates::default());
    let delivery = Delivery {
        events,
        updates,
        logs: Arc::new(Mutex::new(VecDeque::new())),
        waker: Arc::new(|| {}),
    };
    for i in 0..LOG_CAPACITY + 3 {
        delivery.tor(&Reply {
            code: 650,
            lines: vec![codec::ReplyLine {
                text: format!("NOTICE log-{i}"),
                data: None,
            }],
        })?;
    }
    assert!(receiver.borrow().resync_needed);
    let logs = delivery.logs.lock().map_err(|_| "poisoned logs")?;
    assert_eq!(logs.len(), LOG_CAPACITY);
    // Inspect typed event's Debug solely in tests; no production log can expose auth.
    assert!(format!("{:?}", logs.front()).contains("log-3"));
    Ok(())
}

#[tokio::test]
async fn stale_wrong_size_cookies_and_remote_addresses_rejected() -> TestResult {
    let path = PathBuf::from(format!(
        "/tmp/opencode/tcp-cookie-{}",
        rand::random::<u64>()
    ));
    let mut config = ControlConfig::cookie("127.0.0.1:9051".parse()?, path.clone());
    tokio::fs::write(&path, [1; 31]).await?;
    assert!(matches!(
        read_cookie(&path, &config).await,
        Err(ControlError::InvalidCookie)
    ));
    tokio::fs::write(&path, [1; 32]).await?;
    let (_, identity) = read_cookie(&path, &config).await?;
    config.previous_cookie = Some(identity);
    assert!(matches!(
        read_cookie(&path, &config).await,
        Err(ControlError::InvalidCookie)
    ));
    tokio::fs::remove_file(path).await?;
    config.address = "192.0.2.1:9051".parse()?;
    assert!(matches!(
        ControlClient::connect(config, Arc::new(|| {})).await,
        Err(ControlError::NonLoopback)
    ));
    Ok(())
}
