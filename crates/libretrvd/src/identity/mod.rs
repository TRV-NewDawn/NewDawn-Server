//! trvd as its own identity provider (`auth.mode: libre`): sign-up, the password check, and the
//! tickets trvd signs for the game's own login window.

pub(crate) mod codes;
mod common;
pub mod kit;
pub(crate) mod password;
pub(crate) mod tickets;

use std::net::IpAddr;
use std::path::Path;
use std::sync::Arc;

use ipnet::IpNet;
use libretrv_store::auth::{Admission, AuthRefusal, Login, SignUp, SignedUp};
use libretrv_store::{AccountId, Actor, Store, StoreError};
use time::OffsetDateTime;
use zeroize::Zeroizing;

use crate::config::{AuthConfig, AuthMode, KeyExchangeMode, SignupMode};
use crate::net::Counted;

/// The file in `auth.secrets_dir` holding the key tickets are signed with.
pub const TICKET_KEY_FILE: &str = "ticket.key";

/// trvd.yaml's `auth` as the server runs it, with the keys it read.
#[derive(Clone)]
pub struct AuthSettings {
    pub(crate) mode: AuthMode,
    /// The ticket signing key ([`TICKET_KEY_FILE`]); set in libre mode.
    pub(crate) ticket_key: Option<Arc<Zeroizing<Vec<u8>>>>,
    /// trvd.yaml's sign-up rules, before an admin's switch.
    pub(crate) rules: SignUpRules,
    /// How long a sign-up by first login has to be completed (`auth.signup_window`).
    pub(crate) signup_window: time::Duration,
    /// Whether the web page is on, unless an admin switched it (`auth.web_signup`).
    pub(crate) web_signup: bool,
    /// Whether the HTTP API is on, unless an admin switched it (`api.enabled`).
    pub(crate) api: bool,
    /// The parts of it that are off, unless an admin switched them (`api.off`).
    pub(crate) api_off: Vec<libretrv_admin::ApiPart>,
    /// The features that are on, unless an admin switched them (`features`).
    pub(crate) features: Vec<libretrv_admin::Feature>,
    /// `api.feed`.
    pub(crate) api_feed: Option<crate::config::FeedConfig>,
    /// `discord`, with its secret.
    pub(crate) discord: Option<Arc<crate::discord::App>>,
    /// Where the Network is asked in place of its address, for tests.
    pub(crate) network_at: Option<String>,
    /// Where the logo and banner for the server list are, beside `auth.secrets_dir`.
    pub(crate) pictures: std::path::PathBuf,
    /// `auth.public_url`.
    pub(crate) public_url: Option<String>,
    /// The host of `auth.public_url`.
    pub(crate) public_host: Option<String>,
    /// The server's name in its mail (`launcher.name`).
    pub(crate) name: String,
    /// Where the human check's answers are checked.
    pub(crate) captcha_verify: String,
    pub(crate) ticket_lifetime: time::Duration,
    pub(crate) bind_address: bool,
    pub(crate) trusted_proxies: Vec<IpNet>,
    pub(crate) key_exchange: KeyExchangeMode,
    /// The key exchange's private key ([`crate::kx::KX_PRIVATE_FILE`]); set unless it is off.
    pub(crate) kx_key: Option<Arc<rsa::PrivateKey>>,
}

impl std::fmt::Debug for AuthSettings {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AuthSettings")
            .field("mode", &self.mode)
            .field("ticket_key", &self.ticket_key.as_ref().map(|_| "<key>"))
            .field("rules", &self.rules)
            .field("key_exchange", &self.key_exchange)
            .finish_non_exhaustive()
    }
}

impl Default for AuthSettings {
    /// Glyph mode with every feature, for tests.
    fn default() -> Self {
        let config = AuthConfig {
            mode: AuthMode::Glyph,
            ..AuthConfig::default()
        };
        Self {
            features: libretrv_admin::Feature::ALL.to_vec(),
            ..Self::from_parts(&config, None)
        }
    }
}

impl AuthSettings {
    fn from_parts(config: &AuthConfig, ticket_key: Option<Vec<u8>>) -> Self {
        Self {
            mode: config.mode,
            ticket_key: ticket_key.map(|key| Arc::new(Zeroizing::new(key))),
            rules: SignUpRules {
                mode: config.signup,
                approval: config.approval,
            },
            signup_window: time::Duration::minutes(i64::from(config.signup_window)),
            web_signup: config.web_signup,
            api: false,
            api_off: Vec::new(),
            features: Vec::new(),
            api_feed: None,
            discord: None,
            network_at: None,
            pictures: config.secrets_dir.with_file_name("network"),
            public_url: config.public_url.clone(),
            public_host: config.public_url.as_deref().and_then(host_of),
            name: crate::config::LauncherConfig::default().name,
            captcha_verify: crate::captcha::VERIFY.to_owned(),
            ticket_lifetime: time::Duration::hours(i64::from(config.ticket_lifetime_h)),
            bind_address: config.bind_ticket_address,
            trusted_proxies: config.trusted_proxies.clone(),
            key_exchange: config.key_exchange,
            kx_key: None,
        }
    }

    /// These settings with the key exchange `mode`, under the private key `pem` (PKCS#8), for
    /// tests.
    pub fn with_key_exchange(mut self, mode: KeyExchangeMode, pem: &str) -> Result<Self, String> {
        use rsa::pkcs8::DecodePrivateKey;
        let key = rsa::PrivateKey::from_pkcs8_pem(pem).map_err(|error| error.to_string())?;
        self.key_exchange = mode;
        self.kx_key = Some(Arc::new(key));
        Ok(self)
    }

    /// Libre mode with `ticket_key`, invite sign-up, no approval, every feature and trvd.yaml's
    /// other defaults, for tests.
    #[must_use]
    pub fn libre(ticket_key: &[u8]) -> Self {
        let config = AuthConfig {
            mode: AuthMode::Libre,
            ..AuthConfig::default()
        };
        Self {
            features: libretrv_admin::Feature::ALL.to_vec(),
            ..Self::from_parts(&config, Some(ticket_key.to_vec()))
        }
    }

    /// These settings with the web page on, for tests.
    #[must_use]
    pub fn with_web_signup(mut self) -> Self {
        self.web_signup = true;
        self
    }

    /// These settings with the HTTP API on at `site`, for tests.
    #[must_use]
    pub fn with_api(mut self, site: &str) -> Self {
        self.api = true;
        self.public_url = Some(site.to_owned());
        self
    }

    /// These settings with `api.feed`, for tests.
    #[must_use]
    pub fn with_feed(mut self, app: &str, kinds: &[libretrv_store::EventKind]) -> Self {
        self.api_feed = Some(crate::config::FeedConfig {
            app: app.to_owned(),
            kinds: kinds.to_vec(),
        });
        self
    }

    /// These settings with a Discord app whose requests go to `api`, for tests.
    #[must_use]
    pub fn with_discord_at(mut self, api: &str) -> Self {
        self.discord = Some(Arc::new(crate::discord::App::at(api, "4242", "zqsecret")));
        self
    }

    /// These settings with the Network asked at `address`, for tests.
    #[must_use]
    pub fn with_network_at(mut self, address: &str) -> Self {
        self.network_at = Some(address.to_owned());
        self
    }

    /// These settings with a reverse proxy at `proxies` (`auth.trusted_proxies`), for tests.
    #[must_use]
    pub fn with_proxies(mut self, proxies: IpNet) -> Self {
        self.trusted_proxies = vec![proxies];
        self
    }

    /// These settings with trvd.yaml's `auth.signup: open`, for tests.
    #[must_use]
    pub fn with_open_sign_up(mut self) -> Self {
        self.rules.mode = SignupMode::Open;
        self
    }

    /// These settings with the human check's answers checked at `verify`, for tests.
    #[must_use]
    pub fn with_captcha_at(mut self, verify: &str) -> Self {
        verify.clone_into(&mut self.captcha_verify);
        self
    }

    /// These settings with `auth.signup_window` as `window`, for tests.
    #[must_use]
    pub fn with_signup_window(mut self, window: time::Duration) -> Self {
        self.signup_window = window;
        self
    }

    /// `config` with the ticket key read from its `secrets_dir` in libre mode.
    pub fn load(config: &AuthConfig) -> Result<Self, String> {
        let key = match config.mode {
            AuthMode::Glyph => None,
            AuthMode::Libre => Some(read_ticket_key(&config.secrets_dir)?),
        };
        let mut settings = Self::from_parts(config, key);
        if config.key_exchange != KeyExchangeMode::Off {
            settings.kx_key = Some(Arc::new(crate::kx::read_key(&config.secrets_dir)?));
        }
        Ok(settings)
    }

    /// The signing key in libre mode; `None` in glyph mode.
    pub(crate) fn libre_key(&self) -> Option<&[u8]> {
        match self.mode {
            AuthMode::Libre => self.ticket_key.as_ref().map(|key| key.as_slice()),
            AuthMode::Glyph => None,
        }
    }
}

/// The host in `url`, `http://` or `https://` and a host with or without a port.
pub(crate) fn host_of(url: &str) -> Option<String> {
    let (_, place) = url.split_once("://")?;
    let host = match place.rsplit_once(':') {
        Some((host, port)) if port.bytes().all(|b| b.is_ascii_digit()) => host,
        _ => place,
    };
    Some(host.trim_end_matches('/').to_ascii_lowercase())
}

/// `trvd auth init`: writes into `dir` (made with mode 0700 when missing) the ticket signing key
/// ([`TICKET_KEY_FILE`], random) and the key exchange's RSA key (`kx.key`),
/// both mode 0600, with its public PEM (`kx-public.pem`, 0644) for the launch kit.
pub fn init_secrets(dir: &Path, force: bool, out: &mut dyn std::io::Write) -> bool {
    let mut public = None;
    let steps: [(&str, MakeSecret<'_>); 2] = [
        (TICKET_KEY_FILE, &mut |bytes: &mut Vec<u8>| {
            bytes.resize(libretrv_codec::SIGNING_KEY_LEN, 0);
            crate::token::fill_random(bytes).map_err(|error| error.to_string())
        }),
        (crate::kx::KX_PRIVATE_FILE, &mut |bytes: &mut Vec<u8>| {
            let (private, pem) = crate::kx::new_key()?;
            bytes.extend_from_slice(private.as_bytes());
            public = Some(pem);
            Ok(())
        }),
    ];
    for (name, make) in steps {
        match write_secret(dir, name, force, make) {
            Ok(true) => {
                let _ = writeln!(out, "wrote {}", dir.join(name).display());
            }
            Ok(false) => {
                let _ = writeln!(
                    out,
                    "kept {} (--force writes a new one)",
                    dir.join(name).display()
                );
            }
            Err(error) => {
                let _ = writeln!(out, "error: {error}");
                return false;
            }
        }
    }
    if let Some(pem) = public {
        let path = dir.join(kit::KX_PUBLIC_FILE);
        if let Err(error) = std::fs::write(&path, pem) {
            let _ = writeln!(out, "error: {}: {error}", path.display());
            return false;
        }
        let _ = writeln!(
            out,
            "wrote {} (the launch kit's server.pem)",
            path.display()
        );
    }
    true
}

/// What fills a secret's bytes ([`write_secret`]).
type MakeSecret<'a> = &'a mut dyn FnMut(&mut Vec<u8>) -> Result<(), String>;

/// Writes the secret `make` fills into `dir/name` (mode 0600), unless it exists and not `force`;
/// returns whether it wrote.
fn write_secret(dir: &Path, name: &str, force: bool, make: MakeSecret<'_>) -> Result<bool, String> {
    use std::io::Write as _;
    use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt, PermissionsExt};
    let shown = |error: std::io::Error| format!("{}: {error}", dir.join(name).display());
    std::fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(dir)
        .map_err(shown)?;
    let path = dir.join(name);
    if path.exists() && !force {
        return Ok(false);
    }
    let mut secret = Zeroizing::new(Vec::new());
    make(&mut secret)?;
    let mut file = std::fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .mode(0o600)
        .open(&path)
        .map_err(shown)?;
    file.set_permissions(std::fs::Permissions::from_mode(0o600))
        .map_err(shown)?;
    file.write_all(&secret).map_err(shown)?;
    Ok(true)
}

/// Reads the ticket signing key in `dir` ([`TICKET_KEY_FILE`]).
fn read_ticket_key(dir: &Path) -> Result<Vec<u8>, String> {
    let path = dir.join(TICKET_KEY_FILE);
    let key = std::fs::read(&path).map_err(|error| {
        format!(
            "auth.mode libre needs the ticket key {}: {error}; write it with `trvd auth init`",
            path.display()
        )
    })?;
    if key.len() != libretrv_codec::SIGNING_KEY_LEN {
        return Err(format!(
            "{} holds {} bytes, not {}; write it again with `trvd auth init --force`",
            path.display(),
            key.len(),
            libretrv_codec::SIGNING_KEY_LEN
        ));
    }
    Ok(key)
}

/// Wrong passwords in a row, from anywhere, that lock a login. One address reaches a limit of its
/// own long before (`crate::web`).
pub(crate) const MAX_FAILURES: u32 = 50;

/// How long a locked login refuses every check, the right password included, except from the
/// addresses its player played from.
pub(crate) const LOCK_FOR: time::Duration = time::Duration::minutes(15);

/// The sign-up rules in force: trvd.yaml's `auth.signup` and `auth.approval`, or what an admin
/// switched them to (`trvctl auth signup`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct SignUpRules {
    /// Off, by invite or open.
    pub(crate) mode: SignupMode,
    /// A new account waits for an admin's approval.
    pub(crate) approval: bool,
}

impl SignUpRules {
    /// Whether anyone may sign up without a code.
    pub(crate) fn open(self) -> bool {
        self.mode == SignupMode::Open
    }

    /// The rules as the store applies them.
    pub(crate) fn admission(self) -> Admission {
        Admission {
            open: self.open(),
            invites: self.mode != SignupMode::Off,
            approval: self.approval,
        }
    }

    /// The rules in the game's login window (`Shared::login_window_rules`), with trvd's web page
    /// on or not.
    pub(crate) fn in_login_window(mut self, web_page: bool) -> Self {
        if self.open() && web_page {
            self.mode = SignupMode::Off;
        }
        self
    }

    /// The word trvd.yaml and the admin use for the mode.
    pub(crate) fn mode_word(self) -> &'static str {
        match self.mode {
            SignupMode::Off => "off",
            SignupMode::Invite => "invite",
            SignupMode::Open => "open",
        }
    }
}

/// `rules` (trvd.yaml's) with the settings an admin switched over them (`auth.signup`).
pub(crate) fn rules_with(
    mut rules: SignUpRules,
    switched: &[libretrv_store::auth::Setting],
) -> SignUpRules {
    for setting in switched {
        match (setting.name.as_str(), setting.value.as_str()) {
            ("signup", value) => {
                rules.mode = match value {
                    "open" => SignupMode::Open,
                    "off" => SignupMode::Off,
                    _ => SignupMode::Invite,
                };
            }
            ("approval", value) => rules.approval = value == "true",
            _ => {}
        }
    }
    rules
}

/// Why a sign-up was refused, in words the sign-up page shows.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub(crate) enum SignUpError {
    /// The login name breaks the rules.
    #[error(
        "a login name is 3 to 24 letters, digits, '_', '-' or '.', starting with a letter or a digit"
    )]
    Name,
    /// The password breaks the rules.
    #[error("a password is 8 to 128 characters")]
    Password,
    /// The password is one that is guessed first.
    #[error("that password is too common; choose another one")]
    CommonPassword,
    /// The password is close to a name or address others know.
    #[error("that password is too close to your name, your address or this server's name")]
    KnownPassword,
    /// The two passwords typed differ.
    #[error("the two passwords differ")]
    Mismatch,
    /// The email address is not one.
    #[error("that is not an email address")]
    Email,
    /// The code cannot be one trvd gives out.
    #[error("that code is not valid")]
    CodeForm,
    /// The store refused it.
    #[error("{0}")]
    Refused(AuthRefusal),
    /// trvd failed (store, random source).
    #[error("the server failed; try again later")]
    Failed,
}

impl From<StoreError> for SignUpError {
    fn from(error: StoreError) -> Self {
        match error {
            StoreError::Auth(refusal) => Self::Refused(refusal),
            StoreError::InvalidInput(_) => Self::Name,
            _ => Self::Failed,
        }
    }
}

/// A sign-up's typed fields, checked: the login name, the password and the code's digest.
pub(crate) struct SignUpForm<'a> {
    pub(crate) login_name: &'a str,
    pub(crate) password: &'a str,
    pub(crate) code: Option<[u8; 32]>,
}

/// Checks a sign-up's fields before anything is hashed or written; the password may not be close
/// to the login name or to `known`.
pub(crate) fn read_sign_up<'a>(
    login_name: &'a str,
    password: &'a str,
    again: &str,
    code: &str,
    known: &[&str],
) -> Result<SignUpForm<'a>, SignUpError> {
    if !libretrv_store::auth::is_login_name(login_name) {
        return Err(SignUpError::Name);
    }
    if let Some(refused) = password::refusal(password, &[known, &[login_name]].concat()) {
        return Err(refused);
    }
    if password != again {
        return Err(SignUpError::Mismatch);
    }
    let code = match code.trim() {
        "" => None,
        typed => Some(codes::digest(typed).ok_or(SignUpError::CodeForm)?),
    };
    Ok(SignUpForm {
        login_name,
        password,
        code,
    })
}

/// What a new account of the web page brings besides its login.
#[derive(Clone, Copy)]
pub(crate) struct Proven<'a> {
    /// The address whose code was typed.
    pub(crate) email: &'a str,
    /// The name others see in game.
    pub(crate) player_name: &'a str,
    /// Whose invite link it came by, and the addresses it was made from.
    pub(crate) invited: Option<(AccountId, [IpAddr; 2])>,
}

/// Writes a checked sign-up of `login_name` with `code` (its digest), whose password `hash` made
/// ([`password::hash`]); its first join puts a new account on the new-account start.
pub(crate) fn finish_sign_up(
    store: &mut Store,
    rules: SignUpRules,
    login_name: &str,
    code: Option<[u8; 32]>,
    proven: Option<Proven<'_>>,
    hash: &str,
) -> Result<SignedUp, SignUpError> {
    let mut auth = store.auth();
    if let Some((inviter, addresses)) = proven.and_then(|proven| proven.invited) {
        auth = auth.invited_by(inviter, addresses.to_vec());
    }
    let done = auth.sign_up(
        Actor::server(),
        &SignUp {
            login_name,
            player_name: proven.map(|proven| proven.player_name),
            password_hash: hash,
            code,
            email: proven.map(|proven| proven.email),
            admission: rules.admission(),
        },
    )?;
    // A signed-up account holds nothing, so its first join puts it on the new-account start
    // (`libretrv_world::new_start`) whenever that start is on.
    Ok(done)
}

/// Whether a login name trvd does not know begins a sign-up under `rules` at `now`: sign-up is
/// open or by invite, or, while it is off, a setup code waits to be typed.
pub(crate) fn may_begin_sign_up(
    store: &mut Store,
    rules: SignUpRules,
    now: OffsetDateTime,
) -> Result<bool, StoreError> {
    Ok(rules.mode != SignupMode::Off || store.auth().has_setup_code(None, now)?)
}

/// What the store holds for a login check.
pub(crate) enum Lookup {
    /// The login is locked: refused without hashing (a password reset aside).
    Locked(Login),
    /// Verify the password against this login's hash (none: an unknown name).
    Check(Option<Login>),
}

/// The first step of a login check from `client`: the login of `login_name`, which may be the
/// proven email address instead, unless it is locked at
/// `now` for an address its player never played from; a sign-up past its window is dropped first,
/// so its name is unknown again.
pub(crate) fn look_up(
    store: &mut Store,
    login_name: &str,
    client: IpAddr,
    now: OffsetDateTime,
) -> Result<Lookup, StoreError> {
    store.auth().purge_provisional(now)?;
    let mut login = store.auth().login(login_name)?;
    if login.is_none()
        && login_name.contains('@')
        && let Some(owner) = store.auth().email_owner(login_name)?
    {
        login = store.auth().login_of(owner)?;
    }
    match login {
        Some(login)
            if login.locked_until.is_some_and(|until| now < until)
                && !played_from(store, login.account, client)? =>
        {
            Ok(Lookup::Locked(login))
        }
        login => Ok(Lookup::Check(login)),
    }
}

/// Whether `account` logged in to the game from `client`'s line.
fn played_from(store: &mut Store, account: AccountId, client: IpAddr) -> Result<bool, StoreError> {
    let addresses = store.moderation().addresses(account)?;
    let mut lines = addresses.iter().filter_map(|ip| ip.parse::<IpAddr>().ok());
    Ok(lines.any(|ip| ip.counted() == client.counted()))
}

/// How a login check ended.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Verdict {
    /// An unknown name or a wrong password.
    Refused,
    /// A locked login.
    Locked,
    /// The right password of an account an admin denied.
    NotAuthorized {
        account: AccountId,
        reason: &'static str,
    },
    /// The right password of an account that may log in: its AS login holds it at a gate while
    /// it is provisional or waits for approval (`crate::signup`).
    Accepted(Login),
}

/// The last step of a login check, once the password was verified against `login`'s hash
/// (`matched`): the failure counted or the count cleared, and the verdict.
pub(crate) fn conclude(
    store: &mut Store,
    login: Option<Login>,
    matched: bool,
    now: OffsetDateTime,
) -> Result<Verdict, StoreError> {
    let Some(login) = login else {
        return Ok(Verdict::Refused);
    };
    if !matched {
        let locked = store
            .auth()
            .record_failure(login.account, now, MAX_FAILURES, LOCK_FOR)?;
        return Ok(if locked {
            Verdict::Locked
        } else {
            Verdict::Refused
        });
    }
    store.auth().record_success(login.account)?;
    Ok(if login.allowed {
        Verdict::Accepted(login)
    } else {
        Verdict::NotAuthorized {
            account: login.account,
            reason: "denied",
        }
    })
}

/// A whole login check on this thread: [`look_up`], [`password::verify`], [`conclude`].
#[cfg(test)]
pub(crate) fn check_password(
    store: &mut Store,
    login_name: &str,
    typed: &str,
    now: OffsetDateTime,
) -> Result<Verdict, StoreError> {
    match look_up(store, login_name, IpAddr::from([192, 0, 2, 1]), now)? {
        Lookup::Locked(_) => Ok(Verdict::Locked),
        Lookup::Check(login) => {
            let hash = login.as_ref().map(|login| login.password_hash.as_str());
            let matched = password::verify(typed, hash);
            conclude(store, login, matched, now)
        }
    }
}

#[cfg(test)]
mod tests {
    use libretrv_store::auth::{CodeKind, NewCode};

    use super::*;

    #[test]
    fn a_registered_account_needs_its_password() {
        let mut store = Store::open_in_memory().unwrap();
        let admin = Actor::Admin { uid: 1000, pid: 1 };
        let code = codes::new_code().unwrap();
        let invite = NewCode {
            kind: CodeKind::Invite,
            code: codes::digest(&code).unwrap(),
            account: None,
            uses: 1,
            expires_at: None,
            note: None,
            inviter: None,
            claim: None,
        };
        store.auth().create_code(admin, &invite).unwrap();
        let rules = SignUpRules {
            mode: SignupMode::Invite,
            approval: false,
        };
        let typed = code.to_lowercase().replace('-', " ");
        let form = read_sign_up("Newbie", "correct horse", "correct horse", &typed, &[]).unwrap();
        let hash = password::hash(form.password).unwrap();
        let done =
            finish_sign_up(&mut store, rules, form.login_name, form.code, None, &hash).unwrap();
        let SignedUp::Created { account, approved } = done else {
            panic!("{done:?}")
        };
        assert!(approved);

        let now = OffsetDateTime::now_utc();
        let verdict = check_password(&mut store, "newbie", "correct horse", now).unwrap();
        assert!(matches!(verdict, Verdict::Accepted(ref login) if login.account == account));
        assert_eq!(
            check_password(&mut store, "newbie", "wrong horse", now).unwrap(),
            Verdict::Refused
        );
        assert_eq!(store.auth().login("NEWBIE").unwrap().unwrap().failures, 1);
        assert_eq!(
            check_password(&mut store, "nobody", "correct horse", now).unwrap(),
            Verdict::Refused,
            "an unknown name reads as a wrong password"
        );

        // The invite was spent by the sign-up.
        let again = read_sign_up("Second", "correct horse", "correct horse", &code, &[]).unwrap();
        let refused = finish_sign_up(&mut store, rules, again.login_name, again.code, None, &hash);
        assert_eq!(refused, Err(SignUpError::Refused(AuthRefusal::CodeRefused)));

        // Enough wrong passwords lock it, the right one included, until the lock ends.
        for _ in 1..MAX_FAILURES - 1 {
            let login = store.auth().login("newbie").unwrap();
            conclude(&mut store, login, false, now).unwrap();
        }
        assert_eq!(
            check_password(&mut store, "newbie", "wrong horse", now).unwrap(),
            Verdict::Locked
        );
        assert_eq!(
            check_password(&mut store, "newbie", "correct horse", now).unwrap(),
            Verdict::Locked
        );
        // Not where its player played before.
        let home = "2001:db8:1:2::7";
        (store.moderation().logged_in_from(account, home, now)).unwrap();
        for (from, known) in [("2001:db8:1:2::9", true), ("2001:db8:1:3::7", false)] {
            let looked = look_up(&mut store, "newbie", from.parse().unwrap(), now).unwrap();
            assert_eq!(matches!(looked, Lookup::Check(Some(_))), known, "{from}");
        }
        let later = now + LOCK_FOR + time::Duration::SECOND;
        let verdict = check_password(&mut store, "newbie", "correct horse", later).unwrap();
        assert!(matches!(verdict, Verdict::Accepted(_)));
    }
}
