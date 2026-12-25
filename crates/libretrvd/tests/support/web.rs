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

/// What a browser asks of `path` before another site's request.
pub async fn options(addr: SocketAddr, path: &str) -> Answer {
    let request = format!("OPTIONS {path} HTTP/1.1\r\nHost: {addr}\r\n\r\n");
    exchange(addr, &request).await
}

fn lines(headers: &[(&str, &str)]) -> String {
    let lines = headers
        .iter()
        .map(|(name, value)| format!("{name}: {value}\r\n"));
    lines.collect()
}

/// A browser on the account page: it keeps its cookies and says its forms are the page's own.
pub struct Browser {
    addr: SocketAddr,
    pub cookie: String,
    /// The address the reverse proxy says it is from.
    pub from: &'static str,
}

impl Browser {
    pub fn new(addr: SocketAddr) -> Self {
        Self {
            addr,
            cookie: String::new(),
            from: "127.0.0.1",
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
        let headers = [
            ("Cookie", self.cookie.as_str()),
            ("X-Forwarded-For", self.from),
        ];
        get_with(self.addr, path, &headers).await
    }

    /// Posts `body` as a form of the page's own.
    pub async fn post(&mut self, path: &str, body: &str) -> Answer {
        let headers = [
            ("Cookie", self.cookie.as_str()),
            ("Sec-Fetch-Site", "same-origin"),
            ("X-Forwarded-For", self.from),
            (
                "User-Agent",
                "Mozilla/5.0 (X11; Linux x86_64) Firefox/140.0",
            ),
        ];
        let answer = post_with(self.addr, path, &headers, body).await;
        self.keep(&answer);
        answer
    }

    /// [`Browser::get`] that keeps the cookies which come with the page.
    pub async fn open(&mut self, path: &str) -> Answer {
        let answer = self.get(path).await;
        self.keep(&answer);
        answer
    }

    fn keep(&mut self, answer: &Answer) {
        for (_, set) in answer.headers.iter().filter(|(key, _)| key == "set-cookie") {
            let set = set.split(';').next().unwrap();
            let (name, _) = set.split_once('=').unwrap();
            let others = self.cookie.split("; ").filter(|held| {
                let held = held.split_once('=');
                held.is_some_and(|(held, _)| held != name)
            });
            self.cookie = others.chain([set]).collect::<Vec<_>>().join("; ");
        }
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
    let mut answer = Vec::new();
    stream.read_to_end(&mut answer).await.unwrap();
    let text = String::from_utf8_lossy(&answer);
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

/// The redirect address of [`asks`].
pub const BACK: &str = "https://app.example.org/back?from=trv";

/// A `code_verifier` and the `code_challenge` of it (RFC 7636, appendix B).
pub const VERIFIER: &str = "dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk";
pub const CHALLENGE: &str = "E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM";

/// What an app `client_id` sends a browser to the consent page with, for `scope` as a query has it.
pub fn asks(client_id: &str, scope: &str) -> String {
    format!(
        "response_type=code&client_id={client_id}&redirect_uri={}&scope={scope}&state=s%26t\
         &code_challenge={CHALLENGE}&code_challenge_method=S256",
        encoded(BACK)
    )
}

/// `text` as a form carries it.
pub fn encoded(text: &str) -> String {
    let byte = |b: u8| match b {
        b if b.is_ascii_alphanumeric() => char::from(b).to_string(),
        b => format!("%{b:02X}"),
    };
    text.bytes().map(byte).collect()
}

/// The value of `name` in the query of the address that `answer` leads to.
pub fn led_to(answer: &Answer, name: &str) -> Option<String> {
    let (_, query) = answer.header("location")?.split_once('?')?;
    let mut parts = query.split('&').filter_map(|part| part.split_once('='));
    let found = parts.find(|(key, _)| *key == name);
    found.map(|(_, value)| value.to_owned())
}

/// Allows `asked` ([`asks`]) in `browser`, with `ticked` ticked; the code it leads to.
pub async fn consent(browser: &mut Browser, asked: &str, ticked: &[&str]) -> String {
    let ticks: String = ticked
        .iter()
        .map(|scope| format!("&see_{scope}=1"))
        .collect();
    let form = format!("answer=allow{ticks}&request={}", encoded(asked));
    let answer = browser.submit("/oauth/authorize", &form).await;
    assert_eq!(answer.status, 303, "{}", answer.body);
    led_to(&answer, "code").unwrap()
}
