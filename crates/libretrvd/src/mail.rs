//! The mail trvd sends: the codes that prove an email address (`crate::web`), through the mail
//! server an admin set (`mail.set`).

use std::time::Duration;

use lettre::message::Mailbox;
use lettre::message::header::ContentType;
use lettre::transport::smtp::authentication::Credentials;
use lettre::transport::smtp::extension::ClientId;
use lettre::{Address, Message, SmtpTransport, Transport};
use libretrv_admin::MailSecurity;
use serde::{Deserialize, Serialize};
use zeroize::Zeroizing;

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
    pub(crate) to: String,
    pub(crate) subject: String,
    pub(crate) text: String,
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

    fn message(&self, name: &str, host: Option<&str>, mail: Mail) -> Result<Message, String> {
        let address = |text: &str| {
            text.parse::<Address>()
                .map_err(|_| "that is not an email address".to_owned())
        };
        let from = Mailbox::new(Some(name.to_owned()), address(&self.relay.from)?);
        let mut id = [0u8; 16];
        crate::token::fill_random(&mut id).map_err(|error| error.to_string())?;
        let place = host.unwrap_or(&self.relay.host);
        Message::builder()
            .from(from)
            .to(Mailbox::new(None, address(&mail.to)?))
            .subject(mail.subject)
            .message_id(Some(format!("<{}@{place}>", hex::encode(id))))
            .header(ContentType::TEXT_PLAIN)
            .body(mail.text)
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
