//! A mail server and a human check of the tests' own, on 127.0.0.1.

use std::time::Duration;

use libretrv_store::{Actor, SiteSetting, Store};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender, unbounded_channel};

/// A mail that arrived.
#[derive(Debug)]
pub struct Arrived {
    pub to: String,
    /// Its headers and text.
    pub text: String,
}

impl Arrived {
    /// The code it carries, if any.
    pub fn code(&self) -> Option<&str> {
        let (_, rest) = self.text.split_once("code is ")?;
        rest.get(..6)
    }

    /// The mail as it reads, its long lines whole again.
    pub fn words(&self) -> String {
        self.text.replace("=\r\n", "").replace("=3D", "=")
    }

    /// The key of the link it carries that sets a new password, if any.
    pub fn key(&self) -> Option<String> {
        self.key_at("/reset#")
    }

    /// The key of the link it carries to `place`, if any.
    pub fn key_at(&self, place: &str) -> Option<String> {
        let words = self.words();
        let (_, rest) = words.split_once(place)?;
        Some(rest.get(..64)?.to_owned())
    }
}

/// A mail server that takes everything.
pub struct MailSink {
    pub port: u16,
    mails: UnboundedReceiver<Arrived>,
}

impl MailSink {
    pub async fn start() -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let (arrived, mails) = unbounded_channel();
        tokio::spawn(async move {
            while let Ok((stream, _)) = listener.accept().await {
                tokio::spawn(take(stream, arrived.clone()));
            }
        });
        Self { port, mails }
    }

    /// The next mail, within ten seconds.
    pub async fn next(&mut self) -> Arrived {
        let next = tokio::time::timeout(Duration::from_secs(10), self.mails.recv());
        next.await.expect("a mail in time").unwrap()
    }

    /// Whether no other mail has come.
    pub fn is_quiet(&mut self) -> bool {
        self.mails.try_recv().is_err()
    }

    /// Sets it as `store`'s mail server, proven.
    pub fn prove(port: u16, store: &mut Store) {
        let relay = serde_json::json!({
            "host": "127.0.0.1", "port": port, "security": "none", "username": null,
            "from": "no-reply@example.org",
        });
        let settings = [
            (SiteSetting::MailServer, Some(relay.to_string())),
            (SiteSetting::MailProven, Some("1".to_owned())),
        ];
        for (setting, value) in &settings {
            let one = [(*setting, value.as_deref())];
            let mut site = store.moderation();
            site.set_site_settings(Actor::server(), &one).unwrap();
        }
    }
}

async fn take(stream: TcpStream, arrived: UnboundedSender<Arrived>) {
    let mut stream = BufReader::new(stream);
    let (mut line, mut to, mut text) = (String::new(), String::new(), None::<String>);
    let mut say = "220 sink\r\n";
    loop {
        if stream.write_all(say.as_bytes()).await.is_err() {
            return;
        }
        line.clear();
        if stream.read_line(&mut line).await.unwrap_or(0) == 0 {
            return;
        }
        say = match (&mut text, line.trim_end()) {
            (Some(_), ".") => {
                let text = text.take().unwrap();
                let _ = arrived.send(Arrived {
                    to: std::mem::take(&mut to),
                    text,
                });
                "250 taken\r\n"
            }
            (Some(text), _) => {
                text.push_str(&line);
                ""
            }
            (None, "DATA") => {
                text = Some(String::new());
                "354 go on\r\n"
            }
            (None, command) => {
                if let Some((_, rest)) = command.split_once("RCPT TO:<") {
                    rest.trim_end_matches('>').clone_into(&mut to);
                }
                "250 ok\r\n"
            }
        };
    }
}

/// The address of a human check that knows the secret "zq-secret" and takes for an answer "human",
/// given on the sign-up form of `host`, and "human-forgot", given on its `/forgot`.
pub async fn human_check(host: &'static str) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = format!("http://{}/siteverify", listener.local_addr().unwrap());
    tokio::spawn(async move {
        while let Ok((mut stream, _)) = listener.accept().await {
            let mut asked = String::new();
            let mut part = [0; 4096];
            while !asked.contains("response=") {
                let read = stream.read(&mut part).await.unwrap_or(0);
                if read == 0 {
                    break;
                }
                asked.push_str(&String::from_utf8_lossy(&part[..read]));
            }
            let answer = if !asked.contains("secret=zq-secret&") {
                r#"{"success":false,"error-codes":["invalid-input-secret"]}"#.to_owned()
            } else if asked.contains("response=human") {
                let forgot = asked.contains("response=human-forgot");
                let action = if forgot { "forgot" } else { "sign-up" };
                format!(r#"{{"success":true,"hostname":"{host}","action":"{action}"}}"#)
            } else {
                r#"{"success":false,"error-codes":["invalid-input-response"]}"#.to_owned()
            };
            let answer = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\
                 Connection: close\r\n\r\n{answer}",
                answer.len()
            );
            let _ = stream.write_all(answer.as_bytes()).await;
        }
    });
    address
}
