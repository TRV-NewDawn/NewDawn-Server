//! What trvd can check itself of the services it stands on (`server.health`): its mail server, its
//! human check, the launcher's file host, its disk and the certificate of its public address.

use std::net::{TcpStream, ToSocketAddrs};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use libretrv_admin::results::{HealthCheck, HealthPart, HealthReport, HealthState};
use rustls::client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier};
use rustls::pki_types::{CertificateDer, ServerName, UnixTime};
use rustls::{DigitallySignedStruct, SignatureScheme};
use time::macros::format_description;
use time::{OffsetDateTime, PrimitiveDateTime};

use crate::admin::timestamp;
use crate::captcha::web_agent;
use crate::net::lock;
use crate::server::Shared;

/// How long what it saw does without `again`.
const FRESH: Duration = Duration::from_secs(600);

/// The shortest time between two looks: each one signs in to the mail server.
const LEAST: Duration = Duration::from_secs(30);

/// How long a server may take for each step of a handshake.
const STEP: Duration = Duration::from_secs(5);

/// Days a certificate has left when someone should look; most renew with 30 left.
const DAYS_SOON: i64 = 14;

type Seen = (HealthState, String);

/// `server.health`. A second caller waits for the first one's look and gets it too.
pub(crate) async fn report(shared: &Shared, again: bool) -> HealthReport {
    let mut kept = shared.moderation.health.lock().await;
    let longest = if again { LEAST } else { FRESH };
    if let Some((at, report)) = &*kept
        && at.elapsed() < longest
    {
        return report.clone();
    }
    let (mail, human, files, disk, certificate) = tokio::join!(
        mail(shared),
        human_check(shared),
        file_host(shared),
        disk(shared),
        certificate(shared)
    );
    let checked_at = timestamp(OffsetDateTime::now_utc());
    let checks = [
        (HealthPart::Mail, mail),
        (HealthPart::HumanCheck, human),
        (HealthPart::FileHost, files),
        (HealthPart::Disk, disk),
        (HealthPart::Certificate, certificate),
    ]
    .into_iter()
    .map(|(part, (state, detail))| HealthCheck {
        part,
        state,
        detail,
        checked_at,
    })
    .collect();
    let report = HealthReport { checks };
    *kept = Some((Instant::now(), report.clone()));
    report
}

fn off(what: &str) -> Seen {
    (HealthState::Off, what.to_owned())
}

/// Runs a check that blocks.
async fn blocking(check: impl FnOnce() -> Seen + Send + 'static) -> Seen {
    let seen = tokio::task::spawn_blocking(check).await;
    seen.unwrap_or_else(|error| (HealthState::Unknown, format!("the check failed: {error}")))
}

async fn mail(shared: &Shared) -> Seen {
    let setup = shared.web_sign_ups.setup();
    let Some(mailer) = setup.mailer else {
        return off("No mail server is set.");
    };
    match mailer.check(shared.auth.public_host.as_deref()).await {
        Ok(()) if setup.proven => (
            HealthState::Good,
            "The mail server answers and takes the sign-in.".to_owned(),
        ),
        Ok(()) => (
            HealthState::Soon,
            "The mail server answers, but nobody has confirmed a test mail.".to_owned(),
        ),
        Err(why) => (HealthState::Bad, why),
    }
}

async fn human_check(shared: &Shared) -> Seen {
    let Some(captcha) = shared.web_sign_ups.setup().captcha else {
        return off("The human check is not set.");
    };
    match captcha.is_known(&shared.auth.captcha_verify).await {
        Ok(true) => (
            HealthState::Good,
            "Cloudflare answers and knows the secret key.".to_owned(),
        ),
        Ok(false) => (
            HealthState::Bad,
            "Cloudflare does not know the secret key, so nobody can sign up.".to_owned(),
        ),
        Err(error) => (HealthState::Unknown, error.to_string()),
    }
}

async fn file_host(shared: &Shared) -> Seen {
    let list = (shared.launcher.as_ref()).and_then(crate::web::launcher::Details::file_list);
    let Some(list) = list else {
        return off("The launcher has no file host.");
    };
    blocking(move || match web_agent().get(&list).call() {
        Ok(answer) if answer.status().is_success() => (
            HealthState::Good,
            "It answers and has the game version played here.".to_owned(),
        ),
        Ok(answer) => (
            HealthState::Bad,
            format!("It answers {} for {list}.", answer.status().as_u16()),
        ),
        Err(error) => (
            HealthState::Unknown,
            format!("No answer for {list}: {error}"),
        ),
    })
    .await
}

async fn disk(shared: &Shared) -> Seen {
    let Some(db) = shared.moderation.db_path().map(PathBuf::from) else {
        return off("The store is in memory.");
    };
    let backups = shared.moderation.backup_dir();
    blocking(move || {
        let mut worst = (HealthState::Good, Vec::new());
        let places = [("Database", Some(db)), ("Backups", backups)];
        for (what, path) in places {
            // The backups' folder is made with the first one.
            let Some(path) = path.filter(|path| path.exists()) else {
                continue;
            };
            let space = match rustix::fs::statvfs(&path) {
                Ok(space) => space,
                Err(error) => return (HealthState::Unknown, format!("{what}: {error}")),
            };
            let free = space.f_bavail.saturating_mul(space.f_frsize);
            let share = space.f_bavail.saturating_mul(100) / space.f_blocks.max(1);
            let state = match share {
                0..3 => HealthState::Bad,
                3..10 => HealthState::Soon,
                _ => HealthState::Good,
            };
            if state == HealthState::Bad || worst.0 == HealthState::Good {
                worst.0 = state;
            }
            let gib = free / (1 << 30);
            worst.1.push(format!("{what}: {gib} GiB free, {share} %"));
        }
        (worst.0, format!("{}.", worst.1.join("; ")))
    })
    .await
}

async fn certificate(shared: &Shared) -> Seen {
    let url = shared.auth.public_url.as_deref();
    let Some(place) = url.and_then(|url| url.strip_prefix("https://")) else {
        return off("The server has no https address of its own (auth.public_url).");
    };
    let (host, port) = match place.rsplit_once(':') {
        Some((host, port)) if !port.contains(']') => (host.to_owned(), port.parse().ok()),
        _ => (place.to_owned(), Some(443)),
    };
    blocking(move || {
        let ends = port
            .ok_or_else(|| "the port is no number".to_owned())
            .and_then(|port| shown_certificate(&host, port))
            .and_then(|der| {
                ends_at(&der).ok_or_else(|| "its certificate cannot be read".to_owned())
            });
        match ends {
            Ok(ends) => left(ends, OffsetDateTime::now_utc()),
            Err(why) => (
                HealthState::Unknown,
                format!("No certificate seen at {host}: {why}"),
            ),
        }
    })
    .await
}

fn left(ends: OffsetDateTime, now: OffsetDateTime) -> Seen {
    let days = (ends - now).whole_days();
    let day = ends.date();
    if ends <= now {
        return (HealthState::Bad, format!("It ran out on {day}."));
    }
    let state = if days < DAYS_SOON {
        HealthState::Soon
    } else {
        HealthState::Good
    };
    (state, format!("It has {days} days left, until {day}."))
}

/// Keeps the certificate a server shows and refuses it, which ends the handshake: nothing is ever
/// sent over a connection that was not checked, and one that ran out can still be read.
#[derive(Debug, Default)]
struct Look(Mutex<Option<Vec<u8>>>);

impl ServerCertVerifier for Look {
    fn verify_server_cert(
        &self,
        end_entity: &CertificateDer<'_>,
        _intermediates: &[CertificateDer<'_>],
        _server_name: &ServerName<'_>,
        _ocsp_response: &[u8],
        _now: UnixTime,
    ) -> Result<ServerCertVerified, rustls::Error> {
        *lock(&self.0) = Some(end_entity.to_vec());
        Err(rustls::Error::General("seen".to_owned()))
    }

    fn verify_tls12_signature(
        &self,
        _message: &[u8],
        _cert: &CertificateDer<'_>,
        _dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        Err(rustls::Error::General("seen".to_owned()))
    }

    fn verify_tls13_signature(
        &self,
        _message: &[u8],
        _cert: &CertificateDer<'_>,
        _dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        Err(rustls::Error::General("seen".to_owned()))
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        rustls::crypto::aws_lc_rs::default_provider()
            .signature_verification_algorithms
            .supported_schemes()
    }
}

/// The certificate `host` shows on `port`; else why there is none.
fn shown_certificate(host: &str, port: u16) -> Result<Vec<u8>, String> {
    let bare = host.trim_start_matches('[').trim_end_matches(']');
    let name = ServerName::try_from(bare.to_owned()).map_err(|error| error.to_string())?;
    let look = Arc::new(Look::default());
    let provider = Arc::new(rustls::crypto::aws_lc_rs::default_provider());
    let config = rustls::ClientConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .map_err(|error| error.to_string())?
        .dangerous()
        .with_custom_certificate_verifier(Arc::clone(&look) as Arc<dyn ServerCertVerifier>)
        .with_no_client_auth();
    let mut handshake =
        rustls::ClientConnection::new(Arc::new(config), name).map_err(|error| error.to_string())?;
    let mut why = "its name leads nowhere".to_owned();
    for addr in (bare, port).to_socket_addrs().map_err(|e| e.to_string())? {
        let mut stream = match TcpStream::connect_timeout(&addr, STEP) {
            Ok(stream) => stream,
            Err(error) => {
                why = format!("not reached from here: {error}");
                continue;
            }
        };
        let limits =
            (stream.set_read_timeout(Some(STEP))).and(stream.set_write_timeout(Some(STEP)));
        limits.map_err(|error| error.to_string())?;
        let ended = handshake.complete_io(&mut stream);
        if let Some(der) = lock(&look.0).take() {
            return Ok(der);
        }
        return Err(ended.err().map_or_else(
            || "it showed no certificate".to_owned(),
            |error| error.to_string(),
        ));
    }
    Err(why)
}

/// One DER element at the start of `der`: its tag, its content and what follows it.
fn element(der: &[u8]) -> Option<(u8, &[u8], &[u8])> {
    let (&tag, rest) = der.split_first()?;
    let (&first, rest) = rest.split_first()?;
    let (length, rest) = if first < 0x80 {
        (usize::from(first), rest)
    } else {
        let (bytes, rest) = rest.split_at_checked(usize::from(first & 0x7f))?;
        if bytes.is_empty() || bytes.len() > 4 {
            return None;
        }
        let length = bytes
            .iter()
            .fold(0, |all, byte| all << 8 | usize::from(*byte));
        (length, rest)
    };
    let (content, rest) = rest.split_at_checked(length)?;
    Some((tag, content, rest))
}

/// When an X.509 certificate ends: the second time of its `validity` (RFC 5280, 4.1).
fn ends_at(der: &[u8]) -> Option<OffsetDateTime> {
    let (_, certificate, _) = element(der)?;
    let (_, mut rest, _) = element(certificate)?;
    // The version is optional; the serial, the signature's algorithm and the issuer follow.
    let (tag, _, after) = element(rest)?;
    if tag == 0xa0 {
        rest = after;
    }
    for _ in 0..3 {
        rest = element(rest)?.2;
    }
    let (_, validity, _) = element(rest)?;
    let (_, _, after) = element(validity)?;
    let (tag, ends, _) = element(after)?;
    let ends = std::str::from_utf8(ends).ok()?;
    let ends = match tag {
        0x17 => {
            let century = if ends.get(..2)?.parse::<u8>().ok()? < 50 {
                "20"
            } else {
                "19"
            };
            format!("{century}{ends}")
        }
        0x18 => ends.to_owned(),
        _ => return None,
    };
    let form = format_description!("[year][month][day][hour][minute][second]Z");
    Some(PrimitiveDateTime::parse(&ends, form).ok()?.assume_utc())
}

#[cfg(test)]
mod tests {
    use super::*;
    use time::macros::datetime;

    /// A certificate made for this test, for `login.example.org`.
    const CERTIFICATE: &str = "\
        3082018e30820133a0030201020214130dc9efc77033f78e0e6fe438eb014cc31f772e300a06082a8648ce3d04\
        0302301c311a301806035504030c116c6f67696e2e6578616d706c652e6f7267301e170d323630313031303030\
        3030305a170d3236303430313132303030305a301c311a301806035504030c116c6f67696e2e6578616d706c65\
        2e6f72673059301306072a8648ce3d020106082a8648ce3d03010703420004cbf38515e56ae880906eadec0f01\
        1c22e550d21ab9f77ef5483fbd53346d1a4966af01f310c05ffe05ffeff065db07aa36a624ef8693c46212dc63\
        aa9cf14f41a3533051301d0603551d0e041604147009771bb4c85b7a52efcefab4e71587d63ea46e301f060355\
        1d230418301680147009771bb4c85b7a52efcefab4e71587d63ea46e300f0603551d130101ff040530030101ff\
        300a06082a8648ce3d0403020349003046022100b3f25911ae1387165d7918d1509a0db36993319b5ed111f617\
        4635f91b086245022100d4060fbfeee90e5c38e4056b945e444a28a051a1dfdc5aff7c6662404afc185a";

    #[test]
    fn a_certificates_end_is_read() {
        let der = hex::decode(CERTIFICATE).unwrap();
        let ends = ends_at(&der).unwrap();
        assert_eq!(ends, datetime!(2026-04-01 12:00 UTC));
        for cut in 0..der.len() {
            assert_eq!(ends_at(&der[..cut]), None, "cut at {cut}");
        }
        let state = |now| left(ends, now).0;
        assert_eq!(state(datetime!(2026-02-01 0:00 UTC)), HealthState::Good);
        assert_eq!(state(datetime!(2026-03-25 0:00 UTC)), HealthState::Soon);
        assert_eq!(state(datetime!(2026-04-01 12:00 UTC)), HealthState::Bad);
    }

    #[test]
    fn a_closed_port_is_not_a_bad_certificate() {
        let free = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = free.local_addr().unwrap().port();
        drop(free);
        let why = shown_certificate("127.0.0.1", port).unwrap_err();
        assert!(why.starts_with("not reached from here"), "{why}");
    }
}
