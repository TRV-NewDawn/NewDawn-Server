//! Discord's sign-in, which says who a player is there. trvd asks for the id and the name, keeps no token and asks for
//! nothing else.

use serde_json::Value;
use zeroize::Zeroizing;

use crate::captcha::web_agent;
use crate::config::DiscordConfig;
use crate::web::percent_encoded;

const API: &str = "https://discord.com/api/v10";
const AUTHORIZE: &str = "https://discord.com/oauth2/authorize";

const ANSWER_MAX: u64 = 65_536;

/// The app of `discord` in trvd.yaml.
pub(crate) struct App {
    api: String,
    id: String,
    secret: Zeroizing<String>,
}

/// Who someone is in Discord.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Person {
    pub(crate) id: String,
    pub(crate) name: String,
}

/// Why Discord did not say who it is.
#[derive(Debug, thiserror::Error)]
pub(crate) enum NotKnown {
    #[error("Discord does not answer: {0}")]
    Down(String),
    #[error("Discord refused it with {0}")]
    Refused(u16),
}

fn is_id(text: &str) -> bool {
    (1..=20).contains(&text.len()) && text.bytes().all(|b| b.is_ascii_digit())
}

impl App {
    pub(crate) fn load(config: &DiscordConfig) -> Result<Self, String> {
        let path = config.secret_file.display();
        let secret = std::fs::read_to_string(&config.secret_file);
        let secret =
            Zeroizing::new(secret.map_err(|error| format!("discord.secret_file {path}: {error}"))?);
        if secret.trim().is_empty() {
            return Err(format!("discord.secret_file {path} is empty"));
        }
        if !is_id(&config.application) {
            return Err("discord.application is the app's number, in quotes".to_owned());
        }
        Ok(Self::at(API, &config.application, secret.trim()))
    }

    pub(crate) fn at(api: &str, id: &str, secret: &str) -> Self {
        Self {
            api: api.to_owned(),
            id: id.to_owned(),
            secret: Zeroizing::new(secret.to_owned()),
        }
    }

    /// Where a player agrees, which leads back to `back` with `state`.
    pub(crate) fn asks_at(&self, state: &str, back: &str) -> String {
        format!(
            "{AUTHORIZE}?response_type=code&client_id={}&scope=identify&prompt=consent&state={state}&redirect_uri={}",
            self.id,
            percent_encoded(back)
        )
    }

    /// Who the one is that came back to `back` with `code`. It blocks.
    pub(crate) fn person(&self, code: &str, back: &str) -> Result<Person, NotKnown> {
        let agent = web_agent();
        let token = agent.post(format!("{}/oauth2/token", self.api)).send_form([
            ("client_id", self.id.as_str()),
            ("client_secret", self.secret.as_str()),
            ("grant_type", "authorization_code"),
            ("code", code),
            ("redirect_uri", back),
        ]);
        let token = read(token)?;
        let token = token["access_token"]
            .as_str()
            .ok_or(NotKnown::Refused(200))?;
        let person = agent
            .get(format!("{}/users/@me", self.api))
            .header("Authorization", format!("Bearer {token}"))
            .call();
        let person = read(person)?;
        let id = person["id"].as_str().filter(|id| is_id(id));
        let name = person["username"].as_str();
        let (Some(id), Some(name)) = (id, name) else {
            return Err(NotKnown::Refused(200));
        };
        Ok(Person {
            id: id.to_owned(),
            name: name.chars().take(40).collect(),
        })
    }
}

fn read(answer: Result<ureq::http::Response<ureq::Body>, ureq::Error>) -> Result<Value, NotKnown> {
    let down = |error: ureq::Error| NotKnown::Down(error.to_string());
    let mut answer = answer.map_err(down)?;
    let status = answer.status().as_u16();
    if status != 200 {
        return Err(NotKnown::Refused(status));
    }
    let body = answer.body_mut().with_config().limit(ANSWER_MAX);
    let body = body.read_to_vec().map_err(down)?;
    serde_json::from_slice(&body).map_err(|error| NotKnown::Down(error.to_string()))
}
