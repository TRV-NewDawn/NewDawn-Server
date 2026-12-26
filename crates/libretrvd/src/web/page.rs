//! The account page as HTML: the sign-in page, the sign-up pages and a signed-in player's own page.
//! No scripts but `join.js`, `reset.js`, `not-me.js`, `passkey.js` and the human check's; the style is `page.css`, inlined.

mod appeal;
mod developer;
mod invites;
mod passkeys;
mod security;

use std::fmt::Write as _;

use libretrv_admin::SitePage;
use libretrv_admin::WebAddress;
use libretrv_admin::http::Response;
use libretrv_admin::{ApiScope, Feature, RedirectAddress};
use libretrv_store::auth::TicketRow;
use libretrv_store::oauth::{App, Grant};
use libretrv_store::passkeys::PasskeyRow;
use libretrv_store::two_factor::{AppSecret, TwoFactor};
use libretrv_store::{AccountId, AppealRow, Event, MuteChannel, SanctionKind, SanctionRow, Shows};
use qrcodegen::{QrCode, QrCodeEcc};
use time::format_description::well_known::Rfc3339;
use time::macros::format_description;
use time::{Duration, OffsetDateTime};
use zeroize::Zeroizing;

pub(super) use developer::{developer_page, secret_page};
pub(super) use invites::Invites;
pub(super) use passkeys::{new_passkey_page, passkey_page, passkey_script};
pub(super) use security::{HISTORY, disown_page, disown_script, says};

use super::devices::Device;
use super::pages::{path_of, title_of};
use crate::captcha::Action;
use crate::config::SiteConfig;
use crate::identity::SignUpRules;
use crate::two_factor::{Method, SettingUp, secret_text};

/// The policy of the page: inline style, forms to this server, nothing else.
const PAGE_POLICY: &str = "default-src 'none'; style-src 'unsafe-inline'; img-src 'self'; form-action 'self'; \
     base-uri 'none'; frame-ancestors 'none'";

/// The policy of the front page, whose picture may be anywhere.
const LANDING_POLICY: &str = "default-src 'none'; style-src 'unsafe-inline'; img-src 'self' https:; \
     form-action 'self'; base-uri 'none'; frame-ancestors 'none'";

/// The same with the script that keeps the community goals current.
const LANDING_GOALS_POLICY: &str = "default-src 'none'; style-src 'unsafe-inline'; img-src 'self' https:; \
     script-src 'self'; connect-src 'self'; form-action 'self'; base-uri 'none'; frame-ancestors 'none'";

/// The policy of the sign-up form, whose script asks whether a name is free, and of the API's page while it can
/// send requests.
pub(super) const JOIN_POLICY: &str = "default-src 'none'; style-src 'unsafe-inline'; img-src 'self'; script-src 'self'; \
     connect-src 'self'; form-action 'self'; base-uri 'none'; frame-ancestors 'none'";

/// The policy of the page that a mailed link opens, whose script posts the link's key.
pub(super) const LINK_POLICY: &str = "default-src 'none'; style-src 'unsafe-inline'; img-src 'self'; script-src 'self'; \
     form-action 'self'; base-uri 'none'; frame-ancestors 'none'";

/// The policy of a form with the human check: its script and frame come from Cloudflare.
const CAPTCHA_POLICY: &str = "default-src 'none'; style-src 'unsafe-inline'; img-src 'self'; \
     script-src 'self' https://challenges.cloudflare.com; connect-src 'self'; frame-src https://challenges.cloudflare.com; \
     form-action 'self'; base-uri 'none'; frame-ancestors 'none'";

pub(super) const HEAD: &str = "<!doctype html>\n<html lang=\"en\"><head><meta charset=\"utf-8\">\
<meta name=\"viewport\" content=\"width=device-width, initial-scale=1\"><!--head-->";

/// Where [`super::looks`] puts the theme and the icon, and the server's name. Text of others is
/// escaped, so it never holds them.
pub(super) const HEAD_MARK: &str = "<!--head-->";
pub(super) const SERVER: &str = "<!--server-->";

const TITLE: &str = "<!--server--> account";

/// The inputs' types and rules.
const LOGIN: &str = "type=\"text\" autocomplete=\"username\" autocapitalize=\"none\" \
     spellcheck=\"false\"";
const NEW_LOGIN: &str = "type=\"text\" autocomplete=\"username\" autocapitalize=\"none\" \
     spellcheck=\"false\" minlength=\"3\" maxlength=\"24\" \
     pattern=\"[A-Za-z0-9][A-Za-z0-9_.\\-]*\"";
const PASSWORD: &str = "type=\"password\" autocomplete=\"current-password\"";
/// No `maxlength`: it would cut a pasted password short unseen.
const NEW_PASSWORD: &str = "type=\"password\" autocomplete=\"new-password\" minlength=\"8\"";
const CODE: &str = "type=\"text\" autocomplete=\"off\" autocapitalize=\"characters\" \
     spellcheck=\"false\"";
const EMAIL: &str = "type=\"email\" autocomplete=\"email\" maxlength=\"254\"";
const PROOF: &str = "type=\"text\" inputmode=\"numeric\" autocomplete=\"one-time-code\" \
     spellcheck=\"false\" maxlength=\"12\"";
const SECOND_STEP: &str = "type=\"text\" autocomplete=\"one-time-code\" autocapitalize=\"characters\" \
     spellcheck=\"false\" maxlength=\"16\" autofocus";
/// [`SECOND_STEP`] below other fields.
const CODE_TOO: &str = "type=\"text\" autocomplete=\"one-time-code\" autocapitalize=\"characters\" \
     spellcheck=\"false\" maxlength=\"16\"";
const WHO: &str = "type=\"text\" autocomplete=\"username\" autocapitalize=\"none\" \
     spellcheck=\"false\" maxlength=\"254\"";
const LINK_KEY: &str = "type=\"text\" autocomplete=\"off\" autocapitalize=\"none\" \
     spellcheck=\"false\" maxlength=\"64\"";
const NEW_NAME: &str = "type=\"text\" autocomplete=\"off\" autocapitalize=\"none\" \
     spellcheck=\"false\" minlength=\"3\" maxlength=\"19\" pattern=\"[A-Za-z0-9_]*\"";
const NAME_AGAIN: &str = "type=\"text\" autocomplete=\"off\" autocapitalize=\"none\" \
     spellcheck=\"false\"";

const NEW_LOGIN_HINT: &str = "What you sign in with; other players never see it. 3 to 24 \
     letters, digits, _ - or . starting with a letter or a digit.";
const PLAYER_NAME_HINT: &str = "What other players call you; you do not sign in with it. 3 to 19 \
     letters, digits or _.";
const NEW_PASSWORD_HINT: &str = "8 to 128 characters, and none that is easily guessed.";
const CODE_HINT: &str = "The setup or reset code your admin gave you.";
const CODE_USE: &str = "<p>A setup or reset code sets a new login name and password for an \
     account you already have.</p>";
const PROOF_HINT: &str = "6 digits. It works for 15 minutes.";

/// The page's forms with fields; its word starts its fields' ids.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum FormName {
    SignIn,
    /// The sign-up under the rules in force.
    SignUp,
    /// The code mailed to a new account's address.
    Proof,
    /// The sign-up page's own form for a setup code.
    Code,
    Name,
    Password,
    Email,
    /// The code mailed to an account's new address.
    EmailProof,
    Delete,
    /// The code after the password.
    SecondStep,
    /// The choice of a second step.
    TwoFactor,
    /// The code that proves it.
    TwoFactorCode,
    Recovery,
    TwoFactorOff,
    /// The question for a way back in by mail.
    Forgot,
    /// The key of a mailed link.
    Link,
    /// The new password of a mailed link.
    Reset,
    /// The key of a new device's mail.
    Disown,
    Appeal,
    Redeem,
    /// A passkey to add.
    Passkey,
    PasskeyOff,
    /// The request for an app.
    App,
}

impl FormName {
    pub(super) fn word(self) -> &'static str {
        match self {
            Self::SignIn => "signin",
            Self::SignUp => "signup",
            Self::Proof => "proof",
            Self::Code => "code",
            Self::Name => "name",
            Self::Password => "password",
            Self::Email => "email",
            Self::EmailProof => "email-proof",
            Self::Delete => "delete",
            Self::SecondStep => "second-step",
            Self::TwoFactor => "two-factor",
            Self::TwoFactorCode => "two-factor-code",
            Self::Recovery => "recovery",
            Self::TwoFactorOff => "two-factor-off",
            Self::Forgot => "forgot",
            Self::Link => "link",
            Self::Reset => "reset",
            Self::Disown => "disown",
            Self::Appeal => "appeal",
            Self::Redeem => "redeem",
            Self::Passkey => "passkey",
            Self::PasskeyOff => "passkey-off",
            Self::App => "app",
        }
    }
}

/// A form trvd refused.
#[derive(Debug)]
pub(super) struct Refusal {
    /// The answer's status.
    pub(super) status: u16,
    /// The form; `None` for the whole page.
    pub(super) form: Option<FormName>,
    /// The field at fault; `None` when no one field is.
    pub(super) field: Option<&'static str>,
    /// Why, in one sentence.
    pub(super) why: String,
    /// The name typed, shown again.
    pub(super) typed: String,
    /// The name for the game typed, shown again.
    pub(super) player_name: String,
    /// The email address typed, shown again.
    pub(super) email: String,
}

/// What the last form did.
pub(super) enum Notice {
    None,
    Done(&'static str),
    Refused(Refusal),
}

impl Notice {
    fn status(&self) -> u16 {
        match self {
            Self::Refused(refusal) => refusal.status,
            _ => 200,
        }
    }

    /// The refusal of `form`, if it was refused.
    fn of(&self, form: FormName) -> Option<&Refusal> {
        match self {
            Self::Refused(refusal) if refusal.form == Some(form) => Some(refusal),
            _ => None,
        }
    }
}

/// A refusal of the whole page.
pub(super) fn whole(status: u16, why: &str) -> Notice {
    Notice::Refused(Refusal::of_page(status, why))
}

impl Refusal {
    /// A refusal that is no one form's.
    pub(super) fn of_page(status: u16, why: &str) -> Self {
        Self {
            status,
            form: None,
            field: None,
            why: why.to_owned(),
            typed: String::new(),
            player_name: String::new(),
            email: String::new(),
        }
    }
}

/// How a player signs up now, and what the admin tells who is not signed in.
pub(super) struct SignUps {
    /// The rules in force.
    pub(super) rules: SignUpRules,
    /// Those of the game's login window (`Shared::login_window_rules`).
    pub(super) in_game: SignUpRules,
    /// Whether the sign-up page is on (`auth.web_signup`).
    pub(super) here: bool,
    /// Whether it makes new accounts, under rules that let one in.
    pub(super) joins: bool,
    /// The site key of its human check.
    pub(super) captcha: Option<String>,
    /// The site's notice (`server.notice`).
    pub(super) site_notice: Option<String>,
    /// Where players download the launcher (`site.launcher`).
    pub(super) launcher: Option<WebAddress>,
    /// Whether a forgotten login name or password comes back by mail.
    pub(super) mails_back: bool,
    /// Whether a passkey signs in.
    pub(super) passkeys: bool,
    /// The invite link that led to the sign-up page.
    pub(super) by: Option<String>,
    /// The rules, privacy and terms pages there are.
    pub(super) pages: Vec<SitePage>,
}

/// What the front page shows.
pub(super) struct Landing<'a> {
    /// The server's name.
    pub(super) name: &'a str,
    pub(super) site: &'a SiteConfig,
    pub(super) ups: &'a SignUps,
    /// Whether the launcher downloads the game.
    pub(super) files: bool,
    /// Players in the game now.
    pub(super) playing: usize,
    /// The day, which picks the picture.
    pub(super) today: i32,
    /// The links to the pages about the game (`open`).
    pub(super) open: &'a str,
    /// The community goals that run (`open::goals::front`).
    pub(super) goals: &'a str,
    /// The winners of the last showcase (`open::showcase::front`).
    pub(super) showcase: &'a str,
}

impl SignUps {
    /// Whether a new player signs up on this site now.
    fn new_here(&self) -> bool {
        self.joins && self.rules.admission().invites
    }
}

/// What a signed-in player's page shows.
pub(super) struct Overview {
    pub(super) now: OffsetDateTime,
    pub(super) account: AccountId,
    pub(super) name: Option<String>,
    /// When it may change that name again; `None` when it may now.
    pub(super) next_rename: Option<OffsetDateTime>,
    pub(super) login_name: String,
    /// The proven email address.
    pub(super) email: Option<String>,
    /// The new address whose code is to be typed.
    pub(super) proving: Option<String>,
    /// Whether this site can mail a code.
    pub(super) mails: bool,
    /// The rules, privacy and terms pages there are.
    pub(super) pages: Vec<SitePage>,
    /// The server's name, which an authenticator app shows.
    pub(super) server: String,
    /// The features that are on.
    pub(super) features: Vec<Feature>,
    /// Whether an admin lets accounts have a second step.
    pub(super) two_factor_on: bool,
    pub(super) two_factor: Option<TwoFactor>,
    /// The second step whose code is to be typed.
    pub(super) setting_up: Option<SettingUp>,
    pub(super) approved: bool,
    pub(super) member_since: OffsetDateTime,
    pub(super) last_login: Option<OffsetDateTime>,
    pub(super) playing: Option<Playing>,
    pub(super) mastery: i32,
    pub(super) credits: i64,
    pub(super) cubits: i64,
    /// Its clubs and invites, each with the rank held.
    pub(super) clubs: Vec<(String, u8)>,
    pub(super) tickets: Vec<TicketRow>,
    /// What is signed in: the tickets, browsers and launchers.
    pub(super) devices: Vec<Device>,
    /// Its last security events.
    pub(super) history: Vec<Event>,
    /// The apps it allows.
    pub(super) apps: Vec<Grant>,
    /// What it shows strangers.
    pub(super) shows: Shows,
    pub(super) sanctions: Vec<SanctionRow>,
    /// Its appeals against bans, the last first.
    pub(super) appeals: Vec<AppealRow>,
    /// Its invite link, while links are on.
    pub(super) invites: Option<Invites>,
    /// Its stream overlay, while those are on and it made one.
    pub(super) overlay: Option<super::overlay::Mine>,
    /// Its passkeys, while they are on.
    pub(super) passkeys: Vec<PasskeyRow>,
    /// Whether it agreed to news by mail.
    pub(super) news_mail: bool,
    /// When it is erased, as its player asked.
    pub(super) erased_at: Option<OffsetDateTime>,
}

/// A player's session in the game.
pub(super) struct Playing {
    pub(super) since: OffsetDateTime,
    /// The place it is in; `None` while it logs in.
    pub(super) place: Option<String>,
}

impl Overview {
    /// Whether `feature` is on.
    pub(super) fn has(&self, feature: Feature) -> bool {
        self.features.contains(&feature)
    }

    /// The name in game, else the login name.
    pub(super) fn called(&self) -> &str {
        self.name.as_deref().unwrap_or(&self.login_name)
    }
}

/// The front page: what this server is and how to start.
pub(super) fn landing_page(view: &Landing) -> Response {
    let (name, ups) = (escape(view.name), view.ups);
    let admission = ups.rules.admission();
    let launcher = ups.launcher.as_ref().map(|at| escape(at.as_str()));
    let pictures = &view.site.pictures;
    let picture = usize::try_from(view.today)
        .ok()
        .and_then(|day| pictures.get(day.checked_rem(pictures.len())?))
        .map(|at| {
            format!(
                "<img class=\"art\" src=\"{}\" alt=\"\">",
                escape(at.as_str())
            )
        });
    let join = if ups.new_here() {
        "<a class=\"button\" href=\"/join\">Create an account</a>"
    } else {
        ""
    };
    let download = launcher
        .as_ref()
        .map(|at| format!("<a class=\"button second\" href=\"{at}\">Download the launcher</a>"));
    let playing = match view.playing {
        0 => "Nobody is in the game right now.".to_owned(),
        1 => "1 player is in the game now.".to_owned(),
        n => format!("{n} players are in the game now."),
    };
    let on = if view.playing > 0 { " in" } else { "" };

    let account = if !ups.new_here() {
        "<p>Nobody new can join on this site now.</p>".to_owned()
    } else {
        let invite = match admission.open {
            true => "",
            false => " You need an invite code from the admin.",
        };
        let wait = match admission.approval {
            true => " The admin lets each new player in before the first login.",
            false => "",
        };
        format!(
            "<p><a href=\"/join\">Choose your In-Game Name, a login name and a password</a>, then type the code we \
mail you.{invite}{wait}</p>"
        )
    };
    let steps = match &launcher {
        Some(at) => {
            let game = if view.files {
                " It downloads the game for you."
            } else {
                " It asks for a folder that has the game."
            };
            format!(
                "<li><h3>Get the launcher</h3><p><a href=\"{at}\">Download it</a> and open it. It is for \
Windows and needs no admin rights.{game}</p></li>\
<li><h3>Play</h3><p>Sign in to the launcher with your new account and press Play.</p></li>"
            )
        }
        None => {
            "<li><h3>Play</h3><p>Start the game from the launch kit your admin gave you and log in \
with your new account.</p></li>"
                .to_owned()
        }
    };
    let mods = match launcher {
        Some(_) => {
            "<dt>Can I use mods?</dt><dd>Yes. The launcher has a Mods tab that installs mods and \
modpacks.</dd>"
        }
        None => "",
    };
    let source = view.site.source.as_ref().map(|at| {
        let at = escape(at.as_str());
        format!("<p><a href=\"{at}\">Source code of this server</a></p>")
    });
    let script = match view.goals.is_empty() {
        true => "",
        false => super::open::GOALS_SCRIPT,
    };
    let body = format!(
        "{HEAD}<title>{name}: a private Trove server</title>\
<meta name=\"description\" content=\"An unofficial private server for Trove on PC.\">\
<style>{}</style>{script}</head><body class=\"landing\">\
<header class=\"board\"><div class=\"top\"><p class=\"brand\">{name}</p><a href=\"/signin\">Sign in</a></div>\
{}<div class=\"pitch\"><div><h1>{name}</h1><p>An unofficial private server for Trove on PC.</p></div>\
<div class=\"go\">{join}{}</div>\
<p class=\"now{on}\"><span class=\"lamp\"></span>{playing}</p></div></header>\
<main>{}{goals}{showcase}<section id=\"start\"><h2>How to start</h2><ol class=\"steps\">\
<li><h3>Create an account</h3>{account}</li>{steps}</ol></section>\
<section id=\"about\"><h2>What this is</h2>\
<p>{name} is a server written from scratch that the Trove PC client can play on. It is still being \
made, so parts of the game are missing or work differently.</p>\
<dl class=\"questions\"><dt>Can I use my Trove account?</dt><dd>No. Accounts here are separate: nothing \
carries over from Trove, and nothing you do here changes your Trove account. Choose a password you use \
nowhere else.</dd>{mods}\
<dt>Is this official?</dt><dd>No. It is not affiliated with or endorsed by Gamigo or Trion Worlds. Trove \
is a trademark of its owner.</dd></dl></section></main>\
<footer>{}{}{}</footer></body></html>\n",
        include_str!("page.css"),
        picture.unwrap_or_default(),
        download.unwrap_or_default(),
        site_notice(ups),
        view.open,
        source.unwrap_or_default(),
        page_links(&ups.pages),
        goals = view.goals,
        showcase = view.showcase,
    );
    let policy = match script {
        "" => LANDING_POLICY,
        _ => LANDING_GOALS_POLICY,
    };
    Response::new(200, "text/html; charset=utf-8", body).with_policy(policy)
}

/// The page of a browser not signed in.
pub(super) fn sign_in_page(ups: &SignUps, notice: &Notice) -> Response {
    sign_in_on(ups, notice, None)
}

/// [`sign_in_page`], which leads on to the consent page of the query `next`.
pub(super) fn sign_in_on(ups: &SignUps, notice: &Notice, next: Option<&str>) -> Response {
    let key = match (ups.passkeys, next) {
        (false, _) => String::new(),
        (true, None) => "<p><a href=\"/signin/passkey\">Sign in with a passkey</a></p>".to_owned(),
        (true, Some(next)) => format!(
            "<form method=\"get\" action=\"/signin/passkey\"><input type=\"hidden\" name=\"next\" value=\"{}\">\
<button class=\"quiet\">Sign in with a passkey</button></form>",
            escape(next)
        ),
    };
    let next = next.map_or_else(String::new, |next| {
        format!(
            "<p>An app sent you here. Once you sign in you see what it asks for.</p>\
<input type=\"hidden\" name=\"next\" value=\"{}\">",
            escape(next)
        )
    });
    let refused = notice.of(FormName::SignIn);
    let login = Field {
        name: "login",
        label: "Login name",
        hint: "Not your In-Game Name.",
        input: LOGIN,
        value: refused.map(|refusal| refusal.typed.as_str()),
    };
    let password = Field {
        name: "password",
        label: "Password",
        hint: "",
        input: PASSWORD,
        value: None,
    };
    let new = if ups.new_here() {
        "<section id=\"new\"><h2>New here?</h2><p>Make an account on this site, then log in to \
the game with it.</p><p><a href=\"/join\">Create an account</a></p></section>"
    } else {
        ""
    };
    let lost = if ups.mails_back {
        "<p><a href=\"/forgot\">I forgot my login name or password</a></p>"
    } else {
        ""
    };
    let main = format!(
        "{}{}<section id=\"signin\"><h2>Sign in</h2>\
<p>Use the login name and password you play with.</p>\
<form method=\"post\" action=\"/signin\">{next}{}{}<button>Sign in</button></form>{key}{lost}</section>{new}",
        notice_line(notice),
        site_notice(ups),
        login.html(FormName::SignIn, refused),
        password.html(FormName::SignIn, refused),
    );
    let footer = format!(
        "{}{}{}",
        first_login(ups, false),
        forgot(ups),
        page_links(&ups.pages)
    );
    signed_out(TITLE, "Your account", &main, &footer, notice.status())
}

/// The sign-up page.
pub(super) fn join_page(ups: &SignUps, notice: &Notice) -> Response {
    let admission = ups.rules.admission();
    let sign_up = if ups.new_here() {
        let wait = if admission.approval {
            "<p>The admin lets each new player in before the first login.</p>"
        } else {
            ""
        };
        let invite = if admission.open {
            ""
        } else {
            "<p>You need an invite code from the admin.</p>"
        };
        format!(
            "<section id=\"signup\"><h2>Your new account</h2>\
<p>You sign in with the login name; other players see the In-Game Name.</p>\
{invite}{wait}{}<details class=\"change\" id=\"code\"{}><summary>I have a setup or reset code\
</summary>{CODE_USE}{}</details></section>",
            sign_up_form(ups, notice),
            open(notice.of(FormName::Code)),
            code_form(notice),
        )
    } else {
        let why = if admission.invites && ups.in_game.admission().invites {
            "<h2>Create an account</h2><p>New players sign up in the game for now.</p>"
        } else {
            "<h2>Sign-ups are closed</h2><p>Nobody new can join now.</p>"
        };
        format!(
            "<section id=\"signup\">{why}</section>\
<section id=\"code\"><h2>I have a setup or reset code</h2>{CODE_USE}{}</section>",
            code_form(notice),
        )
    };
    let main = format!(
        "{}{}{sign_up}<p><a href=\"/signin\">I have an account already</a></p>",
        notice_line(notice),
        site_notice(ups),
    );
    let footer = format!(
        "{}{}{}",
        first_login(ups, true),
        forgot(ups),
        page_links(&ups.pages)
    );
    let title = "<!--server-->: create an account";
    let heading = match ups.new_here() {
        true => "Create an account",
        false => "Your account",
    };
    let page = signed_out(title, heading, &main, &footer, notice.status());
    if ups.new_here() && ups.captcha.is_some() {
        page.with_policy(CAPTCHA_POLICY)
            .with_referrer("strict-origin")
    } else if ups.new_here() {
        page.with_policy(JOIN_POLICY)
    } else {
        page
    }
}

/// `GET /join.js`: the script of the sign-up form.
pub(super) fn join_script() -> Response {
    let script = include_str!("join.js");
    Response::new(200, "text/javascript; charset=utf-8", script)
}

/// The page that asks for the code mailed to `address`.
pub(super) fn code_page(address: &str, notice: &Notice) -> Response {
    let refused = notice.of(FormName::Proof);
    let code = Field {
        name: "code",
        label: "Code",
        hint: PROOF_HINT,
        input: PROOF,
        value: None,
    };
    let main = format!(
        "{}<section id=\"proof\"><h2>Check your mail</h2>\
<p>A code is on its way to {}. Type it here to make your account.</p>\
<form method=\"post\" action=\"/join/code\">{}<button>Create account</button></form>\
<form method=\"post\" action=\"/join/again\"><p class=\"hint\">Nothing after a minute? Look in your \
spam folder first.</p><button class=\"quiet\">Send another code</button></form></section>\
<p><a href=\"/join\">Start again with another address</a></p>",
        notice_line(notice),
        escape(address),
        code.html(FormName::Proof, refused),
    );
    let title = "<!--server-->: check your mail";
    signed_out(title, "Create an account", &main, "", notice.status())
}

/// The login name and the password typed twice, as `form` asks for them.
fn new_login(form: FormName, refused: Option<&Refusal>) -> String {
    let fields = [
        Field {
            name: "login",
            label: "Login name",
            hint: NEW_LOGIN_HINT,
            input: NEW_LOGIN,
            value: refused.map(|refusal| refusal.typed.as_str()),
        },
        Field {
            name: "password",
            label: "Password",
            hint: NEW_PASSWORD_HINT,
            input: NEW_PASSWORD,
            value: None,
        },
        Field {
            name: "password2",
            label: "Password again",
            hint: "",
            input: NEW_PASSWORD,
            value: None,
        },
    ];
    let fields = fields.iter().map(|field| field.html(form, refused));
    fields.collect()
}

/// The form of a new account (`/register`), with a code field in invite mode and the human check
/// when one is set.
fn sign_up_form(ups: &SignUps, notice: &Notice) -> String {
    let refused = notice.of(FormName::SignUp);
    let email = Field {
        name: "email",
        label: "Email address",
        hint: "We mail you a code to type here. Only the admin sees the address.",
        input: EMAIL,
        value: refused.map(|refusal| refusal.email.as_str()),
    };
    let player_name = Field {
        name: "name",
        label: "In-Game Name",
        hint: PLAYER_NAME_HINT,
        input: NEW_NAME,
        value: refused.map(|refusal| refusal.player_name.as_str()),
    };
    let invite = Field {
        name: "code",
        label: "Invite code",
        hint: "",
        input: CODE,
        value: None,
    };
    let by = ups.by.as_ref().map_or_else(String::new, |by| {
        format!(
            "<p>A friend's link brought you here.</p><input type=\"hidden\" name=\"by\" value=\"{}\">",
            escape(by)
        )
    });
    let invite = match ups.rules.admission().open {
        true => String::new(),
        false => invite.html(FormName::SignUp, refused),
    };
    format!(
        "<form method=\"post\" action=\"/register\">{by}{}{}{}{invite}{}{}<button>Mail me a code</button></form>\
<script src=\"/join.js\" defer></script>",
        player_name.html(FormName::SignUp, refused),
        email.html(FormName::SignUp, refused),
        new_login(FormName::SignUp, refused),
        before_sign_up(&ups.pages),
        human_check(ups, Action::SignUp),
    )
}

/// The links to the rules, privacy and terms pages in `pages`.
fn page_links(pages: &[SitePage]) -> String {
    if pages.is_empty() {
        return String::new();
    }
    let links = pages.iter().map(|page| {
        let (path, title) = (path_of(*page), title_of(*page));
        format!("<li><a href=\"{path}\">{title}</a></li>")
    });
    format!(
        "<nav class=\"pages\" aria-label=\"About this site\"><ul>{}</ul></nav>",
        links.collect::<String>()
    )
}

/// The rules, privacy or terms page, which says `text`.
pub(super) fn written_page(page: SitePage, text: &str, pages: &[SitePage]) -> Response {
    let title = title_of(page);
    let others: Vec<_> = pages
        .iter()
        .copied()
        .filter(|other| *other != page)
        .collect();
    let main = format!("{}{}", super::pages::html(text), page_links(&others));
    signed_out(&format!("<!--server-->: {title}"), title, &main, "", 200)
}

/// What a new player may read first, each page opened beside the form.
fn before_sign_up(pages: &[SitePage]) -> String {
    let links = pages.iter().map(|page| {
        let words = match page {
            SitePage::Rules => "rules",
            SitePage::Privacy => "privacy page",
            SitePage::Terms => "terms",
        };
        let path = path_of(*page);
        format!("<a href=\"{path}\" target=\"_blank\">{words}</a>")
    });
    match &links.collect::<Vec<_>>()[..] {
        [] => String::new(),
        [one] => format!("<p class=\"hint\">Read the {one} before you sign up.</p>"),
        [first @ .., last] => format!(
            "<p class=\"hint\">Read the {} and {last} before you sign up.</p>",
            first.join(", ")
        ),
    }
}

/// The human check's widget, when one is set.
fn human_check(ups: &SignUps, action: Action) -> String {
    let check = ups.captcha.as_ref().map(|key| {
        format!(
            "<div class=\"cf-turnstile\" data-sitekey=\"{}\" data-action=\"{}\"></div>\
<noscript><p class=\"error\">Turn on JavaScript for this page: the check that you are human needs \
it.</p></noscript>\
<script src=\"https://challenges.cloudflare.com/turnstile/v0/api.js\" async defer></script>",
            escape(key),
            action.word(),
        )
    });
    check.unwrap_or_default()
}

/// The page that asks whom to mail a way back in.
pub(super) fn forgot_page(ups: &SignUps, notice: &Notice) -> Response {
    let refused = notice.of(FormName::Forgot);
    let who = Field {
        name: "who",
        label: "Login name or email address",
        hint: "The address you gave for your account.",
        input: WHO,
        value: refused.map(|refusal| refusal.typed.as_str()),
    };
    let form = if ups.mails_back {
        format!(
            "<section id=\"forgot\"><h2>Get a mail</h2>\
<p>We mail you your login name and a link that sets a new password.</p>\
<form method=\"post\" action=\"/forgot\">{}{}<button>Mail me</button></form></section>",
            who.html(FormName::Forgot, refused),
            human_check(ups, Action::Forgot),
        )
    } else {
        String::new()
    };
    let main = format!(
        "{}{form}<section id=\"no-mail\"><h2>No mail after a few minutes?</h2>\
<p>Look in your spam folder first. If your account has no email address, ask your admin for a reset \
code.</p></section><p><a href=\"/signin\">Sign in</a></p>",
        notice_line(notice),
    );
    let page = signed_out(
        "<!--server-->: forgotten login",
        "Forgotten login name or password",
        &main,
        "",
        notice.status(),
    );
    if ups.mails_back && ups.captcha.is_some() {
        page.with_policy(CAPTCHA_POLICY)
            .with_referrer("strict-origin")
    } else {
        page
    }
}

/// `GET /reset.js`: the script of [`link_page`].
pub(super) fn reset_script() -> Response {
    let script = include_str!("reset.js");
    Response::new(200, "text/javascript; charset=utf-8", script)
}

/// The page a mailed link opens, whose script goes on with the link's key at once.
pub(super) fn link_page() -> Response {
    let token = Field {
        name: "token",
        label: "Key of the link",
        hint: "What comes after the # in the address of the link we mailed you.",
        input: LINK_KEY,
        value: None,
    };
    let main = format!(
        "<section id=\"link\"><h2>Set a new password</h2>\
<form method=\"post\" action=\"/reset\">{}<button>Go on</button></form></section>\
<script src=\"/reset.js\" defer></script><p><a href=\"/forgot\">Ask for another mail</a></p>",
        token.html(FormName::Link, None),
    );
    let title = "<!--server-->: set a new password";
    signed_out(title, "Set a new password", &main, "", 200).with_policy(LINK_POLICY)
}

/// The field of `form` for a 2FA code, from an authenticator app or from a mail, and for the
/// latter the form that has it mailed: it posts `hidden` to `mails_at`.
fn code_too(
    form: FormName,
    refused: Option<&Refusal>,
    app: bool,
    mails_at: &str,
    hidden: &str,
) -> (String, String) {
    let hint = if app {
        "Your authenticator app shows it. A recovery code works too."
    } else {
        "Get it with the button above. A recovery code works too."
    };
    let field = Field {
        name: "code",
        label: "2FA code",
        hint,
        input: CODE_TOO,
        value: None,
    };
    let again = if app {
        String::new()
    } else {
        format!(
            "<form method=\"post\" action=\"{mails_at}\">{hidden}\
<p class=\"hint\">Your account has 2FA, so we ask for a code from a mail.</p>\
<button class=\"quiet\">Mail me a code</button></form>"
        )
    };
    (field.html(form, refused), again)
}

/// The page that sets the password of `login_name`, whose mailed link has the key `token`; it asks
/// for the account's second step too, when it has one.
pub(super) fn reset_page(
    token: &str,
    login_name: &str,
    method: Option<&Method>,
    notice: &Notice,
) -> Response {
    let refused = notice.of(FormName::Reset);
    let token = format!(
        "<input type=\"hidden\" name=\"token\" value=\"{}\">",
        escape(token)
    );
    let fields = [
        Field {
            name: "password",
            label: "New password",
            hint: NEW_PASSWORD_HINT,
            input: NEW_PASSWORD,
            value: None,
        },
        Field {
            name: "password2",
            label: "New password again",
            hint: "",
            input: NEW_PASSWORD,
            value: None,
        },
    ];
    let fields = fields
        .iter()
        .map(|field| field.html(FormName::Reset, refused));
    let (code, again) = match method {
        None => (String::new(), String::new()),
        Some(method) => {
            let app = matches!(method, Method::App);
            code_too(FormName::Reset, refused, app, "/reset/code", &token)
        }
    };
    let name = escape(login_name);
    let main = format!(
        "{}<section id=\"reset\"><h2>Set a new password</h2>\
<p>Your login name is <strong>{name}</strong>.</p>{again}\
<form method=\"post\" action=\"/reset/password\">{token}\
<input type=\"text\" autocomplete=\"username\" value=\"{name}\" hidden>{}{code}\
<p class=\"hint\">This logs you out of the game and every browser, and withdraws your apps.</p>\
<button>Set password</button></form></section>",
        notice_line(notice),
        fields.collect::<String>(),
    );
    let title = "<!--server-->: set a new password";
    signed_out(title, "Set a new password", &main, "", notice.status())
}

/// The form of a setup or reset code (`/code`).
fn code_form(notice: &Notice) -> String {
    let refused = notice.of(FormName::Code);
    let code = Field {
        name: "code",
        label: "Code",
        hint: CODE_HINT,
        input: CODE,
        value: None,
    };
    format!(
        "<form method=\"post\" action=\"/code\">{}{}<button>Set my login</button></form>",
        code.html(FormName::Code, refused),
        new_login(FormName::Code, refused),
    )
}

/// A page of a browser not signed in.
fn signed_out(title: &str, heading: &str, main: &str, footer: &str, status: u16) -> Response {
    let footer = match footer {
        "" => String::new(),
        footer => format!("<footer>{footer}</footer>"),
    };
    document(title, &format!("<h1>{heading}</h1>"), main, &footer, status)
}

/// A new player's first login in the game, by the rules in force; nothing while sign-up is off.
/// `joining` on the sign-up page itself.
fn first_login(ups: &SignUps, joining: bool) -> String {
    let game = ups.in_game.admission();
    let start = match &ups.launcher {
        Some(at) => format!(
            "<li><a href=\"{}\">Download the launcher</a> and open it.</li>",
            escape(at.as_str())
        ),
        None => "<li>Start TRV from the LibreTRV launch kit your admin gave you.</li>".to_owned(),
    };
    let new_login = "<li>Type a new login name (3 to 24 letters, digits, _ - .) and password \
         (8 or more characters, not an easily guessed one) in the game&#39;s login window.</li>";
    let mut title = "Your first login in the game";
    let steps = if game.open {
        format!("{start}{new_login}<li>Type the name you want in game in the box that opens.</li>")
    } else if game.invites {
        if ups.new_here() {
            title = "Or sign up in the game";
        }
        format!(
            "{start}{new_login}<li>Type your invite code in the box that opens.</li>\
<li>Choose your name in game.</li>"
        )
    } else if ups.new_here() {
        let join = if joining {
            ""
        } else {
            "<li><a href=\"/join\">Create an account</a> on this site.</li>"
        };
        format!(
            "{join}{start}\
<li>Sign in with your login name and password, not your In-Game Name.</li>"
        )
    } else {
        return String::new();
    };
    format!("<section id=\"first\"><h2>{title}</h2><ol>{steps}</ol></section>")
}

/// How to get back in with a forgotten password; on this site too while it signs up.
fn forgot(ups: &SignUps) -> String {
    let mail = if ups.mails_back {
        "<p><a href=\"/forgot\">Get a mail</a> with your login name and a link that sets a new \
password.</p><p>No email address on your account? "
    } else {
        "<p>"
    };
    let here = if ups.here {
        " You can also <a href=\"/join#code\">use the code on this site</a>."
    } else {
        ""
    };
    format!(
        "<section id=\"forgot\"><h2>Forgot your password?</h2>\
{mail}Ask your admin for a reset code, then log in to the game with your login name and a new \
password, and type the code in the box that opens.{here}</p></section>"
    )
}

/// A signed-in player's page, its forms carrying `csrf`.
pub(super) fn account_page(view: &Overview, csrf: &str, notice: &Notice) -> Response {
    let csrf = format!("<input type=\"hidden\" name=\"csrf\" value=\"{csrf}\">");
    let (state, line) = match (&view.playing, view.last_login) {
        (Some(playing), _) => {
            let line = match &playing.place {
                Some(place) => format!(
                    "Playing for {}, now in {}",
                    span(view.now - playing.since),
                    escape(place)
                ),
                None => "Logging in to the game".to_owned(),
            };
            ("in", line)
        }
        (None, Some(at)) => (
            "out",
            format!("Not playing, last login {}", when(at, view.now)),
        ),
        (None, None) => ("out", "Not playing, no login in the game yet".to_owned()),
    };
    let header = format!(
        "<div class=\"plate {state}\"><span class=\"lamp\" aria-hidden=\"true\"></span>\
<h1>{}</h1><p>{line}</p>\
<form class=\"leave\" method=\"post\" action=\"/signout\">{csrf}\
<button class=\"quiet\">Sign out</button></form></div>",
        escape(view.called())
    );
    let email = email(view, &csrf, notice);
    let part = |feature, html: String| {
        if view.has(feature) {
            html
        } else {
            String::new()
        }
    };
    let jump = |feature, link| if view.has(feature) { link } else { "" };
    let delete = match view.has(Feature::AccountDeletion) || view.erased_at.is_some() {
        true => delete(view, &csrf, notice.of(FormName::Delete)),
        false => String::new(),
    };
    let bans = part(
        Feature::Appeals,
        appeal::section(view, &csrf, notice.of(FormName::Appeal)),
    );
    let main = format!(
        "<nav class=\"jump\" aria-label=\"On this page\"><ul>\
{}<li><a href=\"#about\">Overview</a></li>{}{}<li><a href=\"#devices\">Your devices</a></li>\
{}<li><a href=\"#password\">Password</a></li>{}{}{}\
<li><a href=\"#privacy\">Privacy</a></li>{}<li><a href=\"#apps\">Apps</a></li>{}{}{}</ul></nav>{}{}{}{}{}{}{}{}{}{}{}{}{}{}{}{}{}{}",
        if bans.is_empty() {
            ""
        } else {
            "<li><a href=\"#bans\">Ban</a></li>"
        },
        jump(
            Feature::RedeemPage,
            "<li><a href=\"#redeem\">Redeem a code</a></li>"
        ),
        jump(
            Feature::InviteLinks,
            "<li><a href=\"#invite\">Invite friends</a></li>"
        ),
        jump(
            Feature::NameChange,
            "<li><a href=\"#name\">In-Game Name</a></li>"
        ),
        jump(
            Feature::Passkeys,
            "<li><a href=\"#passkeys\">Passkeys</a></li>"
        ),
        if view.two_factor_on {
            "<li><a href=\"#two-factor\">2FA</a></li>"
        } else {
            ""
        },
        if email.is_empty() {
            ""
        } else {
            "<li><a href=\"#email\">Email</a></li>"
        },
        jump(
            Feature::StreamOverlay,
            "<li><a href=\"#overlay\">Stream overlay</a></li>"
        ),
        jump(
            Feature::Devices,
            "<li><a href=\"#history\">Security history</a></li>"
        ),
        jump(
            Feature::DataDownload,
            "<li><a href=\"#data\">Your data</a></li>"
        ),
        if delete.is_empty() {
            ""
        } else {
            "<li><a href=\"#delete\">Delete account</a></li>"
        },
        notice_line(notice),
        held(view),
        bans,
        about(view),
        part(
            Feature::RedeemPage,
            invites::redeem(&csrf, notice.of(FormName::Redeem))
        ),
        part(Feature::InviteLinks, invites::section(view, &csrf)),
        security::devices(view, &csrf),
        part(
            Feature::NameChange,
            name(view, &csrf, notice.of(FormName::Name))
        ),
        password(view, &csrf, notice.of(FormName::Password)),
        part(
            Feature::Passkeys,
            passkeys::section(
                view,
                &csrf,
                (
                    notice.of(FormName::Passkey),
                    notice.of(FormName::PasskeyOff)
                )
            )
        ),
        two_factor(view, &csrf, notice),
        email,
        privacy(view, &csrf),
        part(Feature::StreamOverlay, super::overlay::section(view, &csrf)),
        apps(view, &csrf),
        part(Feature::Devices, security::history(view)),
        part(Feature::DataDownload, data(&csrf)),
        delete,
    );
    let footer = match page_links(&view.pages) {
        links if links.is_empty() => links,
        links => format!("<footer>{links}</footer>"),
    };
    document(TITLE, &header, &main, &footer, notice.status())
}

/// What keeps the player from something now, lit above the sections.
fn held(view: &Overview) -> String {
    let mut lines = Vec::new();
    if !view.approved {
        lines.push("Your account waits for the admin to let you in.".to_owned());
    }
    if let Some(at) = view.erased_at {
        lines.push(format!(
            "Your account will be deleted {}. <a href=\"#delete\">Keep it</a>",
            when(at, view.now)
        ));
    }
    lines.extend(view.sanctions.iter().map(|row| {
        let ends = match row.ends_at {
            Some(at) => format!("ends {}", when(at, view.now)),
            None => "no end set".to_owned(),
        };
        let more = match (&row.kind, &row.told) {
            (SanctionKind::Ban, _) if view.has(Feature::Appeals) => {
                " <a href=\"#bans\">Reason and appeal</a>".to_owned()
            }
            (_, Some(told)) => format!(" Reason: {}", escape(told)),
            _ => String::new(),
        };
        format!("{}, {ends}.{more}", sanction(row))
    }));
    if lines.is_empty() {
        return String::new();
    }
    format!(
        "<div class=\"notice held\"><span class=\"lamp\" aria-hidden=\"true\"></span>\
<ul><li>{}</li></ul></div>",
        lines.join("</li><li>")
    )
}

fn about(view: &Overview) -> String {
    let clubs = view.clubs.iter().map(|(name, rank)| {
        let rank = rank_name(*rank);
        format!("<li>{}, {rank}</li>", escape(name))
    });
    let clubs = match view.clubs.len() {
        0 => "None".to_owned(),
        _ => format!("<ul>{}</ul>", clubs.collect::<String>()),
    };
    let chosen = view.name.as_deref().map(escape);
    let last = view.last_login.map(|at| when(at, view.now));
    let facts = [
        (
            "In-Game Name",
            chosen.unwrap_or_else(|| "Not chosen yet".into()),
        ),
        ("Login name", escape(&view.login_name)),
        ("Account number", view.account.0.to_string()),
        ("Member since", when(view.member_since, view.now)),
        (
            "Last login in the game",
            last.unwrap_or_else(|| "Never".into()),
        ),
        ("Mastery Rank", view.mastery.to_string()),
        ("Credits", grouped(view.credits)),
        ("Cubits", grouped(view.cubits)),
        ("Clubs", clubs),
    ];
    let facts = facts
        .into_iter()
        .map(|(term, fact)| format!("<div><dt>{term}</dt><dd>{fact}</dd></div>"));
    let collections = match view.has(Feature::CollectionTracker) {
        true => "<p><a href=\"/collections\">Your collections</a></p>",
        false => "",
    };
    format!(
        "<section id=\"about\"><h2>Overview</h2><dl class=\"facts\">{}</dl>\
<p class=\"hint\">Mastery Rank, credits and cubits are as the game last saved them.</p>{collections}</section>",
        facts.collect::<String>()
    )
}

fn name(view: &Overview, csrf: &str, refused: Option<&Refusal>) -> String {
    if let Some(next) = view.next_rename {
        return format!(
            "<section id=\"name\"><h2>In-Game Name</h2><p>Other players see this name.</p>\
<p>You can change it again {}.</p></section>",
            when(next, view.now)
        );
    }
    let field = Field {
        name: "name",
        label: "New name",
        hint: "3 to 19 letters, digits or underscores.",
        input: NEW_NAME,
        value: refused.map(|refusal| refusal.typed.as_str()),
    };
    let playing = match view.playing {
        Some(_) => "<p class=\"hint\">This logs you out of the game.</p>",
        None => "",
    };
    format!(
        "<section id=\"name\"><h2>In-Game Name</h2><p>Other players see this name. After a change \
you wait 30 days for the next, and nobody else gets the old name in that time.</p>\
<details class=\"change\"{}>{}\
<form method=\"post\" action=\"/name\">{csrf}{}{playing}<button>Change name</button></form>\
</details></section>",
        open(refused),
        unfolds("Change name"),
        field.html(FormName::Name, refused),
    )
}

fn password(view: &Overview, csrf: &str, refused: Option<&Refusal>) -> String {
    let fields = [
        Field {
            name: "password",
            label: "Password now",
            hint: "",
            input: PASSWORD,
            value: None,
        },
        Field {
            name: "new_password",
            label: "New password",
            hint: NEW_PASSWORD_HINT,
            input: NEW_PASSWORD,
            value: None,
        },
        Field {
            name: "new_password2",
            label: "New password again",
            hint: "",
            input: NEW_PASSWORD,
            value: None,
        },
    ];
    let fields = fields
        .iter()
        .map(|field| field.html(FormName::Password, refused));
    // The hidden login name tells a password manager whose password this is.
    format!(
        "<section id=\"password\"><h2>Password</h2>\
<p>You type it here and in the game&#39;s login window.</p>\
<details class=\"change\"{}>{}\
<form method=\"post\" action=\"/password\">{csrf}\
<input type=\"text\" autocomplete=\"username\" value=\"{}\" hidden>{}\
<p class=\"hint\">This logs you out of the game and every other browser, and withdraws your apps.</p>\
<button>Change password</button></form></details></section>",
        open(refused),
        unfolds("Change password"),
        escape(&view.login_name),
        fields.collect::<String>(),
    )
}

const PASSWORD_FIELD: Field<'static> = Field {
    name: "password",
    label: "Password",
    hint: "",
    input: PASSWORD,
    value: None,
};

const SECOND_CODE: Field<'static> = Field {
    name: "code",
    label: "Code",
    hint: "",
    input: PROOF,
    value: None,
};

/// The account's second step, while an admin lets accounts have one.
fn two_factor(view: &Overview, csrf: &str, notice: &Notice) -> String {
    if !view.two_factor_on {
        return String::new();
    }
    let now = match &view.two_factor {
        None => {
            "<p>With 2FA, signing in asks for a code after your password, so that nobody gets in \
with your password alone.</p>"
                .to_owned()
        }
        Some(set) => {
            let from = match (&set.secret, &view.email) {
                (Some(_), _) => "your authenticator app".to_owned(),
                (None, Some(email)) => format!("mails to {}", escape(email)),
                (None, None) => "mails to you".to_owned(),
            };
            let left = match set.recovery {
                0 => "no recovery codes left".to_owned(),
                1 => "1 recovery code left".to_owned(),
                n => format!("{n} recovery codes left"),
            };
            format!("<p>2FA is on. Your codes come from {from}, and you have {left}.</p>")
        }
    };
    let proof = view.setting_up.as_ref().map(|what| {
        let how = match what {
            SettingUp::App(secret) => scan(view, secret),
            SettingUp::Email(address) => format!(
                "<p>A code is on its way to {}. Type it here.</p>",
                escape(address)
            ),
        };
        format!(
            "<div class=\"set-up\">{how}<form method=\"post\" action=\"/two-factor/code\">{csrf}{}\
<button>Turn on 2FA</button></form></div>",
            SECOND_CODE.html(FormName::TwoFactorCode, notice.of(FormName::TwoFactorCode)),
        )
    });
    let email = match &view.email {
        Some(email) if view.mails => format!(
            "<li><input type=\"radio\" id=\"by-email\" name=\"how\" value=\"email\">\
<label for=\"by-email\">Mails to {}</label></li>",
            escape(email)
        ),
        _ => String::new(),
    };
    let refused = notice.of(FormName::TwoFactor);
    let start = format!(
        "<details class=\"change\"{}>{}<form method=\"post\" action=\"/two-factor\">{csrf}\
<fieldset class=\"scopes\"><legend>Get your codes from</legend><ul>\
<li><input type=\"radio\" id=\"by-app\" name=\"how\" value=\"app\" checked>\
<label for=\"by-app\">An authenticator app on your phone</label></li>{email}</ul></fieldset>{}\
<p class=\"hint\">Turning it on signs out the launcher, your other browsers and your apps.</p>\
<button>Go on</button></form></details>",
        open(refused),
        unfolds(if view.setting_up.is_some() {
            "Start again"
        } else if view.two_factor.is_some() {
            "Change where codes come from"
        } else {
            "Set up 2FA"
        }),
        PASSWORD_FIELD.html(FormName::TwoFactor, refused),
    );
    let one = |form: FormName, label: &str, hint: &str, action: &str| {
        let refused = notice.of(form);
        format!(
            "<details class=\"change\"{}>{}<form method=\"post\" action=\"{action}\">{csrf}{}\
<p class=\"hint\">{hint}</p><button>{label}</button></form></details>",
            open(refused),
            unfolds(label),
            PASSWORD_FIELD.html(form, refused),
        )
    };
    let rest = view.two_factor.as_ref().map(|_| {
        [
            one(
                FormName::Recovery,
                "Get new recovery codes",
                "The ones you have stop working.",
                "/two-factor/recovery",
            ),
            one(
                FormName::TwoFactorOff,
                "Turn off 2FA",
                "Your password alone signs you in then.",
                "/two-factor/off",
            ),
        ]
        .concat()
    });
    format!(
        "<section id=\"two-factor\"><h2>Two-factor sign-in (2FA)</h2>{now}{}{start}{}</section>",
        proof.unwrap_or_default(),
        rest.unwrap_or_default(),
    )
}

/// What an authenticator app scans or takes typed.
fn scan(view: &Overview, secret: &AppSecret) -> String {
    format!(
        "<p>Scan this with your authenticator app, then type the code it shows.</p>{}\
<p class=\"hint\">Cannot scan it? Type this key into the app: <strong class=\"key\">{}</strong></p>",
        picture(&app_address(view, secret)),
        app_key(secret).as_str(),
    )
}

/// `secret` as a player types it into an app.
pub(super) fn app_key(secret: &AppSecret) -> Zeroizing<String> {
    let key = secret_text(secret);
    let groups: Vec<&str> = (0..key.len())
        .step_by(4)
        .filter_map(|at| key.get(at..at + 4))
        .collect();
    Zeroizing::new(groups.join(" "))
}

/// The address that an authenticator app scans.
pub(super) fn app_address(view: &Overview, secret: &AppSecret) -> Zeroizing<String> {
    let encoded = |text: &str| {
        text.bytes().fold(String::new(), |mut out, byte| {
            if byte.is_ascii_alphanumeric() {
                out.push(char::from(byte));
            } else {
                let _ = write!(out, "%{byte:02X}");
            }
            out
        })
    };
    let (server, login) = (encoded(&view.server), encoded(&view.login_name));
    Zeroizing::new(format!(
        "otpauth://totp/{server}:{login}?secret={}&issuer={server}",
        *secret_text(secret)
    ))
}

/// `text` as a QR code.
fn picture(text: &str) -> String {
    let Ok(code) = QrCode::encode_text(text, QrCodeEcc::Medium) else {
        return String::new();
    };
    let size = code.size();
    let mut dark = String::new();
    for y in 0..size {
        for x in (0..size).filter(|&x| code.get_module(x, y)) {
            let _ = write!(dark, "M{x} {y}h1v1h-1z");
        }
    }
    let whole = size + 8;
    format!(
        "<svg class=\"scan\" role=\"img\" aria-label=\"QR code for your authenticator app\" \
viewBox=\"-4 -4 {whole} {whole}\" shape-rendering=\"crispEdges\">\
<path fill=\"#fff\" d=\"M-4-4h{whole}v{whole}h-{whole}z\"/><path fill=\"#000\" d=\"{dark}\"/></svg>"
    )
}

/// The page that asks for the code after the password.
pub(super) fn second_step_page(method: &Method, trusts: bool, notice: &Notice) -> Response {
    let refused = notice.of(FormName::SecondStep);
    let (how, again) = match method {
        Method::App => (
            "<p>Type the code that your authenticator app shows.</p>".to_owned(),
            "",
        ),
        Method::Email(address) => (
            format!("<p>Type the code that we mail to {}.</p>", escape(address)),
            "<form method=\"post\" action=\"/signin/again\"><p class=\"hint\">Nothing after a minute? \
Look in your spam folder first.</p><button class=\"quiet\">Send another code</button></form>",
        ),
    };
    let trust = match trusts {
        true => {
            "<ul class=\"scopes\"><li><input type=\"checkbox\" id=\"trust\" name=\"trust\" value=\"1\">\
<label for=\"trust\">Do not ask this browser for a code for 30 days</label></li></ul>"
        }
        false => "",
    };
    let main = format!(
        "{}<section id=\"second-step\"><h2>Type your code</h2>{how}\
<form method=\"post\" action=\"/signin/code\">{}{trust}<button>Sign in</button></form>{again}</section>\
<section id=\"lost\"><h2>No way to get a code?</h2>\
<p>Type one of your recovery codes instead. Without those either, ask the admin to turn off 2FA for \
your account.</p></section><p><a href=\"/signin\">Sign in to another account</a></p>",
        notice_line(notice),
        Field {
            input: SECOND_STEP,
            ..SECOND_CODE
        }
        .html(FormName::SecondStep, refused),
    );
    let title = "<!--server-->: type your code";
    signed_out(title, "Your account", &main, "", notice.status())
}

/// The page that shows recovery codes, this once; `turned_on` when they came with 2FA.
pub(super) fn recovery_page(codes: &[String], turned_on: bool) -> Response {
    let list: String = codes
        .iter()
        .map(|code| format!("<li>{}</li>", escape(code)))
        .collect();
    let done = if turned_on {
        "2FA is on."
    } else {
        "Your old recovery codes no longer work."
    };
    let main = format!(
        "{}<section id=\"recovery\"><h2>Keep your recovery codes</h2>\
<p>If you lose your phone or your mail, one of these signs you in instead of a code. Each works once. \
Print them or write them down: this page shows them only now.</p><ul class=\"codes\">{list}</ul>\
<p><a class=\"button\" href=\"/#two-factor\">I have kept them</a></p></section>",
        notice_line(&Notice::Done(done)),
    );
    signed_out(
        "<!--server-->: recovery codes",
        "Your account",
        &main,
        "",
        200,
    )
}

/// The account's email address and, while this site can mail, its change; nothing for a player who
/// has no address and cannot give one.
fn email(view: &Overview, csrf: &str, notice: &Notice) -> String {
    let now = match (&view.email, view.mails) {
        (Some(email), _) => format!(
            "<p>Your address is {}. Only the admin sees it.</p>",
            escape(email)
        ),
        (None, true) => {
            "<p>Your account has no address yet. Only the admin will see it.</p>".into()
        }
        (None, false) => return String::new(),
    };
    if !view.mails {
        return format!("<section id=\"email\"><h2>Email</h2>{now}</section>");
    }
    let proof = view.proving.as_ref().map(|address| {
        let refused = notice.of(FormName::EmailProof);
        let code = Field {
            name: "code",
            label: "Code",
            hint: PROOF_HINT,
            input: PROOF,
            value: None,
        };
        format!(
            "<p>A code is on its way to {}. Type it here to use that address.</p>\
<form method=\"post\" action=\"/email/code\">{csrf}{}<button>Use this address</button></form>",
            escape(address),
            code.html(FormName::EmailProof, refused),
        )
    });
    let refused = notice.of(FormName::Email);
    let fields = [
        Field {
            name: "email",
            label: "New address",
            hint: "We mail a code there to check that it is yours.",
            input: EMAIL,
            value: refused.map(|refusal| refusal.email.as_str()),
        },
        Field {
            name: "password",
            label: "Password",
            hint: "",
            input: PASSWORD,
            value: None,
        },
    ];
    let fields = fields
        .iter()
        .map(|field| field.html(FormName::Email, refused));
    let label = if view.email.is_some() {
        "Change address"
    } else {
        "Add an address"
    };
    format!(
        "<section id=\"email\"><h2>Email</h2>{now}{}<details class=\"change\"{}>{}\
<form method=\"post\" action=\"/email\">{csrf}{}<button>Mail me a code</button></form></details>{}</section>",
        proof.unwrap_or_default(),
        open(refused),
        unfolds(label),
        fields.collect::<String>(),
        news_mail(view, csrf),
    )
}

/// The player's choice to get news by mail, once it has an address.
fn news_mail(view: &Overview, csrf: &str) -> String {
    if !view.has(Feature::PlayerMail) || view.email.is_none() {
        return String::new();
    }
    let on = if view.news_mail { " checked" } else { "" };
    format!(
        "<form method=\"post\" action=\"/news-mail\">{csrf}\
<fieldset class=\"scopes\"><legend>News by mail</legend><ul><li>\
<input type=\"checkbox\" id=\"news\" name=\"news\" value=\"1\"{on}>\
<label for=\"news\">Mail me news about this server</label></li></ul></fieldset>\
<p class=\"hint\">Each mail has a link that ends it.</p><button>Save</button></form>"
    )
}

/// The page of a news mail's link, which ends the news of who has `key`; once that is `done` it says so.
pub(super) fn stop_news_page(key: &str, done: bool) -> Response {
    let main = if done {
        "<section><p>You get no more news by mail. You can turn it on again on your account page.</p>\
<p><a href=\"/\">Go to the front page</a></p></section>"
            .to_owned()
    } else {
        format!(
            "<section><p>You agreed to news by mail on your account page.</p>\
<form method=\"post\" action=\"{}?key={}\"><button>Mail me no more news</button></form></section>",
            crate::mailing::STOP,
            escape(key)
        )
    };
    signed_out(
        "<!--server-->: news by mail",
        "News by mail",
        &main,
        "",
        200,
    )
}

/// What strangers see of the player.
fn privacy(view: &Overview, csrf: &str) -> String {
    let choice = |name: &str, on: bool, text: &str| {
        let on = if on { " checked" } else { "" };
        format!(
            "<li><input type=\"checkbox\" id=\"{name}\" name=\"{name}\" value=\"1\"{on}>\
<label for=\"{name}\">{text}</label></li>"
        )
    };
    let (asks_maps, maps) = match view.has(Feature::WorldMap) {
        true => (
            "<input type=\"hidden\" name=\"asks_maps\" value=\"1\">",
            choice(
                "on_maps",
                view.shows.on_maps,
                "Show me on public maps: an admin or event host can make a link to the live map of a world, and \
people with such a link see my In-Game Name and where I am in that world",
            ),
        ),
        false => ("", String::new()),
    };
    format!(
        "<section id=\"privacy\"><h2>Privacy</h2>\
<form method=\"post\" action=\"/privacy\">{csrf}{asks_maps}\
<fieldset class=\"scopes\"><legend>What others see outside the game</legend><ul>{}{}{}</ul></fieldset>\
<p class=\"hint\">Your profile is your In-Game Name, account number, classes, mastery, power rank, badges, titles and \
club. The leaderboards in the game always have you.</p><button>Save</button></form></section>",
        choice(
            "public_profile",
            view.shows.profile,
            "Anyone may see my profile"
        ),
        choice(
            "off_boards",
            view.shows.off_boards,
            "Leave me off public leaderboards"
        ),
        maps,
    )
}

/// The apps the player allows, each with its way out.
fn apps(view: &Overview, csrf: &str) -> String {
    let rows = view.apps.iter().map(|grant| {
        let sees = grant.scopes.iter().map(|scope| {
            let known = scope.parse::<ApiScope>().map(ApiScope::text);
            format!("<li>{}</li>", escape(known.unwrap_or(scope)))
        });
        let used = grant.used_at.map(|at| when(at, view.now));
        format!(
            "<tr><td data-label=\"App\">{}</td><td data-label=\"May see\"><ul>{}</ul></td>\
<td data-label=\"Allowed\">{}</td><td data-label=\"Last used\">{}</td>\
<td><form method=\"post\" action=\"/apps/withdraw\">{csrf}\
<input type=\"hidden\" name=\"app\" value=\"{}\">\
<button class=\"quiet\" aria-label=\"Withdraw {}\">Withdraw</button></form></td></tr>",
            escape(&grant.name),
            sees.collect::<String>(),
            when(grant.granted_at, view.now),
            used.unwrap_or_else(|| "Not yet".into()),
            grant.app,
            escape(&grant.name),
        )
    });
    let table = match view.apps.len() {
        0 => "<p>No app may read your data.</p>".to_owned(),
        _ => format!(
            "<p>You let these apps read your data. A withdrawn app can read nothing more.</p>\
<table><thead><tr><th scope=\"col\">App</th><th scope=\"col\">May see</th>\
<th scope=\"col\">Allowed</th><th scope=\"col\">Last used</th><th scope=\"col\">Withdraw</th></tr></thead>\
<tbody>{}</tbody></table>",
            rows.collect::<String>()
        ),
    };
    let own = match view.has(Feature::AppRequests) {
        true => "<p><a href=\"/developer\">Make your own app</a></p>",
        false => "",
    };
    format!(
        "<section id=\"apps\"><h2>Apps</h2>{table}\
{own}</section>"
    )
}

/// An app's question to a player.
pub(super) struct Asking<'a> {
    pub(super) app: &'a App,
    /// The player's name.
    pub(super) player: &'a str,
    pub(super) way: Way<'a>,
    pub(super) scopes: &'a [ApiScope],
    /// The query the app sent or the code its device shows, which the form carries back.
    pub(super) query: &'a str,
}

/// How a player's answer gets to the app.
pub(super) enum Way<'a> {
    /// The browser goes back to this address.
    Back(&'a RedirectAddress),
    /// The app asks for it from another device.
    Device,
}

/// The consent page's field of `scope`.
pub(super) fn scope_field(scope: ApiScope) -> String {
    format!("see_{scope}")
}

/// The page that asks a player what an app may see.
pub(super) fn consent_page(asking: &Asking<'_>, csrf: &str, notice: &Notice) -> Response {
    let app = asking.app;
    let name = escape(&app.name);
    let signs_in = asking.scopes.contains(&ApiScope::Openid);
    let ticks = asking
        .scopes
        .iter()
        .filter(|scope| **scope != ApiScope::Openid);
    let scopes = ticks.map(|scope| {
        let field = scope_field(*scope);
        format!(
            "<li><input type=\"checkbox\" id=\"{field}\" name=\"{field}\" value=\"1\" checked>\
<label for=\"{field}\">{}</label></li>",
            escape(scope.text())
        )
    });
    let scopes = scopes.collect::<String>();
    let scopes = match scopes.as_str() {
        "" => String::new(),
        list => format!(
            "<fieldset class=\"scopes\"><legend>It may see</legend><ul>{list}</ul></fieldset>"
        ),
    };
    let (title, asks, who) = match signs_in {
        true => (
            format!("Sign in to {name}?"),
            "wants to sign you in",
            "<p>It learns who you are: your In-Game Name and account number.</p>",
        ),
        false => ("Share your data?".to_owned(), "asks to see your data", ""),
    };
    let harm = match signs_in {
        true => "they would be signed in as you",
        false => "they would see your data",
    };
    let homepage = app.homepage.as_deref().map(|page| {
        let page = escape(page);
        format!("<p>Its page is <a href=\"{page}\" rel=\"noreferrer\">{page}</a>.</p>")
    });
    let (action, field, back) = match &asking.way {
        Way::Back(redirect) => (super::api::AUTHORIZE, "request", Some(redirect.source())),
        Way::Device => (super::api::DEVICE, "user_code", None),
    };
    let verified = if app.verified {
        "<p class=\"notice\" role=\"note\">Verified: the admins of this server know who makes this app.</p>"
    } else {
        ""
    };
    let query = escape(asking.query);
    let (warning, leads) = match &back {
        Some(back) => (
            String::new(),
            format!("You go back to {}.", escape(back.trim_end_matches(':'))),
        ),
        None => (
            format!(
                "<p class=\"notice\" role=\"note\">Only go on if you started this yourself, just now, and your \
device shows the code {query}. If someone sent you the code or a link, refuse: {harm}.</p>"
            ),
            "Then you go on at your device.".to_owned(),
        ),
    };
    let main = format!(
        "{}<section id=\"consent\"><h2>{name} {asks}</h2>{verified}{warning}<p>{}</p>{}{who}\
<form method=\"post\" action=\"{action}\">\
<input type=\"hidden\" name=\"csrf\" value=\"{csrf}\">\
<input type=\"hidden\" name=\"{field}\" value=\"{query}\">\
{scopes}<p class=\"hint\">It never sees your login name, email address or password, and it can change nothing. \
You can withdraw it on your account page at any time.</p>\
<p class=\"hint\">{leads}</p>\
<div class=\"answers\"><button name=\"answer\" value=\"allow\">Allow</button>\
<button class=\"quiet\" name=\"answer\" value=\"refuse\">Refuse</button></div></form></section>",
        notice_line(notice),
        escape(&app.about),
        homepage.unwrap_or_default(),
    );
    let header = format!(
        "<h1>{title}</h1><p>You are signed in as {}.</p>",
        escape(asking.player)
    );
    let page = document(
        &match signs_in {
            true => format!("<!--server-->: sign in to {name}?"),
            false => "<!--server-->: share your data?".to_owned(),
        },
        &header,
        &main,
        "",
        notice.status(),
    );
    let Some(back) = back else { return page };
    // A browser holds a form's redirect to the policy too.
    let own = format!("form-action 'self' {back}");
    page.with_policy(PAGE_POLICY.replace("form-action 'self'", &own))
}

/// The page where a player types the `code` that another device shows.
pub(super) fn device_page(code: &str, csrf: &str, notice: &Notice) -> Response {
    let main = format!(
        "{}<section id=\"device\"><h2>Type the code</h2>\
<p>An app on another device shows a code of 8 letters.</p>\
<form method=\"post\" action=\"{}\"><input type=\"hidden\" name=\"csrf\" value=\"{csrf}\">\
<label for=\"user_code\">Code</label>\
<input id=\"user_code\" name=\"user_code\" value=\"{}\" {CODE} required maxlength=\"12\" \
aria-describedby=\"user_code-hint\">\
<p class=\"hint\" id=\"user_code-hint\">Only type a code of an app that you started yourself.</p>\
<button>Continue</button></form></section>",
        notice_line(notice),
        super::api::DEVICE,
        escape(code),
    );
    let title = "<!--server-->: connect a device";
    signed_out(title, "Connect a device", &main, "", notice.status())
}

/// The page after a player answered the app `app` of another device.
pub(super) fn device_done_page(app: &str, allowed: bool) -> Response {
    let app = escape(app);
    let said = if allowed {
        format!("{app} may see what you ticked. Go on at your device.")
    } else {
        format!("{app} sees nothing.")
    };
    let main = format!(
        "<p class=\"notice done\" role=\"status\">{said}</p><p><a href=\"/\">To your account</a></p>"
    );
    signed_out(
        "<!--server-->: connect a device",
        "Connect a device",
        &main,
        "",
        200,
    )
}

/// The page of an app's question that goes nowhere.
pub(super) fn wrong_ask_page(status: u16, why: &str) -> Response {
    let main = format!(
        "{}<p>Nothing was shared. Go back to the app and try again, or tell its maker.</p>\
<p><a href=\"/\">To your account</a></p>",
        notice_line(&whole(status, why))
    );
    signed_out(
        "<!--server-->: this app cannot ask",
        "Your account",
        &main,
        "",
        status,
    )
}

/// A page that goes on to `address`, of this site.
pub(super) fn onward_page(address: &str) -> Response {
    let main = format!("<p><a href=\"{}\">Continue</a></p>", escape(address));
    signed_out(SERVER, "Your account", &main, "", 200)
        .with_header("Refresh", format!("0; url={address}"))
}

/// The page of the API; `scripted` when it can send requests.
pub(super) fn api_page(server: &str, main: &str, scripted: bool) -> Response {
    let header = format!("<h1>API</h1><p>Data of {}, as JSON.</p>", escape(server));
    let page = document("<!--server--> API", &header, main, "", 200);
    if scripted {
        page.with_policy(JOIN_POLICY)
    } else {
        page
    }
}

fn data(csrf: &str) -> String {
    format!(
        "<section id=\"data\"><h2>Your data</h2>\
<p>Download your characters, items, currency, clubs and logins as a JSON file, without friends, \
trades and moderation records.</p>\
<form method=\"post\" action=\"/data\">{csrf}<button class=\"quiet\">Download your data</button></form></section>"
    )
}

fn delete(view: &Overview, csrf: &str, refused: Option<&Refusal>) -> String {
    if let Some(at) = view.erased_at {
        return format!(
            "<section id=\"delete\"><h2>Delete account</h2>\
<p>Your account will be deleted {}, once you are out of the game. Until then it works as before.</p>\
<form method=\"post\" action=\"/keep\">{csrf}<button>Keep my account</button></form></section>",
            when(at, view.now)
        );
    }
    if !view.sanctions.is_empty() {
        return "<section id=\"delete\" class=\"danger\"><h2>Delete account</h2>\
<p>Your characters, items and login are erased for good. You can delete it once your restrictions \
end.</p></section>"
            .to_owned();
    }
    let method = view.two_factor.as_ref().filter(|_| view.two_factor_on);
    let (code, again) = match method.map(|set| set.secret.is_some()) {
        None => (String::new(), String::new()),
        Some(app) => code_too(FormName::Delete, refused, app, "/delete/code", csrf),
    };
    let confirm = format!("Type {} to confirm", view.called());
    let fields = [
        Field {
            name: "password",
            label: "Password",
            hint: "",
            input: PASSWORD,
            value: None,
        },
        Field {
            name: "name",
            label: &confirm,
            hint: "",
            input: NAME_AGAIN,
            value: refused.map(|refusal| refusal.typed.as_str()),
        },
    ];
    let fields = fields
        .iter()
        .map(|field| field.html(FormName::Delete, refused));
    format!(
        "<section id=\"delete\" class=\"danger\"><h2>Delete account</h2>\
<p>Your characters, items and login are erased for good, 7 days after you ask. You can change your \
mind until then.</p>\
<details class=\"change\"{}>{}{again}\
<form method=\"post\" action=\"/delete\">{csrf}{}{code}\
<p class=\"hint\">Currency, trade and club records stay under your account number, without your \
name.</p><button class=\"danger\">Delete account</button></form></details></section>",
        open(refused),
        unfolds("Delete this account"),
        fields.collect::<String>(),
    )
}

/// One field of a form.
struct Field<'a> {
    name: &'static str,
    label: &'a str,
    /// What it takes, empty for nothing to say.
    hint: &'a str,
    /// The input's type and rules.
    input: &'a str,
    value: Option<&'a str>,
}

impl Field<'_> {
    fn html(&self, form: FormName, refused: Option<&Refusal>) -> String {
        let id = format!("{}-{}", form.word(), self.name);
        let refused = refused.filter(|refusal| refusal.field == Some(self.name));
        let mut lines = String::new();
        let mut described = Vec::new();
        if !self.hint.is_empty() {
            let hint = escape(self.hint);
            let _ = write!(lines, "<p class=\"hint\" id=\"{id}-hint\">{hint}</p>");
            described.push(format!("{id}-hint"));
        }
        if let Some(refusal) = refused {
            let why = escape(&refusal.why);
            let _ = write!(lines, "<p class=\"error\" id=\"{id}-error\">{why}</p>");
            described.push(format!("{id}-error"));
        }
        let mut input = self.input.to_owned();
        if let Some(value) = self.value {
            let _ = write!(input, " value=\"{}\"", escape(value));
        }
        if !described.is_empty() {
            let _ = write!(input, " aria-describedby=\"{}\"", described.join(" "));
        }
        if refused.is_some() {
            input.push_str(" aria-invalid=\"true\" autofocus");
        }
        format!(
            "<div class=\"field\"><label for=\"{id}\">{}</label>\
<input id=\"{id}\" name=\"{}\" {input} required>{lines}</div>",
            escape(self.label),
            self.name,
        )
    }
}

/// The site's notice, a paragraph per line; blank lines are passed over.
fn site_notice(ups: &SignUps) -> String {
    let Some(notice) = &ups.site_notice else {
        return String::new();
    };
    let lines = notice.lines().filter(|line| !line.trim().is_empty());
    let lines: String = lines
        .map(|line| format!("<p>{}</p>", escape(line)))
        .collect();
    format!("<section class=\"site-notice\" aria-label=\"Notice\">{lines}</section>")
}

/// The line above the sections. A refusal beside a field is told here too, with the way to it.
fn notice_line(notice: &Notice) -> String {
    let refusal = match notice {
        Notice::None => return String::new(),
        Notice::Done(text) => {
            let text = escape(text);
            return format!("<p class=\"notice done\" role=\"status\">{text}</p>");
        }
        Notice::Refused(refusal) => refusal,
    };
    let text = match (refusal.form, refusal.field) {
        (Some(form), Some(field)) => {
            let what = match form {
                FormName::SignIn => "You are not signed in.",
                FormName::SignUp => "Your account was not made.",
                FormName::Proof => "Your account is not made yet.",
                FormName::Code => "Your login was not set.",
                FormName::Name => "Your name was not changed.",
                FormName::Password => "Your password was not changed.",
                FormName::Email | FormName::EmailProof => "Your email address was not changed.",
                FormName::Delete => "Your account was not deleted.",
                FormName::SecondStep => "You are not signed in yet.",
                FormName::TwoFactor | FormName::TwoFactorCode => "2FA was not turned on.",
                FormName::Recovery => "Your recovery codes were not changed.",
                FormName::TwoFactorOff => "2FA was not turned off.",
                FormName::Appeal => "Your appeal was not sent.",
                FormName::Redeem => "The code was not redeemed.",
                FormName::Passkey => "Your passkey was not added.",
                FormName::PasskeyOff => "Your passkey was not removed.",
                FormName::App => "Your request was not sent.",
                FormName::Forgot => "No mail was asked for.",
                FormName::Link | FormName::Reset | FormName::Disown => {
                    "Your password was not changed."
                }
            };
            format!("{what} <a href=\"#{}-{field}\">See why</a>", form.word())
        }
        _ => escape(&refusal.why),
    };
    format!("<p class=\"notice refused\" role=\"alert\">{text}</p>")
}

/// The button that unfolds a change, and folds it again as Cancel.
fn unfolds(label: &str) -> String {
    format!(
        "<summary><span class=\"do\">{label}</span><span class=\"cancel\">Cancel</span></summary>"
    )
}

fn open(refused: Option<&Refusal>) -> &'static str {
    if refused.is_some() { " open" } else { "" }
}

fn document(title: &str, header: &str, main: &str, footer: &str, status: u16) -> Response {
    let body = format!(
        "{HEAD}<title>{title}</title><style>{}</style></head><body>\
<header class=\"board\"><p class=\"brand\"><a href=\"/\">{SERVER}</a></p>{header}</header>\
<main>{main}</main>{footer}</body></html>\n",
        include_str!("page.css")
    );
    Response::new(status, "text/html; charset=utf-8", body).with_policy(PAGE_POLICY)
}

/// The page in place of a refusal in plain text.
pub(super) fn refusal_page(status: u16, why: &str) -> Response {
    let (heading, why) = match status {
        404 => ("Page not found", "There is no page at this address"),
        403 => ("Not allowed", why),
        500.. => ("Something went wrong", why),
        _ => ("That did not work", why),
    };
    let main = format!(
        "<section><p>{}</p><p><a href=\"/\">Go to the front page</a></p></section>",
        escape(&super::sentence(why))
    );
    let title = format!("<!--server-->: {}", heading.to_lowercase());
    signed_out(&title, heading, &main, "", status)
}

/// A club rank as the game shows it (`libretrv_world::clubs::Rank`).
pub(super) fn rank_name(rank: u8) -> &'static str {
    match rank {
        1 => "invited",
        2 => "Initiate",
        3 => "Member",
        4 => "Captain",
        5 => "Enforcer",
        6 => "Officer",
        7 => "VP",
        8 => "President",
        _ => "no rank",
    }
}

/// What a sanction keeps the player from; never its reason.
pub(super) fn sanction(row: &SanctionRow) -> &'static str {
    match (row.kind, row.channel) {
        (SanctionKind::Ban, _) => "Banned from the game",
        (SanctionKind::Trade, _) => "No trading",
        (SanctionKind::Kick, _) => "Logged out",
        (SanctionKind::Mute, None) => "No chat",
        (SanctionKind::Mute, Some(MuteChannel::Say)) => "No local chat",
        (SanctionKind::Mute, Some(MuteChannel::World)) => "No world chat",
        (SanctionKind::Mute, Some(MuteChannel::Global)) => "No global chat",
        (SanctionKind::Mute, Some(MuteChannel::Club)) => "No club chat",
        (SanctionKind::Mute, Some(MuteChannel::Whisper)) => "No whispers",
    }
}

/// `n` with its thousands apart.
pub(crate) fn grouped(n: i64) -> String {
    let digits = n.to_string();
    let mut out = String::new();
    for (at, digit) in digits.chars().enumerate() {
        if at > 0 && (digits.len() - at).is_multiple_of(3) {
            out.push(',');
        }
        out.push(digit);
    }
    out
}

/// `at` as a time beside `now`, its UTC date on hover.
pub(super) fn when(at: OffsetDateTime, now: OffsetDateTime) -> String {
    let relative = if at > now {
        format!("in {}", span(at - now))
    } else if now - at < Duration::MINUTE {
        "just now".to_owned()
    } else {
        format!("{} ago", span(now - at))
    };
    let at = at.to_offset(time::UtcOffset::UTC);
    let at = at.replace_nanosecond(0).unwrap_or(at);
    let date =
        format_description!("[day padding:none] [month repr:long] [year], [hour]:[minute] UTC");
    match (at.format(&Rfc3339), at.format(&date)) {
        (Ok(machine), Ok(title)) => {
            format!("<time datetime=\"{machine}\" title=\"{title}\">{relative}</time>")
        }
        _ => relative,
    }
}

/// `long` in its largest unit, to the nearest.
pub(super) fn span(long: Duration) -> String {
    const HOUR: i64 = 60;
    const DAY: i64 = 24 * HOUR;
    let minutes = long.whole_minutes();
    let units = [
        (365 * DAY, "year"),
        (30 * DAY, "month"),
        (DAY, "day"),
        (HOUR, "hour"),
        (1, "minute"),
    ];
    let Some((size, unit)) = units.into_iter().find(|&(size, _)| minutes >= size) else {
        return "less than a minute".to_owned();
    };
    let count = (minutes + size / 2) / size;
    let plural = if count == 1 { "" } else { "s" };
    format!("{count} {unit}{plural}")
}

/// `text` with the five HTML specials escaped.
pub(crate) fn escape(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            c => out.push(c),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn times_and_numbers_read_plainly() {
        let now = OffsetDateTime::UNIX_EPOCH + Duration::days(1_000);
        let ago = |long| when(now - long, now);
        assert_eq!(
            ago(Duration::hours(3)),
            "<time datetime=\"1972-09-26T21:00:00Z\" title=\"26 September 1972, 21:00 UTC\">\
3 hours ago</time>"
        );
        for (long, text) in [
            (Duration::seconds(59), "just now"),
            (Duration::seconds(60), "1 minute ago"),
            (Duration::days(40), "1 month ago"),
            (Duration::seconds(-7_199), "in 2 hours"),
            (Duration::days(800), "2 years ago"),
            (Duration::days(-2), "in 2 days"),
            (Duration::seconds(-5), "in less than a minute"),
        ] {
            assert!(ago(long).contains(&format!(">{text}<")), "{text}");
        }
        assert_eq!(grouped(0), "0");
        assert_eq!(grouped(999), "999");
        assert_eq!(grouped(1_234_567), "1,234,567");
    }
}
