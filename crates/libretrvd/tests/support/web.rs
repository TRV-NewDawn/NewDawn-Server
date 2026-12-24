//! trvd's login endpoint as the client's login window and a browser speak to it.

use std::net::SocketAddr;

use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;

/// An answer: its status, headers (names in lower case) and body.
pub struct Answer {
    pub status: u16,
    pub headers: Vec<(String, String)>,
    pub body: String,
}

impl Answer {
    /// The header `name` (lower case), if any.
    pub fn header(&self, name: &str) -> Option<&str> {
        let found = self.headers.iter().find(|(key, _)| key == name);
        found.map(|(_, value)| value.as_str())
    }
}

/// Posts `body` form-encoded to `path`, as the client's login window does.
pub async fn post(addr: SocketAddr, path: &str, body: &str) -> Answer {
    post_with(addr, path, &[], body).await
}

/// [`post`] with `headers` too.
pub async fn post_with(
    addr: SocketAddr,
    path: &str,
    headers: &[(&str, &str)],
    body: &str,
) -> Answer {
    let request = format!(
        "POST {path} HTTP/1.1\r\nHost: {addr}\r\nContent-Type: application/x-www-form-urlencoded\r\n\
         Content-Length: {}\r\n{}\r\n{body}",
        body.len(),
        lines(headers)
    );
    exchange(addr, &request).await
}

/// Gets `path`, as a browser does.
pub async fn get(addr: SocketAddr, path: &str) -> Answer {
    get_with(addr, path, &[]).await
}

/// [`get`] with `headers` too.
pub async fn get_with(addr: SocketAddr, path: &str, headers: &[(&str, &str)]) -> Answer {
    let headers = lines(headers);
    let request = format!("GET {path} HTTP/1.1\r\nHost: {addr}\r\n{headers}\r\n");
    exchange(addr, &request).await
}

fn lines(headers: &[(&str, &str)]) -> String {
    let lines = headers
        .iter()
        .map(|(name, value)| format!("{name}: {value}\r\n"));
    lines.collect()
}

/// A browser on the account page: it keeps its cookie and says its forms are the page's own.
pub struct Browser {
    addr: SocketAddr,
    pub cookie: String,
}

impl Browser {
    pub fn new(addr: SocketAddr) -> Self {
        Self {
            addr,
            cookie: String::new(),
        }
    }

    /// A browser signed in as `login`, its password form-encoded.
    pub async fn signed_in(addr: SocketAddr, login: &str, password: &str) -> Self {
        let mut browser = Self::new(addr);
        let form = format!("login={login}&password={password}");
        let answer = browser.post("/signin", &form).await;
        assert_eq!(answer.status, 303, "{}", answer.body);
        browser
    }

    pub async fn get(&self, path: &str) -> Answer {
        get_with(self.addr, path, &[("Cookie", &self.cookie)]).await
    }

    /// Posts `body` as a form of the page's own.
    pub async fn post(&mut self, path: &str, body: &str) -> Answer {
        let headers = [
            ("Cookie", self.cookie.as_str()),
            ("Sec-Fetch-Site", "same-origin"),
        ];
        let answer = post_with(self.addr, path, &headers, body).await;
        if let Some(set) = answer.header("set-cookie") {
            self.cookie = set.split(';').next().unwrap().to_owned();
        }
        answer
    }

    /// Whether the page is a signed-in player's.
    pub async fn is_signed_in(&self) -> bool {
        self.get("/").await.body.contains("action=\"/signout\"")
    }

    /// What the page's forms carry back.
    pub async fn csrf(&self) -> String {
        let page = self.get("/").await.body;
        let (_, rest) = page.split_once("name=\"csrf\" value=\"").unwrap();
        rest.split('"').next().unwrap().to_owned()
    }

    /// Fills in the page's form `path` with `fields` and posts it.
    pub async fn submit(&mut self, path: &str, fields: &str) -> Answer {
        let csrf = self.csrf().await;
        self.post(path, &format!("csrf={csrf}&{fields}")).await
    }
}

async fn exchange(addr: SocketAddr, request: &str) -> Answer {
    let mut stream = TcpStream::connect(addr).await.unwrap();
    stream.write_all(request.as_bytes()).await.unwrap();
    let mut text = String::new();
    stream.read_to_string(&mut text).await.unwrap();
    let (head, body) = text.split_once("\r\n\r\n").unwrap();
    let mut lines = head.split("\r\n");
    let status = lines.next().unwrap()[9..12].parse().unwrap();
    let headers = lines
        .filter_map(|line| line.split_once(": "))
        .map(|(name, value)| (name.to_ascii_lowercase(), value.to_owned()))
        .collect();
    Answer {
        status,
        headers,
        body: body.to_owned(),
    }
}
