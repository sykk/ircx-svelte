//! Reconnecting after the server drops us, against a tiny fake TCP server.

use std::time::Duration;

use chat_core::{Core, CoreEvent, NetworkForm, NetworkSettings, Status};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::{TcpListener, TcpStream};

/// Accepts one client, reads until USER, welcomes it, and returns the stream
/// plus every line the client sent.
async fn accept_and_register(listener: &TcpListener) -> (TcpStream, Vec<String>) {
    let (stream, _) = tokio::time::timeout(Duration::from_secs(5), listener.accept())
        .await
        .expect("client didn't connect")
        .unwrap();
    let mut reader = BufReader::new(stream);
    let mut seen = Vec::new();
    loop {
        let mut line = String::new();
        reader.read_line(&mut line).await.unwrap();
        let line = line.trim_end().to_owned();
        let done = line.starts_with("USER");
        seen.push(line);
        if done {
            break;
        }
    }
    let mut stream = reader.into_inner();
    stream
        .write_all(b":srv 001 tester :Welcome\r\n")
        .await
        .unwrap();
    (stream, seen)
}

#[tokio::test]
async fn reconnects_and_rejoins_after_the_connection_drops() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();

    let core = Core::in_memory();
    let mut events = core.subscribe();
    let mut settings = NetworkSettings::new("127.0.0.1", port, false, "tester");
    settings.channels = vec!["#keep".into()];
    let id = core
        .add_network(NetworkForm {
            settings,
            sasl_password: None,
            server_password: None,
        })
        .await
        .unwrap()
        .id;

    // First connection: registers, joins, then the server hangs up.
    let (stream, _) = accept_and_register(&listener).await;
    drop(stream);

    // The core announces a reconnect...
    let delay = loop {
        let ev = tokio::time::timeout(Duration::from_secs(5), events.recv())
            .await
            .unwrap()
            .unwrap();
        if let CoreEvent::Status {
            network,
            status:
                Status::Reconnecting {
                    attempt: 1,
                    delay_ms,
                },
        } = ev
        {
            assert_eq!(network, id);
            break delay_ms;
        }
    };
    assert!(
        (1000..1300).contains(&delay),
        "first retry after ~1s, got {delay}ms"
    );

    // ...and comes back, rejoining the channel.
    let (mut stream, _) = accept_and_register(&listener).await;
    let mut reader = BufReader::new(&mut stream);
    let mut line = String::new();
    reader.read_line(&mut line).await.unwrap();
    assert_eq!(line.trim_end(), "JOIN #keep");

    // Disconnecting stops further reconnects.
    core.disconnect(id, None).unwrap();
    let ended = tokio::time::timeout(Duration::from_secs(8), async {
        loop {
            if let Ok(CoreEvent::Status {
                status: Status::Disconnected { .. },
                ..
            }) = events.recv().await
            {
                // Make sure no Reconnecting follows.
                match tokio::time::timeout(Duration::from_millis(1500), events.recv()).await {
                    Ok(Ok(CoreEvent::Status {
                        status: Status::Reconnecting { .. },
                        ..
                    })) => panic!("reconnected after disconnect"),
                    _ => return,
                }
            }
        }
    })
    .await;
    assert!(ended.is_ok(), "never disconnected");
}
