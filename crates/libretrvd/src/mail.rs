//! The mail trvd sends: the codes that prove an email address (`crate::web`), through the mail
//! server an admin set (`mail.set`).

use std::time::Duration;

use lettre::message::header::{HeaderName, HeaderValue};
use lettre::message::{Mailbox, MultiPart};
use lettre::transport::smtp::authentication::Credentials;
use lettre::transport::smtp::extension::ClientId;
use lettre::{Address, Message, SmtpTransport, Transport};
use libretrv_admin::MailSecurity;
use serde::{Deserialize, Serialize};
use zeroize::Zeroizing;

use crate::texts::{self, Html, Language, escape, say, t};

/// How long the mail server may take for each step.
const STEP: Duration = Duration::from_secs(10);

/// How long a mail may take in all, the look-up of the server's name included.
const LONGEST: Duration = Duration::from_secs(25);

/// Where the mail goes out, as the store keeps it (`SiteSetting::MailServer`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Relay {
    pub(crate) host: String,
    pub(crate) port: u16,
    pub(crate) security: MailSecurity,
    pub(crate) username: Option<String>,
    /// The address the mail is from.
    pub(crate) from: String,
}

/// A [`Relay`] with its password.
#[derive(Clone)]
pub(crate) struct Mailer {
    pub(crate) relay: Relay,
    pub(crate) password: Option<Zeroizing<String>>,
}

/// One mail.
pub(crate) struct Mail {
    /// What its frame speaks; its own texts are made in it.
    pub(crate) language: Language,
    pub(crate) to: String,
    /// What it is about, after the server's name in its subject.
    pub(crate) title: String,
    /// What comes before the code, a paragraph each.
    pub(crate) lines: Vec<String>,
    pub(crate) code: Option<String>,
    /// A button's words and where it leads.
    pub(crate) link: Option<(String, String)>,
    /// What to do when it was not the reader who asked.
    pub(crate) unasked: String,
    /// Where a mail the reader agreed to is ended, for good and at once.
    pub(crate) unsubscribe: Option<String>,
}

impl Mail {
    pub(crate) fn subject(&self, name: &str) -> String {
        texts::speak(self.language, || match &self.code {
            Some(code) => say!("mail.code_subject", name, code).into(),
            None => format!("{name}: {}", self.title),
        })
    }

    pub(crate) fn text(&self, name: &str, host: Option<&str>) -> String {
        texts::speak(self.language, || self.text_now(name, host))
    }

    fn html(&self, name: &str, host: Option<&str>) -> String {
        texts::speak(self.language, || self.html_now(name, host))
    }

    fn text_now(&self, name: &str, host: Option<&str>) -> String {
        let code = self.code.as_ref();
        let code = code.map(|code| {
            let code = say!("mail.your_code", code);
            format!("{}\n\n{}\n\n", &*code, t!("mail.code_lasts"))
        });
        let link = self.link.as_ref();
        let link = link.map(|(words, to)| format!("{}\n{to}\n\n", &*say!("mail.link_line", words)));
        let stop = self.unsubscribe.as_ref();
        let stop = stop.map(|to| {
            let words = t!("mail.stop");
            format!("\n\n{}\n{to}", &*say!("mail.link_line", words))
        });
        format!(
            "{}\n\n{}{}{}{}\n\n{}\n",
            self.lines.join("\n\n"),
            code.unwrap_or_default(),
            link.unwrap_or_default(),
            self.unasked,
            stop.unwrap_or_default(),
            foot(name, host),
        )
    }

    fn html_now(&self, name: &str, host: Option<&str>) -> String {
        let mut body = String::new();
        let mut line = |text: &str, ink: &str| {
            let text = escape(text);
            body.push_str(&format!(
                "<p style=\"margin:0 0 16px;color:{ink}\">\n{text}</p>\n"
            ));
        };
        self.lines.iter().for_each(|text| line(text, "#17261f"));
        if let Some(code) = &self.code {
            body.push_str(&format!(
                "<p style=\"margin:0 0 8px;padding:18px 12px;background:#fdf0cf;\n\
border-radius:6px;font-family:Consolas,Menlo,monospace;font-size:32px;\nline-height:38px;\
letter-spacing:6px;font-weight:bold;text-align:center\">{}</p>\n\
<p style=\"margin:0 0 20px;font-size:14px;color:#4d6057\">\n{}</p>\n",
                escape(code),
                t!("mail.code_lasts")
            ));
        }
        if let Some((words, to)) = &self.link {
            let to = escape(to);
            body.push_str(&format!(
                "<p style=\"margin:8px 0 16px\"><a href=\"{to}\" style=\"display:inline-block;\n\
padding:12px 24px;background:#174236;border-radius:6px;color:#ffffff;\nfont-weight:bold;\
text-decoration:none\">{}</a></p>\n\
<p style=\"margin:0 0 20px;font-size:14px;color:#4d6057\">\n\
{}\n<span style=\"word-break:break-all\">{to}</span></p>\n",
                escape(words),
                t!("mail.button")
            ));
        }
        body.push_str(&format!(
            "<p style=\"margin:0;color:#4d6057\">\n{}</p>",
            escape(&self.unasked)
        ));
        if let Some(to) = &self.unsubscribe {
            body.push_str(&format!(
                "\n<p style=\"margin:8px 0 0\"><a href=\"{}\" style=\"color:#174236\">{}</a></p>",
                escape(to),
                t!("mail.stop")
            ));
        }
        let lead = self.lines.first().map(String::as_str).unwrap_or_default();
        [
            ("{language}", self.language.tag().into()),
            ("{title}", escape(&capital(&self.title))),
            ("{lead}", escape(lead)),
            ("{name}", escape(name)),
            ("{foot}", escape(&foot(name, host))),
            ("{body}", Html::made(body)),
        ]
        .iter()
        .fold(
            include_str!("mail.html").to_owned(),
            |html, (hole, text)| html.replace(hole, text),
        )
    }
}

/// Who sent it and why it cannot be answered.
fn foot(name: &str, host: Option<&str>) -> String {
    match host {
        Some(host) => say!("mail.foot_at", name, host),
        None => say!("mail.foot", name),
    }
    .into()
}

fn capital(text: &str) -> String {
    let mut chars = text.chars();
    let first = chars.next().into_iter().flat_map(char::to_uppercase);
    first.chain(chars).collect()
}

impl Mailer {
    /// Sends `mail` as `name`, from the machine players know as `host`; else why not, in words
    /// for an admin.
    pub(crate) async fn send(
        &self,
        name: &str,
        host: Option<&str>,
        mail: Mail,
    ) -> Result<(), String> {
        let message = self.message(name, host, mail)?;
        let transport = self.transport(host)?;
        let server = format!("{}:{}", self.relay.host, self.relay.port);
        let sending = tokio::task::spawn_blocking(move || transport.send(&message));
        match tokio::time::timeout(LONGEST, sending).await {
            Ok(Ok(Ok(_))) => Ok(()),
            Ok(Ok(Err(error))) => Err(why(&server, &error)),
            Ok(Err(_)) => Err("the server failed; try again later".to_owned()),
            Err(_) => Err(format!("{server} did not answer in time")),
        }
    }

    /// Whether the mail server answers and takes the sign-in, without a mail; else why not.
    pub(crate) async fn check(&self, host: Option<&str>) -> Result<(), String> {
        let transport = self.transport(host)?;
        let server = format!("{}:{}", self.relay.host, self.relay.port);
        let asking = tokio::task::spawn_blocking(move || transport.test_connection());
        match tokio::time::timeout(LONGEST, asking).await {
            Ok(Ok(Ok(true))) => Ok(()),
            Ok(Ok(Ok(false))) => Err(format!("{server} answers, and takes no mail now")),
            Ok(Ok(Err(error))) => Err(why(&server, &error)),
            Ok(Err(_)) => Err("the check failed on the server itself".to_owned()),
            Err(_) => Err(format!("{server} did not answer in time")),
        }
    }

    fn message(&self, name: &str, host: Option<&str>, mail: Mail) -> Result<Message, String> {
        let address = |text: &str| {
            text.parse::<Address>()
                .map_err(|_| "that is not an email address".to_owned())
        };
        let from = Mailbox::new(Some(name.to_owned()), address(&self.relay.from)?);
        let mut id = [0u8; 16];
        crate::token::fill_random(&mut id).map_err(|error| error.to_string())?;
        let place = host.unwrap_or(&self.relay.host);
        let mut message = Message::builder();
        if let Some(to) = &mail.unsubscribe {
            let headers = [
                (
                    HeaderName::new_from_ascii_str("List-Unsubscribe"),
                    format!("<{to}>"),
                ),
                (
                    HeaderName::new_from_ascii_str("List-Unsubscribe-Post"),
                    "List-Unsubscribe=One-Click".to_owned(),
                ),
            ];
            for (header, value) in headers {
                let value = HeaderValue::dangerous_new_pre_encoded(header, value.clone(), value);
                message = message.raw_header(value);
            }
        }
        message
            .from(from)
            .to(Mailbox::new(None, address(&mail.to)?))
            .subject(mail.subject(name))
            .message_id(Some(format!("<{}@{place}>", hex::encode(id))))
            .multipart(MultiPart::alternative_plain_html(
                mail.text(name, host),
                mail.html(name, host),
            ))
            .map_err(|error| error.to_string())
    }

    fn transport(&self, host: Option<&str>) -> Result<SmtpTransport, String> {
        let Relay {
            host: server,
            port,
            security,
            username,
            ..
        } = &self.relay;
        let builder = match security {
            MailSecurity::Starttls => SmtpTransport::starttls_relay(server),
            MailSecurity::Tls => SmtpTransport::relay(server),
            MailSecurity::None => Ok(SmtpTransport::builder_dangerous(server)),
        };
        let mut builder = builder
            .map_err(|error| error.to_string())?
            .port(*port)
            .timeout(Some(STEP));
        if let Some(host) = host {
            builder = builder.hello_name(ClientId::Domain(host.to_owned()));
        }
        if let (Some(username), Some(password)) = (username, &self.password) {
            let password = password.as_str().to_owned();
            builder = builder.credentials(Credentials::new(username.clone(), password));
        }
        Ok(builder.build())
    }
}

fn why(server: &str, error: &lettre::transport::smtp::Error) -> String {
    use std::error::Error as _;
    let cause = error.source().map(ToString::to_string).unwrap_or_default();
    if error.status().is_some() {
        format!("{server} refused the mail: {error}")
    } else if error.is_tls() {
        format!("{server} has no safe connection to offer: {error}")
    } else if error.is_timeout() {
        format!("{server} did not answer in time")
    } else if cause.is_empty() {
        format!("cannot send through {server}: {error}")
    } else {
        format!("cannot reach {server}: {cause}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_mail_says_the_same_as_text_and_as_a_page() {
        let mail = Mail {
            language: Language::English,
            unsubscribe: None,
            to: "a@example.org".to_owned(),
            title: "sign in <now>".to_owned(),
            lines: vec!["One & two.".to_owned()],
            code: Some("012345".to_owned()),
            link: None,
            unasked: "Ignore it.".to_owned(),
        };
        let (text, html) = (mail.text("Zq", Some("zq.example")), mail.html("Zq", None));
        assert!(text.contains("One & two.") && text.contains("012345"));
        assert!(text.contains("Sent by Zq (zq.example)"));
        for part in [
            "Sign in &lt;now&gt;",
            "One &amp; two.",
            ">012345<",
            "Ignore it.",
        ] {
            assert!(html.contains(part), "{part}");
        }
        assert!(!html.contains("{title}") && !html.contains("http"));
        assert_eq!(mail.subject("Zq"), "Zq: your code is 012345");

        let mail = Mail {
            language: Language::English,
            code: None,
            link: Some((
                "Go <on>".to_owned(),
                "https://zq.example/reset#0a".to_owned(),
            )),
            ..mail
        };
        let (text, html) = (mail.text("Zq", None), mail.html("Zq", None));
        assert!(text.contains("https://zq.example/reset#0a\n"));
        assert!(
            html.contains("href=\"https://zq.example/reset#0a\"") && html.contains("Go &lt;on&gt;")
        );
        assert_eq!(mail.subject("Zq"), "Zq: sign in <now>");
        assert!(!text.contains(t!("mail.stop")) && !html.contains(t!("mail.stop")));
    }

    #[test]
    fn news_says_how_to_end_it() {
        let relay = Relay {
            host: "mail.example".to_owned(),
            port: 25,
            security: MailSecurity::None,
            username: None,
            from: "no-reply@example.org".to_owned(),
        };
        let mailer = Mailer {
            relay,
            password: None,
        };
        let stop = format!("https://zq.example/unsubscribe?key={}", "a1".repeat(32));
        let mail = Mail {
            language: Language::English,
            unsubscribe: Some(stop.clone()),
            to: "a@example.org".to_owned(),
            title: "news".to_owned(),
            lines: vec!["One.".to_owned()],
            code: None,
            link: None,
            unasked: "You agreed.".to_owned(),
        };
        assert!(mail.text("Zq", None).contains(&stop));
        assert!(mail.html("Zq", None).contains(&*escape(&stop)));
        let message = mailer.message("Zq", None, mail).unwrap().formatted();
        let message = String::from_utf8(message).unwrap();
        assert!(message.contains(&format!("List-Unsubscribe: <{stop}>\r\n")));
        assert!(message.contains("List-Unsubscribe-Post: List-Unsubscribe=One-Click\r\n"));
    }
}
