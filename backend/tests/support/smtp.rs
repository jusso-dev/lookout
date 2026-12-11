//! A tiny in-process SMTP sink for tests: accepts any mail on loopback
//! (no TLS, no auth) and keeps the raw messages. Optionally answers `RCPT`
//! with a fixed error code.

use std::net::SocketAddr;
use std::sync::{Arc, Mutex};

use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::TcpListener;

#[derive(Clone)]
pub struct SmtpSink {
    pub addr: SocketAddr,
    messages: Arc<Mutex<Vec<String>>>,
}

impl SmtpSink {
    /// `reject_rcpt`: reply to RCPT TO with this code instead of 250.
    pub async fn start(reject_rcpt: Option<u16>) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let messages = Arc::new(Mutex::new(Vec::new()));
        let store = messages.clone();
        tokio::spawn(async move {
            while let Ok((socket, _)) = listener.accept().await {
                let store = store.clone();
                tokio::spawn(async move {
                    let (read, mut write) = socket.into_split();
                    let mut lines = BufReader::new(read).lines();
                    write.write_all(b"220 sink ESMTP\r\n").await.ok();
                    let mut data: Option<String> = None;
                    while let Ok(Some(line)) = lines.next_line().await {
                        if let Some(body) = data.as_mut() {
                            if line == "." {
                                store.lock().unwrap().push(std::mem::take(body));
                                data = None;
                                write.write_all(b"250 queued\r\n").await.ok();
                            } else {
                                body.push_str(&line);
                                body.push_str("\r\n");
                            }
                            continue;
                        }
                        let verb = line.get(..4).unwrap_or_default().to_ascii_uppercase();
                        let reply: String = match verb.as_str() {
                            "EHLO" => "250-sink\r\n250 8BITMIME\r\n".into(),
                            "HELO" | "MAIL" | "RSET" | "NOOP" => "250 ok\r\n".into(),
                            "RCPT" => match reject_rcpt {
                                Some(code) => format!("{code} no\r\n"),
                                None => "250 ok\r\n".into(),
                            },
                            "DATA" => {
                                data = Some(String::new());
                                "354 go\r\n".into()
                            }
                            "QUIT" => {
                                write.write_all(b"221 bye\r\n").await.ok();
                                break;
                            }
                            _ => "502 no\r\n".into(),
                        };
                        write.write_all(reply.as_bytes()).await.ok();
                    }
                });
            }
        });
        Self { addr, messages }
    }

    pub fn url(&self) -> String {
        format!("smtp://{}", self.addr)
    }

    pub fn messages(&self) -> Vec<String> {
        self.messages.lock().unwrap().clone()
    }
}
