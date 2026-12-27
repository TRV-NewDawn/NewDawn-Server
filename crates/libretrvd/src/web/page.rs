//! The account page as HTML: the sign-in page, the sign-up pages and a signed-in player's own page.
//! No scripts but `join.js`, `reset.js`, `not-me.js`, `passkey.js` and the human check's; the style is `page.css`, inlined.

mod appeal;
mod developer;
mod discord;
mod invites;
mod passkeys;
mod security;

use std::fmt::Write as _;

use libretrv_admin::SitePage;
use libretrv_admin::WebAddress;
use libretrv_admin::http::Response;
use libretrv_admin::{ApiScope, Feature, RedirectAddress};
use libretrv_store::auth::TicketRow;
use libretrv_store::discord_accounts::DiscordAccount;
use libretrv_store::oauth::{App, Grant};
use libretrv_store::passkeys::PasskeyRow;
use libretrv_store::two_factor::{AppSecret, TwoFactor};
use libretrv_store::{AccountId, AppealRow, Event, MuteChannel, SanctionKind, SanctionRow, Shows};
use qrcodegen::{QrCode, QrCodeEcc};
use time::format_description::well_known::Rfc3339;
use time::{Duration, OffsetDateTime};
use zeroize::Zeroizing;

pub(super) use developer::{developer_page, secret_page};
pub(super) use discord::hop;
pub(super) use invites::Invites;
pub(super) use passkeys::{new_passkey_page, passkey_page, passkey_script};
pub(super) use security::{HISTORY, disown_page, disown_script, says};

use super::devices::Device;
use super::pages::{path_of, title_of};
use crate::captcha::Action;
use crate::config::SiteConfig;
use crate::identity::SignUpRules;
use crate::texts::{self, Html, for_script, many, say, span, t};
pub(crate) use crate::texts::{escape, number as grouped};
use crate::two_factor::{Method, SettingUp, secret_text};

/// The policy of the page: inline style, forms to this server, nothing else.
const PAGE_POLICY: &str = "default-src 'none'; font-src 'self'; style-src 'unsafe-inline'; img-src 'self'; form-action 'self'; \
     base-uri 'none'; frame-ancestors 'none'";

/// The policy of the front page, whose picture may be anywhere.
const LANDING_POLICY: &str = "default-src 'none'; font-src 'self'; style-src 'unsafe-inline'; img-src 'self' https:; \
     form-action 'self'; base-uri 'none'; frame-ancestors 'none'";

/// The same with the script that keeps the community goals current.
const LANDING_GOALS_POLICY: &str = "default-src 'none'; font-src 'self'; style-src 'unsafe-inline'; img-src 'self' https:; \
     script-src 'self'; connect-src 'self'; form-action 'self'; base-uri 'none'; frame-ancestors 'none'";

/// The policy of the sign-up form, whose script asks whether a name is free, and of the API's page while it can
/// send requests.
pub(super) const JOIN_POLICY: &str = "default-src 'none'; font-src 'self'; style-src 'unsafe-inline'; img-src 'self'; script-src 'self'; \
     connect-src 'self'; form-action 'self'; base-uri 'none'; frame-ancestors 'none'";

/// The policy of the page that a mailed link opens, whose script posts the link's key.
pub(super) const LINK_POLICY: &str = "default-src 'none'; font-src 'self'; style-src 'unsafe-inline'; img-src 'self'; script-src 'self'; \
     form-action 'self'; base-uri 'none'; frame-ancestors 'none'";

/// The policy of a form with the human check: its script and frame come from Cloudflare.
const CAPTCHA_POLICY: &str = "default-src 'none'; font-src 'self'; style-src 'unsafe-inline'; img-src 'self'; \
     script-src 'self' https://challenges.cloudflare.com; connect-src 'self'; frame-src https://challenges.cloudflare.com; \
     form-action 'self'; base-uri 'none'; frame-ancestors 'none'";

pub(super) const HEAD: &str = "<!doctype html>\n<html lang=\"en\"><head><meta charset=\"utf-8\">\
<meta name=\"viewport\" content=\"width=device-width, initial-scale=1\"><!--head-->";

/// Where [`super::looks`] puts the theme and the icon, and the server's name. Text of others is
/// escaped, so it never holds them.
pub(super) const HEAD_MARK: &str = "<!--head-->";
pub(super) const SERVER: &str = "<!--server-->";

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
    /// Whether players come with an account of the Network, and none is made here.
    pub(super) network: bool,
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
    /// Its Discord account, while those are on and it connected one.
    pub(super) discord: Option<DiscordAccount>,
    /// Whether a Network account is connected.
    pub(super) on_network: bool,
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
        .map_or_else(|| "/banner.png".into(), |at| escape(at.as_str()));
    let picture = format!("<img class=\"art\" src=\"{picture}\" alt=\"\">");
    let join = if ups.new_here() {
        format!(
            "<a class=\"button\" href=\"/join\">{t_create_an_account}</a>",
            t_create_an_account = t!("common.create_an_account")
        )
    } else {
        String::new()
    };
    let download = launcher.as_ref().map(|at| {
        format!(
            "<a class=\"button second\" href=\"{at}\">{t_download}</a>",
            t_download = t!("landing.download")
        )
    });
    let playing = match view.playing {
        0 => Html::from(t!("landing.nobody_plays")),
        n => many!(n, "landing.playing"),
    };
    let on = if view.playing > 0 { " in" } else { "" };

    let account = if ups.network {
        format!("<p>{t_join}</p>", t_join = t!("network.join"))
    } else if !ups.new_here() {
        format!("<p>{t_closed}</p>", t_closed = t!("landing.closed"))
    } else {
        let invite = match admission.open {
            true => String::new(),
            false => format!(
                " {t_needs_invite}",
                t_needs_invite = t!("common.needs_invite")
            ),
        };
        let wait = match admission.approval {
            true => format!(
                " {t_waits_for_admin}",
                t_waits_for_admin = t!("common.waits_for_admin")
            ),
            false => String::new(),
        };
        format!(
            "<p>{t_how_to_join}{invite}{wait}</p>",
            t_how_to_join = t!("landing.how_to_join")
        )
    };
    let play = t!("landing.play");
    let steps = match &launcher {
        Some(at) => {
            let game = if view.files {
                format!(
                    " {t_downloads_game}",
                    t_downloads_game = t!("landing.downloads_game")
                )
            } else {
                format!(
                    " {t_asks_for_folder}",
                    t_asks_for_folder = t!("landing.asks_for_folder")
                )
            };
            format!(
                "<li><h3>{t_get_the_launcher}</h3><p>{t_get_it}{game}</p></li>\
<li><h3>{play}</h3><p>{t_play_with_launcher}</p></li>",
                t_get_the_launcher = t!("landing.get_the_launcher"),
                t_get_it = t!("landing.get_it", at),
                t_play_with_launcher = t!("landing.play_with_launcher")
            )
        }
        None => {
            format!(
                "<li><h3>{play}</h3><p>{t_play_with_kit}</p></li>",
                t_play_with_kit = t!("landing.play_with_kit")
            )
        }
    };
    let mods = match launcher {
        Some(_) => {
            format!(
                "<dt>{t_mods}</dt><dd>{t_mods_answer}</dd>",
                t_mods = t!("landing.mods"),
                t_mods_answer = t!("landing.mods_answer")
            )
        }
        None => String::new(),
    };
    let source = view.site.source.as_ref().map(|at| {
        let at = escape(at.as_str());
        format!(
            "<p><a href=\"{at}\">{t_source}</a></p>",
            t_source = t!("landing.source")
        )
    });
    let script = match view.goals.is_empty() {
        true => "",
        false => super::open::GOALS_SCRIPT,
    };
    let sign_in = match ups.network {
        true => String::new(),
        false => format!("<a href=\"/signin\">{}</a>", t!("common.sign_in")),
    };
    let body = format!(
        "{HEAD}<title>{t_title}</title>\
<meta name=\"description\" content=\"{about}\">\
<style>{}</style>{script}</head><body class=\"landing\">\
<header class=\"board\"><div class=\"top\"><p class=\"brand\">{name}</p>{sign_in}</div>\
{}<div class=\"pitch\"><div><h1>{name}</h1><p>{about}</p></div>\
<div class=\"go\">{join}{}</div>\
<p class=\"now{on}\"><span class=\"lamp\"></span>{playing}</p></div></header>\
<main>{}{goals}{showcase}<section id=\"start\"><h2>{t_how_to_start}</h2><ol class=\"steps\">\
<li><h3>{t_create_an_account}</h3>{account}</li>{steps}</ol></section>\
<section id=\"about\"><h2>{t_what_this_is}</h2>\
<p>{t_what}</p>\
<dl class=\"questions\"><dt>{t_trove_account}</dt><dd>{t_trove_account_answer}</dd>{mods}\
<dt>{t_official}</dt><dd>{t_official_answer}</dd></dl></section></main>\
<footer>{}{}{}</footer></body></html>\n",
        include_str!("page.css"),
        picture,
        download.unwrap_or_default(),
        site_notice(ups),
        view.open,
        source.unwrap_or_default(),
        page_links(&ups.pages),
        goals = view.goals,
        showcase = view.showcase,
        about = t!("landing.about"),
        t_create_an_account = t!("common.create_an_account"),
        t_title = t!("landing.title", name),
        t_how_to_start = t!("landing.how_to_start"),
        t_what_this_is = t!("landing.what_this_is"),
        t_what = t!("landing.what", name),
        t_trove_account = t!("landing.trove_account"),
        t_trove_account_answer = t!("landing.trove_account_answer"),
        t_official = t!("landing.official"),
        t_official_answer = t!("landing.official_answer")
    );
    let policy = match script {
        "" => LANDING_POLICY,
        _ => LANDING_GOALS_POLICY,
    };
    Response::new(200, "text/html; charset=utf-8", body).with_policy(policy)
}

/// The page of a browser not signed in.
pub(super) fn sign_in_page(ups: &SignUps, notice: &Notice) -> Response {
    if ups.network {
        return closed_page(notice.status(), t!("network.join"));
    }
    sign_in_on(ups, notice, None)
}

/// [`sign_in_page`], which leads on to the consent page of the query `next`.
pub(super) fn sign_in_on(ups: &SignUps, notice: &Notice, next: Option<&str>) -> Response {
    let key = match (ups.passkeys, next) {
        (false, _) => String::new(),
        (true, None) => format!(
            "<p><a href=\"/signin/passkey\">{t_with_passkey}</a></p>",
            t_with_passkey = t!("signin.with_passkey")
        ),
        (true, Some(next)) => format!(
            "<form method=\"get\" action=\"/signin/passkey\"><input type=\"hidden\" name=\"next\" value=\"{}\">\
<button class=\"quiet\">{t_with_passkey}</button></form>",
            escape(next),
            t_with_passkey = t!("signin.with_passkey")
        ),
    };
    let next = next.map_or_else(String::new, |next| {
        format!(
            "<p>{t_app_sent_you}</p>\
<input type=\"hidden\" name=\"next\" value=\"{}\">",
            escape(next),
            t_app_sent_you = t!("signin.app_sent_you")
        )
    });
    let refused = notice.of(FormName::SignIn);
    let login = Field {
        name: "login",
        label: t!("forgot.who"),
        hint: t!("signin.not_in_game_name"),
        input: LOGIN,
        value: refused.map(|refusal| refusal.typed.as_str()),
    };
    let password = Field {
        name: "password",
        label: t!("common.password"),
        hint: "",
        input: PASSWORD,
        value: None,
    };
    let new = if ups.new_here() {
        format!(
            "<section id=\"new\"><h2>{t_new_here}</h2><p>{t_make_an_account}</p><p><a href=\"/join\">{t_create_an_account}</a></p></section>",
            t_new_here = t!("signin.new_here"),
            t_make_an_account = t!("signin.make_an_account"),
            t_create_an_account = t!("common.create_an_account")
        )
    } else {
        String::new()
    };
    let lost = if ups.mails_back {
        format!(
            "<p><a href=\"/forgot\">{t_forgot}</a></p>",
            t_forgot = t!("signin.forgot")
        )
    } else {
        String::new()
    };
    let main = format!(
        "{}{}<section id=\"signin\"><h2>{t_sign_in}</h2>\
<p>{t_use}</p>\
<form method=\"post\" action=\"/signin\">{next}{}{}<button>{t_sign_in}</button></form>{key}{lost}</section>{new}",
        notice_line(notice),
        site_notice(ups),
        login.html(FormName::SignIn, refused),
        password.html(FormName::SignIn, refused),
        t_use = t!("signin.use"),
        t_sign_in = t!("common.sign_in")
    );
    let footer = format!(
        "{}{}{}",
        first_login(ups, false),
        forgot(ups),
        page_links(&ups.pages)
    );
    signed_out(
        t!("common.account_page"),
        t!("common.your_account"),
        &main,
        &footer,
        notice.status(),
    )
}

/// A page that says one thing and leads home.
pub(super) fn closed_page(status: u16, why: &str) -> Response {
    let title = t!("common.your_account");
    let main = format!(
        "<p>{why}</p><p><a href=\"/\">{}</a></p>",
        t!("network.front_page")
    );
    signed_out(title, title, &main, "", status)
}

/// Asks whether to sign this browser in as `name`, whose launcher opened it.
pub(super) fn enter_page(name: Option<&str>, key: &str) -> Response {
    let title = t!("common.your_account");
    let asks = match name {
        Some(name) => t!("network.enter_as", name),
        None => Html::from(t!("network.enter")),
    };
    let main = format!(
        "<p>{asks}</p><form method=\"post\" action=\"/enter\">\
<input type=\"hidden\" name=\"key\" value=\"{}\"><button>{}</button></form>",
        escape(key),
        t!("network.go_in")
    );
    signed_out(title, title, &main, "", 200)
}

/// The sign-up page.
pub(super) fn join_page(ups: &SignUps, notice: &Notice) -> Response {
    let admission = ups.rules.admission();
    let (have_code, code_use) = (t!("code.have_one"), t!("code.use"));
    let sign_up = if ups.new_here() {
        let wait = if admission.approval {
            format!(
                "<p>{t_waits_for_admin}</p>",
                t_waits_for_admin = t!("common.waits_for_admin")
            )
        } else {
            String::new()
        };
        let invite = if admission.open {
            String::new()
        } else {
            format!(
                "<p>{t_needs_invite}</p>",
                t_needs_invite = t!("common.needs_invite")
            )
        };
        format!(
            "<section id=\"signup\"><h2>{t_your_new_account}</h2>\
<p>{t_which_name}</p>\
{invite}{wait}{}<details class=\"change\" id=\"code\"{}><summary>{have_code}\
</summary><p>{code_use}</p>{}</details></section>",
            sign_up_form(ups, notice),
            open(notice.of(FormName::Code)),
            code_form(notice),
            t_your_new_account = t!("signup.your_new_account"),
            t_which_name = t!("signup.which_name")
        )
    } else {
        let why = if admission.invites && ups.in_game.admission().invites {
            format!(
                "<h2>{t_create_an_account}</h2><p>{t_in_the_game}</p>",
                t_in_the_game = t!("signup.in_the_game"),
                t_create_an_account = t!("common.create_an_account")
            )
        } else {
            format!(
                "<h2>{t_closed}</h2><p>{t_nobody}</p>",
                t_closed = t!("signup.closed"),
                t_nobody = t!("signup.nobody")
            )
        };
        format!(
            "<section id=\"signup\">{why}</section>\
<section id=\"code\"><h2>{have_code}</h2><p>{code_use}</p>{}</section>",
            code_form(notice),
        )
    };
    let main = format!(
        "{}{}{sign_up}<p><a href=\"/signin\">{t_have_an_account}</a></p>",
        notice_line(notice),
        site_notice(ups),
        t_have_an_account = t!("signup.have_an_account")
    );
    let footer = format!(
        "{}{}{}",
        first_login(ups, true),
        forgot(ups),
        page_links(&ups.pages)
    );
    let title = t!("signup.page");
    let heading = match ups.new_here() {
        true => t!("common.create_an_account"),
        false => t!("common.your_account"),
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
        label: t!("common.code"),
        hint: t!("common.proof_hint"),
        input: PROOF,
        value: None,
    };
    let main = format!(
        "{}<section id=\"proof\"><h2>{t_check_your_mail}</h2>\
<p>{on_its_way}</p>\
<form method=\"post\" action=\"/join/code\">{}<button>{t_create_account}</button></form>\
<form method=\"post\" action=\"/join/again\"><p class=\"hint\">{t_look_in_spam}</p><button class=\"quiet\">{t_send_another_code}</button></form></section>\
<p><a href=\"/join\">{t_another_address}</a></p>",
        notice_line(notice),
        code.html(FormName::Proof, refused),
        on_its_way = t!("proof.on_its_way", to = address),
        t_check_your_mail = t!("proof.check_your_mail"),
        t_create_account = t!("proof.create_account"),
        t_look_in_spam = t!("common.look_in_spam"),
        t_send_another_code = t!("common.send_another_code"),
        t_another_address = t!("proof.another_address")
    );
    let title = t!("proof.page");
    signed_out(
        title,
        t!("common.create_an_account"),
        &main,
        "",
        notice.status(),
    )
}

/// The login name and the password typed twice, as `form` asks for them.
fn new_login(form: FormName, refused: Option<&Refusal>) -> String {
    let fields = [
        Field {
            name: "login",
            label: t!("common.login_name"),
            hint: t!("signup.login_hint"),
            input: NEW_LOGIN,
            value: refused.map(|refusal| refusal.typed.as_str()),
        },
        Field {
            name: "password",
            label: t!("common.password"),
            hint: t!("common.new_password_hint"),
            input: NEW_PASSWORD,
            value: None,
        },
        Field {
            name: "password2",
            label: t!("common.password_again"),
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
        label: t!("common.email_address"),
        hint: t!("signup.email_hint"),
        input: EMAIL,
        value: refused.map(|refusal| refusal.email.as_str()),
    };
    let player_name = Field {
        name: "name",
        label: t!("common.in_game_name"),
        hint: t!("signup.player_name_hint"),
        input: NEW_NAME,
        value: refused.map(|refusal| refusal.player_name.as_str()),
    };
    let invite = Field {
        name: "code",
        label: t!("signup.invite_code"),
        hint: "",
        input: CODE,
        value: None,
    };
    let by = ups.by.as_ref().map_or_else(String::new, |by| {
        format!(
            "<p>{t_by_a_friend}</p><input type=\"hidden\" name=\"by\" value=\"{}\">",
            escape(by),
            t_by_a_friend = t!("signup.by_a_friend")
        )
    });
    let invite = match ups.rules.admission().open {
        true => String::new(),
        false => invite.html(FormName::SignUp, refused),
    };
    format!(
        "<form method=\"post\" action=\"/register\">{by}{}{}{}{invite}{}{}<button>{t_mail_me_a_code}</button></form>\
<script src=\"/join.js\"{words} defer></script>",
        player_name.html(FormName::SignUp, refused),
        email.html(FormName::SignUp, refused),
        new_login(FormName::SignUp, refused),
        before_sign_up(&ups.pages),
        human_check(ups, Action::SignUp),
        t_mail_me_a_code = t!("common.mail_me_a_code"),
        words = for_script(&[("free", t!("signup.free")), ("others", t!("signup.others"))])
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
        "<nav class=\"pages\" aria-label=\"{t_about_this_site}\"><ul>{}</ul></nav>",
        links.collect::<String>(),
        t_about_this_site = t!("common.about_this_site")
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

/// `one` and `next` in one list.
fn and(one: Html, next: Html) -> Html {
    t!("common.and", first = one, last = next)
}

/// What a new player may read first, each page opened beside the form.
fn before_sign_up(pages: &[SitePage]) -> String {
    let links = pages.iter().map(|page| {
        let words = match page {
            SitePage::Rules => t!("signup.the_rules"),
            SitePage::Privacy => t!("signup.the_privacy_page"),
            SitePage::Terms => t!("signup.the_terms"),
        };
        let path = path_of(*page);
        format!("<a href=\"{path}\" target=\"_blank\">{words}</a>")
    });
    let Some(pages) = links.map(Html::made).reduce(and) else {
        return String::new();
    };
    format!("<p class=\"hint\">{}</p>", t!("signup.read_first", pages))
}

/// The human check's widget, when one is set.
fn human_check(ups: &SignUps, action: Action) -> String {
    let check = ups.captcha.as_ref().map(|key| {
        format!(
            "<div class=\"cf-turnstile\" data-sitekey=\"{}\" data-action=\"{}\"></div>\
<noscript><p class=\"error\">{t_needs_javascript}</p></noscript>\
<script src=\"https://challenges.cloudflare.com/turnstile/v0/api.js\" async defer></script>",
            escape(key),
            action.word(),
            t_needs_javascript = t!("signup.needs_javascript")
        )
    });
    check.unwrap_or_default()
}

/// The page that asks whom to mail a way back in.
pub(super) fn forgot_page(ups: &SignUps, notice: &Notice) -> Response {
    let refused = notice.of(FormName::Forgot);
    let who = Field {
        name: "who",
        label: t!("forgot.who"),
        hint: t!("forgot.who_hint"),
        input: WHO,
        value: refused.map(|refusal| refusal.typed.as_str()),
    };
    let form = if ups.mails_back {
        format!(
            "<section id=\"forgot\"><h2>{t_get_a_mail}</h2>\
<p>{t_what_we_mail}</p>\
<form method=\"post\" action=\"/forgot\">{}{}<button>{t_mail_me}</button></form></section>",
            who.html(FormName::Forgot, refused),
            human_check(ups, Action::Forgot),
            t_get_a_mail = t!("forgot.get_a_mail"),
            t_what_we_mail = t!("forgot.what_we_mail"),
            t_mail_me = t!("forgot.mail_me")
        )
    } else {
        String::new()
    };
    let main = format!(
        "{}{form}<section id=\"no-mail\"><h2>{t_no_mail}</h2>\
<p>{t_no_mail_answer}</p></section><p><a href=\"/signin\">{t_sign_in}</a></p>",
        notice_line(notice),
        t_no_mail = t!("forgot.no_mail"),
        t_no_mail_answer = t!("forgot.no_mail_answer"),
        t_sign_in = t!("common.sign_in")
    );
    let page = signed_out(
        t!("forgot.page"),
        t!("forgot.title"),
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
        label: t!("reset.key"),
        hint: t!("reset.key_hint"),
        input: LINK_KEY,
        value: None,
    };
    let main = format!(
        "<section id=\"link\"><h2>{t_title}</h2>\
<form method=\"post\" action=\"/reset\">{}<button>{t_go_on}</button></form></section>\
<script src=\"/reset.js\" defer></script><p><a href=\"/forgot\">{t_another_mail}</a></p>",
        token.html(FormName::Link, None),
        t_title = t!("reset.title"),
        t_go_on = t!("common.go_on"),
        t_another_mail = t!("reset.another_mail")
    );
    let title = t!("reset.page");
    signed_out(title, t!("reset.title"), &main, "", 200).with_policy(LINK_POLICY)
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
        t!("twofa.app_shows_it")
    } else {
        t!("twofa.button_above")
    };
    let field = Field {
        name: "code",
        label: t!("twofa.code"),
        hint,
        input: CODE_TOO,
        value: None,
    };
    let again = if app {
        String::new()
    } else {
        format!(
            "<form method=\"post\" action=\"{mails_at}\">{hidden}\
<p class=\"hint\">{t_asks_from_a_mail}</p>\
<button class=\"quiet\">{t_mail_me_a_code}</button></form>",
            t_asks_from_a_mail = t!("twofa.asks_from_a_mail"),
            t_mail_me_a_code = t!("common.mail_me_a_code")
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
            label: t!("common.new_password"),
            hint: t!("common.new_password_hint"),
            input: NEW_PASSWORD,
            value: None,
        },
        Field {
            name: "password2",
            label: t!("common.new_password_again"),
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
        "{}<section id=\"reset\"><h2>{t_title}</h2>\
<p>{t_your_login_name}</p>{again}\
<form method=\"post\" action=\"/reset/password\">{token}\
<input type=\"text\" autocomplete=\"username\" value=\"{name}\" hidden>{}{code}\
<p class=\"hint\">{t_logs_out}</p>\
<button>{t_set}</button></form></section>",
        notice_line(notice),
        fields.collect::<String>(),
        t_title = t!("reset.title"),
        t_your_login_name = t!("reset.your_login_name", name),
        t_logs_out = t!("reset.logs_out"),
        t_set = t!("reset.set")
    );
    let title = t!("reset.page");
    signed_out(title, t!("reset.title"), &main, "", notice.status())
}

/// The form of a setup or reset code (`/code`).
fn code_form(notice: &Notice) -> String {
    let refused = notice.of(FormName::Code);
    let code = Field {
        name: "code",
        label: t!("code.label"),
        hint: t!("code.hint"),
        input: CODE,
        value: None,
    };
    format!(
        "<form method=\"post\" action=\"/code\">{}{}<button>{t_set_my_login}</button></form>",
        code.html(FormName::Code, refused),
        new_login(FormName::Code, refused),
        t_set_my_login = t!("code.set_my_login")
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
        Some(at) => t!("first.launcher", at = at.as_str()),
        None => Html::from(t!("first.kit")),
    };
    let start = format!("<li>{start}</li>");
    let new_login = format!("<li>{}</li>", t!("first.new_login"));
    let mut title = t!("first.title");
    let steps = if game.open {
        format!(
            "{start}{new_login}<li>{t_type_name}</li>",
            t_type_name = t!("first.type_name")
        )
    } else if game.invites {
        if ups.new_here() {
            title = t!("first.or_in_the_game");
        }
        format!(
            "{start}{new_login}<li>{t_type_invite}</li>\
<li>{t_choose_name}</li>",
            t_type_invite = t!("first.type_invite"),
            t_choose_name = t!("first.choose_name")
        )
    } else if ups.new_here() {
        let join = if joining {
            String::new()
        } else {
            format!("<li>{t_create}</li>", t_create = t!("first.create"))
        };
        format!(
            "{join}{start}\
<li>{t_sign_in}</li>",
            t_sign_in = t!("first.sign_in")
        )
    } else {
        return String::new();
    };
    format!("<section id=\"first\"><h2>{title}</h2><ol>{steps}</ol></section>")
}

/// How to get back in with a forgotten password; on this site too while it signs up.
fn forgot(ups: &SignUps) -> String {
    let mail = if ups.mails_back {
        format!(
            "<p>{t_or_get_a_mail}</p><p>{t_no_address} ",
            t_or_get_a_mail = t!("forgot.or_get_a_mail"),
            t_no_address = t!("forgot.no_address")
        )
    } else {
        "<p>".to_owned()
    };
    let here = if ups.here {
        format!(
            " {t_on_this_site}",
            t_on_this_site = t!("forgot.on_this_site")
        )
    } else {
        String::new()
    };
    format!(
        "<section id=\"forgot\"><h2>{t_question}</h2>\
{mail}{t_ask_admin}{here}</p></section>",
        t_question = t!("forgot.question"),
        t_ask_admin = t!("forgot.ask_admin")
    )
}

/// A signed-in player's page, its forms carrying `csrf`.
pub(super) fn account_page(view: &Overview, csrf: &str, notice: &Notice) -> Response {
    let csrf = format!("<input type=\"hidden\" name=\"csrf\" value=\"{csrf}\">");
    let (state, line) = match (&view.playing, view.last_login) {
        (Some(playing), _) => {
            let line = match &playing.place {
                Some(place) => {
                    let long = span(view.now - playing.since);
                    t!("account.playing", span = long, place)
                }
                None => t!("account.logging_in").into(),
            };
            ("in", line)
        }
        (None, Some(at)) => ("out", t!("account.last_login", at = when(at, view.now))),
        (None, None) => ("out", t!("account.no_login").into()),
    };
    let header = format!(
        "<div class=\"plate {state}\"><span class=\"lamp\" aria-hidden=\"true\"></span>\
<h1>{}</h1><p>{line}</p>\
<form class=\"leave\" method=\"post\" action=\"/signout\">{csrf}\
<button class=\"quiet\">{t_sign_out}</button></form></div>",
        escape(view.called()),
        t_sign_out = t!("common.sign_out")
    );
    // A Network player knows no password of this server; the launcher proves who they are.
    let own = !view.on_network;
    let of_own = |html: String| if own { html } else { String::new() };
    let email = of_own(email(view, &csrf, notice));
    let part = |feature, html: String| {
        if view.has(feature) {
            html
        } else {
            String::new()
        }
    };
    let link = |on: bool, at: &str, name: &str| match on {
        true => format!("<li><a href=\"#{at}\">{name}</a></li>"),
        false => String::new(),
    };
    let jump = |feature, at, name| link(view.has(feature), at, name);
    let delete = match view.has(Feature::AccountDeletion) || view.erased_at.is_some() {
        true if own => delete(view, &csrf, notice.of(FormName::Delete)),
        _ => String::new(),
    };
    let bans = part(
        Feature::Appeals,
        appeal::section(view, &csrf, notice.of(FormName::Appeal)),
    );
    let links = [
        link(!bans.is_empty(), "bans", t!("account.ban")),
        link(true, "about", t!("account.overview")),
        jump(Feature::RedeemPage, "redeem", t!("redeem.title")),
        jump(Feature::InviteLinks, "invite", t!("invites.title")),
        link(true, "devices", t!("devices.title")),
        jump(Feature::NameChange, "name", t!("common.in_game_name")),
        link(own, "password", t!("common.password")),
        link(
            own && view.has(Feature::Passkeys),
            "passkeys",
            t!("passkeys.title"),
        ),
        link(own && view.two_factor_on, "two-factor", t!("twofa.short")),
        link(!email.is_empty(), "email", t!("email.title")),
        jump(Feature::DiscordConnect, "discord", t!("discord.title")),
        link(true, "privacy", t!("privacy.title")),
        jump(Feature::StreamOverlay, "overlay", t!("overlay.title")),
        link(true, "apps", t!("apps.title")),
        jump(Feature::Devices, "history", t!("history.title")),
        jump(Feature::DataDownload, "data", t!("data.title")),
        link(!delete.is_empty(), "delete", t!("delete.title")),
    ]
    .concat();
    let main = format!(
        "<nav class=\"jump\" aria-label=\"{}\"><ul>{links}</ul></nav>{}{}{}{}{}{}{}{}{}{}{}{}{}{}{}{}{}{}{}",
        t!("account.on_this_page"),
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
        of_own(password(view, &csrf, notice.of(FormName::Password))),
        of_own(part(
            Feature::Passkeys,
            passkeys::section(
                view,
                &csrf,
                (
                    notice.of(FormName::Passkey),
                    notice.of(FormName::PasskeyOff)
                )
            )
        )),
        of_own(two_factor(view, &csrf, notice)),
        email,
        part(Feature::DiscordConnect, discord::section(view, &csrf)),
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
    document(
        t!("common.account_page"),
        &header,
        &main,
        &footer,
        notice.status(),
    )
}

/// What keeps the player from something now, lit above the sections.
fn held(view: &Overview) -> String {
    let mut lines = Vec::new();
    if !view.approved {
        lines.push(Html::from(t!("account.waits")));
    }
    if let Some(at) = view.erased_at {
        lines.push(t!("account.will_be_deleted", at = when(at, view.now)));
    }
    lines.extend(view.sanctions.iter().map(|row| {
        let what = sanction(row);
        let held = match row.ends_at {
            Some(at) => t!("account.restricted_until", what, at = when(at, view.now)),
            None => t!("account.restricted", what),
        };
        let more = match (&row.kind, &row.told) {
            (SanctionKind::Ban, _) if view.has(Feature::Appeals) => {
                format!(" <a href=\"#bans\">{}</a>", t!("account.reason_and_appeal"))
            }
            (_, Some(told)) => format!(" {}", t!("account.reason", reason = told)),
            _ => String::new(),
        };
        Html::made(format!("{held}{more}"))
    }));
    if lines.is_empty() {
        return String::new();
    }
    format!(
        "<div class=\"notice held\"><span class=\"lamp\" aria-hidden=\"true\"></span>\
<ul><li>{}</li></ul></div>",
        lines
            .iter()
            .map(ToString::to_string)
            .collect::<Vec<_>>()
            .join("</li><li>")
    )
}

fn about(view: &Overview) -> String {
    let clubs = view.clubs.iter().map(|(name, rank)| {
        let rank = rank_name(*rank);
        format!("<li>{}, {rank}</li>", escape(name))
    });
    let clubs = match view.clubs.len() {
        0 => Html::from(t!("account.no_clubs")),
        _ => Html::made(format!("<ul>{}</ul>", clubs.collect::<String>())),
    };
    let chosen = view.name.as_deref().map(escape);
    let last = view.last_login.map(|at| when(at, view.now));
    let facts = [
        (
            t!("common.in_game_name"),
            chosen.unwrap_or_else(|| t!("account.not_chosen").into()),
        ),
        (t!("common.login_name"), escape(&view.login_name)),
        (t!("account.number"), Html::made(view.account.0.to_string())),
        (
            t!("account.member_since"),
            when(view.member_since, view.now),
        ),
        (
            t!("account.last_login_in_the_game"),
            last.unwrap_or_else(|| t!("account.never").into()),
        ),
        (
            t!("account.mastery_rank"),
            Html::made(view.mastery.to_string()),
        ),
        (t!("account.credits"), Html::made(grouped(view.credits))),
        (t!("account.cubits"), Html::made(grouped(view.cubits))),
        (t!("account.clubs"), clubs),
    ];
    let facts = facts
        .into_iter()
        .map(|(term, fact)| format!("<div><dt>{term}</dt><dd>{fact}</dd></div>"));
    let collections = match view.has(Feature::CollectionTracker) {
        true => format!(
            "<p><a href=\"/collections\">{t_your_collections}</a></p>",
            t_your_collections = t!("account.your_collections")
        ),
        false => String::new(),
    };
    format!(
        "<section id=\"about\"><h2>{t_overview}</h2><dl class=\"facts\">{}</dl>\
<p class=\"hint\">{t_as_last_saved}</p>{collections}</section>",
        facts.collect::<String>(),
        t_as_last_saved = t!("account.as_last_saved"),
        t_overview = t!("account.overview")
    )
}

fn name(view: &Overview, csrf: &str, refused: Option<&Refusal>) -> String {
    if let Some(next) = view.next_rename {
        return format!(
            "<section id=\"name\"><h2>{t_in_game_name}</h2><p>{t_seen}</p>\
<p>{t_again}</p></section>",
            t_again = t!("name.again", at = when(next, view.now)),
            t_seen = t!("name.seen"),
            t_in_game_name = t!("common.in_game_name")
        );
    }
    let field = Field {
        name: "name",
        label: t!("name.new"),
        hint: t!("name.hint"),
        input: NEW_NAME,
        value: refused.map(|refusal| refusal.typed.as_str()),
    };
    let playing = match view.playing {
        Some(_) => format!(
            "<p class=\"hint\">{t_logs_out}</p>",
            t_logs_out = t!("name.logs_out")
        ),
        None => String::new(),
    };
    format!(
        "<section id=\"name\"><h2>{t_in_game_name}</h2><p>{t_after}</p>\
<details class=\"change\"{}>{}\
<form method=\"post\" action=\"/name\">{csrf}{}{playing}<button>{t_change}</button></form>\
</details></section>",
        open(refused),
        unfolds(t!("name.change")),
        field.html(FormName::Name, refused),
        t_after = t!("name.after"),
        t_in_game_name = t!("common.in_game_name"),
        t_change = t!("name.change")
    )
}

fn password(view: &Overview, csrf: &str, refused: Option<&Refusal>) -> String {
    let fields = [
        Field {
            name: "password",
            label: t!("password.now"),
            hint: "",
            input: PASSWORD,
            value: None,
        },
        Field {
            name: "new_password",
            label: t!("common.new_password"),
            hint: t!("common.new_password_hint"),
            input: NEW_PASSWORD,
            value: None,
        },
        Field {
            name: "new_password2",
            label: t!("common.new_password_again"),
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
        "<section id=\"password\"><h2>{t_password}</h2>\
<p>{t_where}</p>\
<details class=\"change\"{}>{}\
<form method=\"post\" action=\"/password\">{csrf}\
<input type=\"text\" autocomplete=\"username\" value=\"{}\" hidden>{}\
<p class=\"hint\">{t_logs_out}</p>\
<button>{t_change}</button></form></details></section>",
        open(refused),
        unfolds(t!("password.change")),
        escape(&view.login_name),
        fields.collect::<String>(),
        t_where = t!("password.where"),
        t_logs_out = t!("password.logs_out"),
        t_change = t!("password.change"),
        t_password = t!("common.password")
    )
}

fn password_field() -> Field<'static> {
    Field {
        name: "password",
        label: t!("common.password"),
        hint: "",
        input: PASSWORD,
        value: None,
    }
}

fn second_code() -> Field<'static> {
    Field {
        name: "code",
        label: t!("common.code"),
        hint: "",
        input: PROOF,
        value: None,
    }
}

/// The account's second step, while an admin lets accounts have one.
fn two_factor(view: &Overview, csrf: &str, notice: &Notice) -> String {
    if !view.two_factor_on {
        return String::new();
    }
    let now = match &view.two_factor {
        None => {
            format!("<p>{t_about}</p>", t_about = t!("twofa.about"))
        }
        Some(set) => {
            let from = match (&set.secret, &view.email) {
                (Some(_), _) => Html::from(t!("twofa.from_your_app")),
                (None, Some(email)) => t!("twofa.from_mails_to", email),
                (None, None) => Html::from(t!("twofa.from_mails_to_you")),
            };
            let left = match set.recovery {
                0 => Html::from(t!("twofa.no_codes_left")),
                n => many!(n, "twofa.codes_left"),
            };
            format!("<p>{t_is_on}</p>", t_is_on = t!("twofa.is_on", from, left))
        }
    };
    let proof = view.setting_up.as_ref().map(|what| {
        let how = match what {
            SettingUp::App(secret) => scan(view, secret),
            SettingUp::Email(address) => format!("<p>{}</p>", t!("twofa.on_its_way", to = address)),
        };
        format!(
            "<div class=\"set-up\">{how}<form method=\"post\" action=\"/two-factor/code\">{csrf}{}\
<button>{t_turn_on}</button></form></div>",
            second_code().html(FormName::TwoFactorCode, notice.of(FormName::TwoFactorCode)),
            t_turn_on = t!("twofa.turn_on")
        )
    });
    let email = match &view.email {
        Some(email) if view.mails => format!(
            "<li><input type=\"radio\" id=\"by-email\" name=\"how\" value=\"email\">\
<label for=\"by-email\">{}</label></li>",
            t!("twofa.mails_to", email)
        ),
        _ => String::new(),
    };
    let refused = notice.of(FormName::TwoFactor);
    let start = format!(
        "<details class=\"change\"{}>{}<form method=\"post\" action=\"/two-factor\">{csrf}\
<fieldset class=\"scopes\"><legend>{t_get_codes_from}</legend><ul>\
<li><input type=\"radio\" id=\"by-app\" name=\"how\" value=\"app\" checked>\
<label for=\"by-app\">{t_an_app}</label></li>{email}</ul></fieldset>{}\
<p class=\"hint\">{t_signs_out}</p>\
<button>{t_go_on}</button></form></details>",
        open(refused),
        unfolds(if view.setting_up.is_some() {
            t!("twofa.start_again")
        } else if view.two_factor.is_some() {
            t!("twofa.change_where")
        } else {
            t!("twofa.set_up")
        }),
        password_field().html(FormName::TwoFactor, refused),
        t_get_codes_from = t!("twofa.get_codes_from"),
        t_an_app = t!("twofa.an_app"),
        t_signs_out = t!("twofa.signs_out"),
        t_go_on = t!("common.go_on")
    );
    let one = |form: FormName, label: &str, hint: &str, action: &str| {
        let refused = notice.of(form);
        format!(
            "<details class=\"change\"{}>{}<form method=\"post\" action=\"{action}\">{csrf}{}\
<p class=\"hint\">{hint}</p><button>{label}</button></form></details>",
            open(refused),
            unfolds(label),
            password_field().html(form, refused),
        )
    };
    let rest = view.two_factor.as_ref().map(|_| {
        [
            one(
                FormName::Recovery,
                t!("twofa.new_codes"),
                t!("twofa.old_codes_stop"),
                "/two-factor/recovery",
            ),
            one(
                FormName::TwoFactorOff,
                t!("twofa.turn_off"),
                t!("twofa.password_alone"),
                "/two-factor/off",
            ),
        ]
        .concat()
    });
    format!(
        "<section id=\"two-factor\"><h2>{t_title}</h2>{now}{}{start}{}</section>",
        proof.unwrap_or_default(),
        rest.unwrap_or_default(),
        t_title = t!("twofa.title")
    )
}

/// What an authenticator app scans or takes typed.
fn scan(view: &Overview, secret: &AppSecret) -> String {
    format!(
        "<p>{t_scan}</p>{}\
<p class=\"hint\">{}</p>",
        picture(&app_address(view, secret)),
        t!("twofa.type_the_key", key = app_key(secret).as_str()),
        t_scan = t!("twofa.scan")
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
        "<svg class=\"scan\" role=\"img\" aria-label=\"{t_picture}\" \
viewBox=\"-4 -4 {whole} {whole}\" shape-rendering=\"crispEdges\">\
<path fill=\"#fff\" d=\"M-4-4h{whole}v{whole}h-{whole}z\"/><path fill=\"#000\" d=\"{dark}\"/></svg>",
        t_picture = t!("twofa.picture")
    )
}

/// The page that asks for the code after the password.
pub(super) fn second_step_page(method: &Method, trusts: bool, notice: &Notice) -> Response {
    let refused = notice.of(FormName::SecondStep);
    let (how, again) = match method {
        Method::App => (
            format!("<p>{t_app}</p>", t_app = t!("second.app")),
            String::new(),
        ),
        Method::Email(address) => (
            format!("<p>{}</p>", t!("second.mail", to = address)),
            format!(
                "<form method=\"post\" action=\"/signin/again\"><p class=\"hint\">{t_look_in_spam}</p><button class=\"quiet\">{t_send_another_code}</button></form>",
                t_look_in_spam = t!("common.look_in_spam"),
                t_send_another_code = t!("common.send_another_code")
            ),
        ),
    };
    let trust = match trusts {
        true => {
            format!(
                "<ul class=\"scopes\"><li><input type=\"checkbox\" id=\"trust\" name=\"trust\" value=\"1\">\
<label for=\"trust\">{t_trust}</label></li></ul>",
                t_trust = t!("second.trust")
            )
        }
        false => String::new(),
    };
    let main = format!(
        "{}<section id=\"second-step\"><h2>{t_title}</h2>{how}\
<form method=\"post\" action=\"/signin/code\">{}{trust}<button>{t_sign_in}</button></form>{again}</section>\
<section id=\"lost\"><h2>{t_no_way}</h2>\
<p>{t_no_way_answer}</p></section><p><a href=\"/signin\">{t_another}</a></p>",
        notice_line(notice),
        Field {
            input: SECOND_STEP,
            ..second_code()
        }
        .html(FormName::SecondStep, refused),
        t_title = t!("second.title"),
        t_no_way = t!("second.no_way"),
        t_no_way_answer = t!("second.no_way_answer"),
        t_another = t!("second.another"),
        t_sign_in = t!("common.sign_in")
    );
    let title = t!("second.page");
    signed_out(title, t!("common.your_account"), &main, "", notice.status())
}

/// The page that shows recovery codes, this once; `turned_on` when they came with 2FA.
pub(super) fn recovery_page(codes: &[String], turned_on: bool) -> Response {
    let list: String = codes
        .iter()
        .map(|code| format!("<li>{}</li>", escape(code)))
        .collect();
    let done = if turned_on {
        t!("recovery.on")
    } else {
        t!("recovery.old_ones")
    };
    let main = format!(
        "{}<section id=\"recovery\"><h2>{t_title}</h2>\
<p>{t_why}</p><ul class=\"codes\">{list}</ul>\
<p><a class=\"button\" href=\"/#two-factor\">{t_kept}</a></p></section>",
        notice_line(&Notice::Done(done)),
        t_title = t!("recovery.title"),
        t_why = t!("recovery.why"),
        t_kept = t!("recovery.kept")
    );
    signed_out(
        t!("recovery.page"),
        t!("common.your_account"),
        &main,
        "",
        200,
    )
}

/// The account's email address and, while this site can mail, its change; nothing for a player who
/// has no address and cannot give one.
fn email(view: &Overview, csrf: &str, notice: &Notice) -> String {
    let title = t!("email.title");
    let now = match (&view.email, view.mails) {
        (Some(email), _) => format!("<p>{}</p>", t!("email.yours", email)),
        (None, true) => {
            format!("<p>{t_none}</p>", t_none = t!("email.none"))
        }
        (None, false) => return String::new(),
    };
    if !view.mails {
        return format!("<section id=\"email\"><h2>{title}</h2>{now}</section>");
    }
    let proof = view.proving.as_ref().map(|address| {
        let refused = notice.of(FormName::EmailProof);
        let code = Field {
            name: "code",
            label: t!("common.code"),
            hint: t!("common.proof_hint"),
            input: PROOF,
            value: None,
        };
        format!(
            "<p>{}</p>\
<form method=\"post\" action=\"/email/code\">{csrf}{}<button>{t_use}</button></form>",
            t!("email.on_its_way", to = address),
            code.html(FormName::EmailProof, refused),
            t_use = t!("email.use")
        )
    });
    let refused = notice.of(FormName::Email);
    let fields = [
        Field {
            name: "email",
            label: t!("email.new"),
            hint: t!("email.new_hint"),
            input: EMAIL,
            value: refused.map(|refusal| refusal.email.as_str()),
        },
        Field {
            name: "password",
            label: t!("common.password"),
            hint: "",
            input: PASSWORD,
            value: None,
        },
    ];
    let fields = fields
        .iter()
        .map(|field| field.html(FormName::Email, refused));
    let label = if view.email.is_some() {
        t!("email.change")
    } else {
        t!("email.add")
    };
    format!(
        "<section id=\"email\"><h2>{title}</h2>{now}{}<details class=\"change\"{}>{}\
<form method=\"post\" action=\"/email\">{csrf}{}<button>{t_mail_me_a_code}</button></form></details>{}</section>",
        proof.unwrap_or_default(),
        open(refused),
        unfolds(label),
        fields.collect::<String>(),
        news_mail(view, csrf),
        t_mail_me_a_code = t!("common.mail_me_a_code")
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
<fieldset class=\"scopes\"><legend>{t_title}</legend><ul><li>\
<input type=\"checkbox\" id=\"news\" name=\"news\" value=\"1\"{on}>\
<label for=\"news\">{t_mail_me}</label></li></ul></fieldset>\
<p class=\"hint\">{t_ends}</p><button>{t_save}</button></form>",
        t_title = t!("newsmail.title"),
        t_mail_me = t!("newsmail.mail_me"),
        t_ends = t!("newsmail.ends"),
        t_save = t!("common.save")
    )
}

/// The page of a news mail's link, which ends the news of who has `key`; once that is `done` it says so.
pub(super) fn stop_news_page(key: &str, done: bool) -> Response {
    let main = if done {
        format!(
            "<section><p>{t_stopped}</p>\
<p><a href=\"/\">{t_to_the_front}</a></p></section>",
            t_stopped = t!("newsmail.stopped"),
            t_to_the_front = t!("common.to_the_front")
        )
    } else {
        format!(
            "<section><p>{t_agreed}</p>\
<form method=\"post\" action=\"{}?key={}\"><button>{t_stop}</button></form></section>",
            crate::mailing::STOP,
            escape(key),
            t_agreed = t!("newsmail.agreed"),
            t_stop = t!("newsmail.stop")
        )
    };
    signed_out(t!("newsmail.page"), t!("newsmail.title"), &main, "", 200)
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
            choice("on_maps", view.shows.on_maps, t!("privacy.maps")),
        ),
        false => ("", String::new()),
    };
    format!(
        "<section id=\"privacy\"><h2>{t_title}</h2>\
<form method=\"post\" action=\"/privacy\">{csrf}{asks_maps}\
<fieldset class=\"scopes\"><legend>{t_others_see}</legend><ul>{}{}{}</ul></fieldset>\
<p class=\"hint\">{t_profile_is}</p><button>{t_save}</button></form></section>",
        choice("public_profile", view.shows.profile, t!("privacy.anyone")),
        choice(
            "off_boards",
            view.shows.off_boards,
            t!("privacy.off_boards")
        ),
        maps,
        t_title = t!("privacy.title"),
        t_others_see = t!("privacy.others_see"),
        t_profile_is = t!("privacy.profile_is"),
        t_save = t!("common.save")
    )
}

/// The apps the player allows, each with its way out.
fn apps(view: &Overview, csrf: &str) -> String {
    let rows = view.apps.iter().map(|grant| {
        let sees = grant.scopes.iter().map(|scope| {
            let known = scope.parse::<ApiScope>().map(scope_text);
            format!("<li>{}</li>", escape(known.unwrap_or(scope)))
        });
        let used = grant.used_at.map(|at| when(at, view.now));
        format!(
            "<tr><td data-label=\"{t_app}\">{}</td><td data-label=\"{t_may_see}\"><ul>{}</ul></td>\
<td data-label=\"{t_allowed}\">{}</td><td data-label=\"{t_last_used}\">{}</td>\
<td><form method=\"post\" action=\"/apps/withdraw\">{csrf}\
<input type=\"hidden\" name=\"app\" value=\"{}\">\
<button class=\"quiet\" aria-label=\"{}\">{t_withdraw}</button></form></td></tr>",
            escape(&grant.name),
            sees.collect::<String>(),
            when(grant.granted_at, view.now),
            used.unwrap_or_else(|| t!("apps.not_yet").into()),
            grant.app,
            t!("apps.withdraw_one", app = grant.name),
            t_app = t!("apps.app"),
            t_may_see = t!("apps.may_see"),
            t_allowed = t!("apps.allowed"),
            t_last_used = t!("apps.last_used"),
            t_withdraw = t!("apps.withdraw")
        )
    });
    let table = match view.apps.len() {
        0 => format!("<p>{t_none}</p>", t_none = t!("apps.none")),
        _ => format!(
            "<p>{t_about}</p>\
<table><thead><tr><th scope=\"col\">{t_app}</th><th scope=\"col\">{t_may_see}</th>\
<th scope=\"col\">{t_allowed}</th><th scope=\"col\">{t_last_used}</th><th scope=\"col\">{t_withdraw}</th></tr></thead>\
<tbody>{}</tbody></table>",
            rows.collect::<String>(),
            t_app = t!("apps.app"),
            t_may_see = t!("apps.may_see"),
            t_allowed = t!("apps.allowed"),
            t_last_used = t!("apps.last_used"),
            t_withdraw = t!("apps.withdraw"),
            t_about = t!("apps.about")
        ),
    };
    let own = match view.has(Feature::AppRequests) {
        true => format!(
            "<p><a href=\"/developer\">{t_make_your_own}</a></p>",
            t_make_your_own = t!("apps.make_your_own")
        ),
        false => String::new(),
    };
    format!(
        "<section id=\"apps\"><h2>{t_title}</h2>{table}\
{own}</section>",
        t_title = t!("apps.title"),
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

/// What `scope` lets an app see, as the player who is asked reads it.
pub(super) fn scope_text(scope: ApiScope) -> &'static str {
    match scope {
        ApiScope::Openid => t!("scopes.openid"),
        ApiScope::Profile => t!("scopes.profile"),
        ApiScope::Inventory => t!("scopes.inventory"),
        ApiScope::Currencies => t!("scopes.currencies"),
        ApiScope::Playtime => t!("scopes.playtime"),
        ApiScope::Claims => t!("scopes.claims"),
        ApiScope::Collections => t!("scopes.collections"),
        ApiScope::Stats => t!("scopes.stats"),
        ApiScope::Clubs => t!("scopes.clubs"),
        ApiScope::Items => t!("scopes.items"),
        ApiScope::Friends => t!("scopes.friends"),
        ApiScope::Trades => t!("scopes.trades"),
        ApiScope::Listings => t!("scopes.listings"),
    }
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
            scope_text(*scope)
        )
    });
    let scopes = scopes.collect::<String>();
    let scopes = match scopes.as_str() {
        "" => String::new(),
        list => format!(
            "<fieldset class=\"scopes\"><legend>{t_it_may_see}</legend><ul>{list}</ul></fieldset>",
            t_it_may_see = t!("consent.it_may_see")
        ),
    };
    let (title, asks, who) = match signs_in {
        true => (
            t!("consent.sign_in", app = name),
            t!("consent.wants_sign_in", app = name),
            format!("<p>{}</p>", t!("consent.learns")),
        ),
        false => (
            Html::from(t!("consent.share")),
            t!("consent.asks", app = name),
            String::new(),
        ),
    };
    let homepage = app.homepage.as_deref().map(|page| {
        let page = escape(page);
        format!("<p>{}</p>", t!("consent.its_page", page))
    });
    let (action, field, back) = match &asking.way {
        Way::Back(redirect) => (super::api::AUTHORIZE, "request", Some(redirect.source())),
        Way::Device => (super::api::DEVICE, "user_code", None),
    };
    let verified = if app.verified {
        format!(
            "<p class=\"notice\" role=\"note\">{t_verified}</p>",
            t_verified = t!("consent.verified")
        )
    } else {
        String::new()
    };
    let query = escape(asking.query);
    let (warning, leads) = match &back {
        Some(back) => (
            String::new(),
            t!("consent.back_to", site = back.trim_end_matches(':')),
        ),
        None => (
            format!(
                "<p class=\"notice\" role=\"note\">{}</p>",
                match signs_in {
                    true => t!("consent.only_if_you_sign_in", code = query),
                    false => t!("consent.only_if_you_data", code = query),
                }
            ),
            t!("consent.at_your_device").into(),
        ),
    };
    let main = format!(
        "{}<section id=\"consent\"><h2>{asks}</h2>{verified}{warning}<p>{}</p>{}{who}\
<form method=\"post\" action=\"{action}\">\
<input type=\"hidden\" name=\"csrf\" value=\"{csrf}\">\
<input type=\"hidden\" name=\"{field}\" value=\"{query}\">\
{scopes}<p class=\"hint\">{t_never_sees}</p>\
<p class=\"hint\">{leads}</p>\
<div class=\"answers\"><button name=\"answer\" value=\"allow\">{t_allow}</button>\
<button class=\"quiet\" name=\"answer\" value=\"refuse\">{t_refuse}</button></div></form></section>",
        notice_line(notice),
        escape(&app.about),
        homepage.unwrap_or_default(),
        t_never_sees = t!("consent.never_sees"),
        t_allow = t!("consent.allow"),
        t_refuse = t!("consent.refuse")
    );
    let header = format!(
        "<h1>{title}</h1><p>{}</p>",
        t!("consent.signed_in_as", name = asking.player)
    );
    let page = document(
        &match signs_in {
            true => t!("consent.page_sign_in", app = name),
            false => t!("consent.page_share").into(),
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
        "{}<section id=\"device\"><h2>{t_title}</h2>\
<p>{t_shows}</p>\
<form method=\"post\" action=\"{}\"><input type=\"hidden\" name=\"csrf\" value=\"{csrf}\">\
<label for=\"user_code\">{t_code}</label>\
<input id=\"user_code\" name=\"user_code\" value=\"{}\" {CODE} required maxlength=\"12\" \
aria-describedby=\"user_code-hint\">\
<p class=\"hint\" id=\"user_code-hint\">{t_only}</p>\
<button>{t_continue}</button></form></section>",
        notice_line(notice),
        super::api::DEVICE,
        escape(code),
        t_title = t!("device.title"),
        t_shows = t!("device.shows"),
        t_code = t!("code.label"),
        t_only = t!("device.only"),
        t_continue = t!("common.continue")
    );
    let title = t!("device.page");
    signed_out(title, t!("device.connect"), &main, "", notice.status())
}

/// The page after a player answered the app `app` of another device.
pub(super) fn device_done_page(app: &str, allowed: bool) -> Response {
    let said = if allowed {
        t!("device.allowed", app)
    } else {
        t!("device.refused", app)
    };
    let main = format!(
        "<p class=\"notice done\" role=\"status\">{said}</p><p><a href=\"/\">{t_to_your_account}</a></p>",
        t_to_your_account = t!("common.to_your_account")
    );
    signed_out(t!("device.page"), t!("device.connect"), &main, "", 200)
}

/// The page of an app's question that goes nowhere.
pub(super) fn wrong_ask_page(status: u16, why: &str) -> Response {
    let main = format!(
        "{}<p>{t_nothing_shared}</p>\
<p><a href=\"/\">{t_to_your_account}</a></p>",
        notice_line(&whole(status, why)),
        t_nothing_shared = t!("consent.nothing_shared"),
        t_to_your_account = t!("common.to_your_account")
    );
    signed_out(
        t!("consent.page_wrong"),
        t!("common.your_account"),
        &main,
        "",
        status,
    )
}

/// A page that goes on to `address`, of this site.
pub(super) fn onward_page(address: &str) -> Response {
    let main = format!(
        "<p><a href=\"{}\">{t_continue}</a></p>",
        escape(address),
        t_continue = t!("common.continue")
    );
    signed_out(SERVER, t!("common.your_account"), &main, "", 200)
        .with_header("Refresh", format!("0; url={address}"))
}

/// The page of the API; `scripted` when it can send requests.
pub(super) fn api_page(server: &str, main: &str, scripted: bool) -> Response {
    let header = format!("<h1>API</h1><p>{}</p>", t!("api.lead", server));
    let page = document("<!--server--> API", &header, main, "", 200);
    if scripted {
        page.with_policy(JOIN_POLICY)
    } else {
        page
    }
}

fn data(csrf: &str) -> String {
    format!(
        "<section id=\"data\"><h2>{t_title}</h2>\
<p>{t_about}</p>\
<form method=\"post\" action=\"/data\">{csrf}<button class=\"quiet\">{t_download}</button></form></section>",
        t_title = t!("data.title"),
        t_about = t!("data.about"),
        t_download = t!("data.download")
    )
}

fn delete(view: &Overview, csrf: &str, refused: Option<&Refusal>) -> String {
    if let Some(at) = view.erased_at {
        return format!(
            "<section id=\"delete\"><h2>{t_title}</h2>\
<p>{}</p>\
<form method=\"post\" action=\"/keep\">{csrf}<button>{t_keep}</button></form></section>",
            t!("delete.once_out", at = when(at, view.now)),
            t_keep = t!("delete.keep"),
            t_title = t!("delete.title")
        );
    }
    if !view.sanctions.is_empty() {
        return format!(
            "<section id=\"delete\" class=\"danger\"><h2>{t_title}</h2>\
<p>{t_restricted}</p></section>",
            t_restricted = t!("delete.restricted"),
            t_title = t!("delete.title")
        );
    }
    let method = view.two_factor.as_ref().filter(|_| view.two_factor_on);
    let (code, again) = match method.map(|set| set.secret.is_some()) {
        None => (String::new(), String::new()),
        Some(app) => code_too(FormName::Delete, refused, app, "/delete/code", csrf),
    };
    let confirm = say!("delete.confirm", name = view.called());
    let fields = [
        Field {
            name: "password",
            label: t!("common.password"),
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
        "<section id=\"delete\" class=\"danger\"><h2>{t_title}</h2>\
<p>{t_after_7_days}</p>\
<details class=\"change\"{}>{}{again}\
<form method=\"post\" action=\"/delete\">{csrf}{}{code}\
<p class=\"hint\">{t_what_stays}</p><button class=\"danger\">{t_title}</button></form></details></section>",
        open(refused),
        unfolds(t!("delete.this")),
        fields.collect::<String>(),
        t_after_7_days = t!("delete.after_7_days"),
        t_what_stays = t!("delete.what_stays"),
        t_title = t!("delete.title")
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
    format!(
        "<section class=\"site-notice\" aria-label=\"{t_notice}\">{lines}</section>",
        t_notice = t!("common.notice")
    )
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
                FormName::SignIn => t!("refused.signin"),
                FormName::SignUp => t!("refused.signup"),
                FormName::Proof => t!("refused.proof"),
                FormName::Code => t!("refused.code"),
                FormName::Name => t!("refused.name"),
                FormName::Password => t!("refused.password"),
                FormName::Email | FormName::EmailProof => t!("refused.email"),
                FormName::Delete => t!("refused.delete"),
                FormName::SecondStep => t!("refused.second"),
                FormName::TwoFactor | FormName::TwoFactorCode => t!("refused.twofa_on"),
                FormName::Recovery => t!("refused.recovery"),
                FormName::TwoFactorOff => t!("refused.twofa_off"),
                FormName::Appeal => t!("refused.appeal"),
                FormName::Redeem => t!("refused.redeem"),
                FormName::Passkey => t!("refused.passkey"),
                FormName::PasskeyOff => t!("refused.passkey_off"),
                FormName::App => t!("refused.app"),
                FormName::Forgot => t!("refused.forgot"),
                FormName::Link | FormName::Reset | FormName::Disown => {
                    t!("refused.password")
                }
            };
            format!(
                "{what} <a href=\"#{}-{field}\">{t_see_why}</a>",
                form.word(),
                t_see_why = t!("refused.see_why")
            )
        }
        _ => escape(&refusal.why).into(),
    };
    format!("<p class=\"notice refused\" role=\"alert\">{text}</p>")
}

/// The button that unfolds a change, and folds it again as Cancel.
fn unfolds(label: &str) -> String {
    format!(
        "<summary><span class=\"do\">{label}</span><span class=\"cancel\">{t_cancel}</span></summary>",
        t_cancel = t!("common.cancel")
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
    let (title, heading) = match status {
        404 => (t!("wrong.page_not_found"), t!("wrong.not_found")),
        403 => (t!("wrong.page_not_allowed"), t!("wrong.not_allowed")),
        500.. => (t!("wrong.page_failed"), t!("wrong.failed")),
        _ => (t!("wrong.page_did_not_work"), t!("wrong.did_not_work")),
    };
    let why = match status {
        404 => t!("wrong.no_page").to_owned(),
        _ => super::told(why),
    };
    let main = format!(
        "<section><p>{}</p><p><a href=\"/\">{t_to_the_front}</a></p></section>",
        escape(&why),
        t_to_the_front = t!("common.to_the_front")
    );
    signed_out(title, heading, &main, "", status)
}

/// A club rank as the game shows it (`libretrv_world::clubs::Rank`).
pub(super) fn rank_name(rank: u8) -> &'static str {
    match rank {
        1 => t!("rank.invited"),
        2 => t!("rank.initiate"),
        3 => t!("rank.member"),
        4 => t!("rank.captain"),
        5 => t!("rank.enforcer"),
        6 => t!("rank.officer"),
        7 => t!("rank.vp"),
        8 => t!("rank.president"),
        _ => t!("rank.none"),
    }
}

/// What a sanction keeps the player from; never its reason.
pub(super) fn sanction(row: &SanctionRow) -> &'static str {
    match (row.kind, row.channel) {
        (SanctionKind::Ban, _) => t!("sanction.ban"),
        (SanctionKind::Trade, _) => t!("sanction.trade"),
        (SanctionKind::Kick, _) => t!("sanction.kick"),
        (SanctionKind::Mute, None) => t!("sanction.mute"),
        (SanctionKind::Mute, Some(MuteChannel::Say)) => t!("sanction.local"),
        (SanctionKind::Mute, Some(MuteChannel::World)) => t!("sanction.world"),
        (SanctionKind::Mute, Some(MuteChannel::Global)) => t!("sanction.global"),
        (SanctionKind::Mute, Some(MuteChannel::Club)) => t!("sanction.club"),
        (SanctionKind::Mute, Some(MuteChannel::Whisper)) => t!("sanction.whisper"),
    }
}

/// `at` as a time beside `now`, its UTC date on hover.
pub(super) fn when(at: OffsetDateTime, now: OffsetDateTime) -> Html {
    let relative = if at > now {
        t!("dates.in_time", span = span(at - now))
    } else if now - at < Duration::MINUTE {
        t!("dates.just_now").into()
    } else {
        t!("dates.ago", span = span(now - at))
    };
    let at = at.to_offset(time::UtcOffset::UTC);
    let at = at.replace_nanosecond(0).unwrap_or(at);
    let title = texts::moment(at);
    match at.format(&Rfc3339) {
        Ok(machine) => Html::made(format!(
            "<time datetime=\"{machine}\" title=\"{title}\">{relative}</time>"
        )),
        Err(_) => relative,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn times_and_numbers_read_plainly() {
        let now = OffsetDateTime::UNIX_EPOCH + Duration::days(1_000);
        let ago = |long| when(now - long, now);
        assert_eq!(
            &*ago(Duration::hours(3)),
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
