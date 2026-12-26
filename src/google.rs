//! Signing in to Google and talking to the Calendar API.

use crate::model::{Calendar, Event, EventTime, Reminder, Status, Window};
use crate::store::Client;
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use jiff::{SignedDuration, Timestamp, civil::Date};
use reqwest::StatusCode;
use reqwest::blocking::{Client as Http, RequestBuilder, Response};
use serde::Deserialize;
use serde::de::DeserializeOwned;
use sha2::{Digest, Sha256};
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration as StdDuration, Instant};
use url::Url;

const AUTH_URL: &str = "https://accounts.google.com/o/oauth2/v2/auth";
const TOKEN_URL: &str = "https://oauth2.googleapis.com/token";
const REVOKE_URL: &str = "https://oauth2.googleapis.com/revoke";
const API_URL: &str = "https://www.googleapis.com/calendar/v3";

/// Enough to list calendars, read events and quick-add one. Not enough to change sharing,
/// or to create or delete calendars.
const SCOPES: [&str; 2] = [
    "https://www.googleapis.com/auth/calendar.calendarlist.readonly",
    "https://www.googleapis.com/auth/calendar.events",
];
const SIGN_IN_TIMEOUT: StdDuration = StdDuration::from_secs(5 * 60);

#[derive(Debug)]
pub enum Error {
    /// Google no longer accepts the saved sign-in.
    SignIn,
    Other(String),
}

impl Error {
    fn other(message: impl Into<String>) -> Self {
        Self::Other(message.into())
    }
}

impl From<reqwest::Error> for Error {
    fn from(e: reqwest::Error) -> Self {
        Self::Other(if e.is_timeout() {
            "Google took too long to answer".into()
        } else if e.is_connect() {
            "Can't reach Google".into()
        } else {
            // The URL can hold a calendar ID, which is usually an email address.
            e.without_url().to_string()
        })
    }
}

type Result<T> = std::result::Result<T, Error>;

/// Must first be called on a thread that is allowed to block.
fn http() -> &'static Http {
    static HTTP: OnceLock<Http> = OnceLock::new();
    HTTP.get_or_init(|| {
        Http::builder()
            .https_only(true)
            .redirect(reqwest::redirect::Policy::none())
            .connect_timeout(StdDuration::from_secs(10))
            .timeout(StdDuration::from_secs(30))
            .user_agent("GMinder")
            .build()
            .expect("the HTTP client could not start")
    })
}

// ---------------------------------------------------------------------------------------------
// Sign-in
// ---------------------------------------------------------------------------------------------

/// Reads the client file that Google Cloud offers for download. Only the ID and secret are
/// used; the endpoints in the file are ignored so that a doctored file can't redirect sign-in.
pub fn parse_client(json: &str) -> std::result::Result<Client, String> {
    #[derive(Deserialize)]
    struct File {
        installed: Option<Inner>,
        web: Option<Inner>,
    }
    #[derive(Deserialize)]
    struct Inner {
        client_id: String,
        #[serde(default)]
        client_secret: String,
    }
    let file: File =
        serde_json::from_str(json).map_err(|_| "That isn't a Google OAuth client file.")?;
    let inner = match (file.installed, file.web) {
        (Some(inner), _) => inner,
        (None, Some(_)) => {
            return Err("That client is for a web app. Create one of type \"Desktop app\".".into());
        }
        (None, None) => return Err("That isn't a Google OAuth client file.".into()),
    };
    if !inner.client_id.ends_with(".apps.googleusercontent.com") {
        return Err("The client ID in that file isn't a Google one.".into());
    }
    Ok(Client {
        id: inner.client_id,
        secret: inner.client_secret,
    })
}

fn random_token() -> Result<String> {
    let mut bytes = [0u8; 32];
    getrandom::fill(&mut bytes).map_err(|e| Error::other(format!("No random numbers: {e}")))?;
    Ok(URL_SAFE_NO_PAD.encode(bytes))
}

fn challenge(verifier: &str) -> String {
    URL_SAFE_NO_PAD.encode(Sha256::digest(verifier.as_bytes()))
}

#[derive(Deserialize)]
struct TokenResponse {
    access_token: String,
    expires_in: i64,
    refresh_token: Option<String>,
    #[serde(default)]
    scope: String,
}

/// Runs the browser sign-in and returns the refresh token.
pub fn sign_in(
    client: &Client,
    cancelled: &AtomicBool,
    open_browser: impl FnOnce(&str) -> std::result::Result<(), String>,
) -> Result<String> {
    // Bound to loopback on a port the system picks, for this one sign-in only.
    let listener = TcpListener::bind(("127.0.0.1", 0))
        .map_err(|e| Error::other(format!("Can't listen for the sign-in: {e}")))?;
    let port = listener
        .local_addr()
        .map_err(|e| Error::other(e.to_string()))?
        .port();
    let redirect = format!("http://127.0.0.1:{port}");
    let state = random_token()?;
    let verifier = random_token()?;

    let mut url = Url::parse(AUTH_URL).expect("constant URL");
    url.query_pairs_mut()
        .append_pair("client_id", &client.id)
        .append_pair("redirect_uri", &redirect)
        .append_pair("response_type", "code")
        .append_pair("scope", &SCOPES.join(" "))
        .append_pair("state", &state)
        .append_pair("code_challenge", &challenge(&verifier))
        .append_pair("code_challenge_method", "S256")
        .append_pair("access_type", "offline")
        .append_pair("prompt", "consent");
    open_browser(url.as_str()).map_err(Error::Other)?;

    let code = wait_for_code(&listener, &state, cancelled, SIGN_IN_TIMEOUT)?;
    drop(listener);

    let response = http()
        .post(TOKEN_URL)
        .form(&[
            ("client_id", client.id.as_str()),
            ("client_secret", &client.secret),
            ("code", &code),
            ("code_verifier", &verifier),
            ("grant_type", "authorization_code"),
            ("redirect_uri", &redirect),
        ])
        .send()?;
    let token: TokenResponse = token_response(response)?;
    if !SCOPES
        .iter()
        .all(|s| token.scope.split(' ').any(|granted| granted == *s))
    {
        return Err(Error::other(
            "GMinder needs both calendar permissions. Sign in again and tick both boxes.",
        ));
    }
    token
        .refresh_token
        .ok_or_else(|| Error::other("Google didn't return a lasting sign-in. Try again."))
}

fn wait_for_code(
    listener: &TcpListener,
    state: &str,
    cancelled: &AtomicBool,
    timeout: StdDuration,
) -> Result<String> {
    listener
        .set_nonblocking(true)
        .map_err(|e| Error::other(e.to_string()))?;
    let deadline = Instant::now() + timeout;
    while Instant::now() < deadline {
        if cancelled.load(Ordering::Relaxed) {
            return Err(Error::other("Sign-in cancelled."));
        }
        match listener.accept() {
            // Browsers also ask for things like /favicon.ico, and any local program can
            // connect, so whatever lacks the right state is turned away and we keep waiting.
            Ok((stream, _)) => {
                if let Some(result) = answer(stream, state) {
                    return result;
                }
            }
            Err(_) => std::thread::sleep(StdDuration::from_millis(100)),
        }
    }
    Err(Error::other("Sign-in timed out. Try again."))
}

fn answer(mut stream: TcpStream, state: &str) -> Option<Result<String>> {
    stream.set_nonblocking(false).ok()?;
    stream
        .set_read_timeout(Some(StdDuration::from_secs(2)))
        .ok()?;
    let mut request = Vec::new();
    let mut chunk = [0u8; 2048];
    // Read all the headers: closing with some unread would reset the browser's connection.
    while !request.windows(4).any(|w| w == b"\r\n\r\n") && request.len() < 64 * 1024 {
        match stream.read(&mut chunk) {
            Ok(n) if n > 0 => request.extend_from_slice(&chunk[..n]),
            _ => break,
        }
    }
    let line = String::from_utf8_lossy(request.split(|b| *b == b'\n').next()?).into_owned();
    let result = parse_redirect(&line, state);
    let (status, message) = match &result {
        Some(Ok(_)) => ("200 OK", "You're signed in. You can close this tab."),
        Some(Err(_)) => (
            "200 OK",
            "Sign-in didn't finish. Go back to GMinder to retry.",
        ),
        None => ("404 Not Found", "Nothing here."),
    };
    let body = format!(
        "<!doctype html><meta charset=utf-8><meta name=color-scheme content=\"light dark\">\
         <title>GMinder</title><h1>GMinder</h1><p>{message}</p>"
    );
    let _ = write!(
        stream,
        "HTTP/1.1 {status}\r\nContent-Type: text/html; charset=utf-8\r\n\
         Content-Length: {}\r\nContent-Security-Policy: default-src 'none'\r\n\
         Referrer-Policy: no-referrer\r\nCache-Control: no-store\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
    result
}

/// Reads the code from a request line. `None` means this wasn't Google's answer to us.
fn parse_redirect(line: &str, state: &str) -> Option<Result<String>> {
    let target = line.strip_prefix("GET ")?.split(' ').next()?;
    let url = Url::parse("http://127.0.0.1").ok()?.join(target).ok()?;
    let find = |key: &str| {
        url.query_pairs()
            .find(|(k, _)| k == key)
            .map(|(_, v)| v.into_owned())
    };
    if url.path() != "/" || find("state")? != state {
        return None;
    }
    Some(match (find("code"), find("error")) {
        (Some(code), None) => Ok(code),
        (_, Some(e)) if e == "access_denied" => {
            Err(Error::other("Access was declined in the browser."))
        }
        _ => Err(Error::other("Google reported a sign-in problem.")),
    })
}

fn token_response(response: Response) -> Result<TokenResponse> {
    if response.status().is_success() {
        return Ok(response.json()?);
    }
    #[derive(Deserialize, Default)]
    struct Problem {
        #[serde(default)]
        error: String,
    }
    let status = response.status();
    let problem: Problem = response.json().unwrap_or_default();
    Err(match problem.error.as_str() {
        "invalid_grant" => Error::SignIn,
        "invalid_client" | "unauthorized_client" => {
            Error::other("Google doesn't recognize the OAuth client. Import it again.")
        }
        _ => Error::other(format!("Google refused the sign-in ({status})")),
    })
}

/// Tells Google to forget the sign-in. Best effort: the local copy goes either way.
pub fn revoke(refresh_token: &str) {
    let _ = http()
        .post(REVOKE_URL)
        .form(&[("token", refresh_token)])
        .send();
}

// ---------------------------------------------------------------------------------------------
// API
// ---------------------------------------------------------------------------------------------

/// One signed-in conversation with the API. The access token only ever lives in memory.
pub struct Session {
    client: Client,
    refresh_token: String,
    access: Option<(String, Timestamp)>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Page<T> {
    #[serde(default = "Vec::new")]
    items: Vec<T>,
    next_page_token: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ApiCalendar {
    id: String,
    #[serde(default)]
    summary: String,
    summary_override: Option<String>,
    background_color: Option<String>,
    #[serde(default)]
    selected: bool,
    #[serde(default)]
    access_role: String,
    #[serde(default)]
    default_reminders: Vec<ApiReminder>,
}

#[derive(Deserialize)]
struct ApiReminder {
    method: String,
    minutes: i64,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ApiEvent {
    id: String,
    #[serde(default)]
    status: String,
    #[serde(default)]
    summary: String,
    #[serde(default)]
    location: String,
    html_link: Option<String>,
    hangout_link: Option<String>,
    conference_data: Option<ApiConference>,
    start: Option<ApiTime>,
    end: Option<ApiTime>,
    reminders: Option<ApiReminders>,
    #[serde(default)]
    event_type: String,
    #[serde(default)]
    attendees: Vec<ApiAttendee>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ApiAttendee {
    /// This is the person whose calendar it is.
    #[serde(default, rename = "self")]
    is_self: bool,
    #[serde(default)]
    response_status: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ApiConference {
    #[serde(default)]
    entry_points: Vec<ApiEntryPoint>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ApiEntryPoint {
    #[serde(default)]
    entry_point_type: String,
    uri: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ApiTime {
    date: Option<Date>,
    date_time: Option<Timestamp>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ApiReminders {
    #[serde(default)]
    use_default: bool,
    #[serde(default)]
    overrides: Vec<ApiReminder>,
}

impl Session {
    pub fn new(client: Client, refresh_token: String) -> Self {
        Self {
            client,
            refresh_token,
            access: None,
        }
    }

    fn access_token(&mut self) -> Result<String> {
        if let Some((token, expires)) = &self.access
            && Timestamp::now() < *expires
        {
            return Ok(token.clone());
        }
        let response = http()
            .post(TOKEN_URL)
            .form(&[
                ("client_id", self.client.id.as_str()),
                ("client_secret", &self.client.secret),
                ("refresh_token", &self.refresh_token),
                ("grant_type", "refresh_token"),
            ])
            .send()?;
        let token = token_response(response)?;
        let expires = Timestamp::now() + SignedDuration::from_secs(token.expires_in - 60);
        self.access = Some((token.access_token.clone(), expires));
        Ok(token.access_token)
    }

    fn call<T: DeserializeOwned>(&mut self, request: RequestBuilder) -> Result<T> {
        let retry = request.try_clone();
        let mut response = request.bearer_auth(self.access_token()?).send()?;
        if response.status() == StatusCode::UNAUTHORIZED
            && let Some(retry) = retry
        {
            // The access token may just have been cut short. If the sign-in itself is gone,
            // fetching a new one says so.
            self.access = None;
            response = retry.bearer_auth(self.access_token()?).send()?;
        }
        match response.status() {
            status if status.is_success() => Ok(response.json()?),
            StatusCode::UNAUTHORIZED => Err(Error::SignIn),
            StatusCode::FORBIDDEN if is_rate_limit(&response.text().unwrap_or_default()) => {
                Err(Error::other("Google asked us to slow down"))
            }
            StatusCode::FORBIDDEN => Err(Error::other(
                "Google refused access. Is the Calendar API enabled, and may you edit this calendar?",
            )),
            StatusCode::NOT_FOUND => Err(Error::other("Google can't find that calendar")),
            StatusCode::TOO_MANY_REQUESTS => Err(Error::other("Google asked us to slow down")),
            status => Err(Error::other(format!("Google answered with {status}"))),
        }
    }

    fn pages<T: DeserializeOwned>(&mut self, url: Url, query: &[(&str, &str)]) -> Result<Vec<T>> {
        let mut items = Vec::new();
        let mut token: Option<String> = None;
        loop {
            let mut request = http().get(url.clone()).query(query);
            if let Some(token) = &token {
                request = request.query(&[("pageToken", token)]);
            }
            let page: Page<T> = self.call(request)?;
            items.extend(page.items);
            match page.next_page_token {
                Some(next) if token.as_ref() != Some(&next) => token = Some(next),
                _ => return Ok(items),
            }
        }
    }

    pub fn calendars(&mut self) -> Result<Vec<Calendar>> {
        let url = Url::parse(&format!("{API_URL}/users/me/calendarList")).expect("constant URL");
        let fetched: Vec<ApiCalendar> = self.pages(url, &[("maxResults", "250")])?;
        Ok(fetched.into_iter().map(convert_calendar).collect())
    }

    pub fn events(&mut self, calendar: &Calendar, window: Window) -> Result<Vec<Event>> {
        let fetched: Vec<ApiEvent> = self.pages(
            events_url(&calendar.id, None),
            &[
                ("singleEvents", "true"),
                ("maxResults", "2500"),
                // Only the calendar's owner; nobody else's answer matters here.
                ("maxAttendees", "1"),
                ("timeMin", &window.from.to_string()),
                ("timeMax", &window.to.to_string()),
                (
                    "fields",
                    "nextPageToken,items(id,status,summary,location,htmlLink,hangoutLink,\
                     conferenceData/entryPoints(entryPointType,uri),start,end,reminders,\
                     eventType,attendees(self,responseStatus))",
                ),
            ],
        )?;
        Ok(fetched
            .into_iter()
            .filter_map(|e| convert_event(e, calendar))
            .collect())
    }

    pub fn quick_add(&mut self, calendar_id: &str, text: &str) -> Result<()> {
        let request = http()
            .post(events_url(calendar_id, Some("quickAdd")))
            .query(&[("text", text)])
            // Google insists on a length, even for an empty body.
            .header("Content-Length", "0");
        self.call::<serde::de::IgnoredAny>(request).map(|_| ())
    }
}

/// Google reports its rate limits as "forbidden", like missing permissions.
fn is_rate_limit(body: &str) -> bool {
    serde_json::from_str::<serde_json::Value>(body).is_ok_and(|v| {
        matches!(
            v["error"]["errors"][0]["reason"].as_str(),
            Some("rateLimitExceeded" | "userRateLimitExceeded" | "quotaExceeded")
        )
    })
}

fn events_url(calendar_id: &str, action: Option<&str>) -> Url {
    let mut url = Url::parse(API_URL).expect("constant URL");
    // `push` escapes the ID, so it can't reach another part of the API.
    url.path_segments_mut()
        .expect("https URLs have paths")
        .push("calendars")
        .push(calendar_id)
        .push("events")
        .extend(action);
    url
}

fn popups(reminders: Vec<ApiReminder>) -> Vec<i64> {
    let mut minutes: Vec<i64> = reminders
        .into_iter()
        .filter(|r| r.method == "popup")
        // Google's own limit is four weeks.
        .map(|r| r.minutes.clamp(0, 60 * 24 * 28))
        .collect();
    minutes.sort_unstable();
    minutes.dedup();
    minutes
}

fn convert_calendar(c: ApiCalendar) -> Calendar {
    Calendar {
        name: c.summary_override.unwrap_or(c.summary),
        color: c
            .background_color
            .filter(|color| crate::store::is_color(color))
            .unwrap_or_else(|| "#4285f4".into()),
        enabled: c.selected,
        writable: matches!(
            c.access_role.as_str(),
            "owner" | "writer" | "writerWithoutPrivateAccess"
        ),
        default_reminders: popups(c.default_reminders),
        id: c.id,
        ..Default::default()
    }
}

fn convert_event(e: ApiEvent, calendar: &Calendar) -> Option<Event> {
    if e.status == "cancelled" {
        return None;
    }
    let time = |t: ApiTime| match (t.date_time, t.date) {
        (Some(at), _) => Some(EventTime::At(at)),
        (None, Some(date)) => Some(EventTime::Date(date)),
        (None, None) => None,
    };
    let own_reminders = e
        .reminders
        .as_ref()
        .is_some_and(|r| !r.use_default && r.overrides.iter().any(|o| o.method == "popup"));
    let reminders = match e.reminders {
        Some(r) if r.use_default => calendar.default_reminders.clone(),
        Some(r) => popups(r.overrides),
        None => Vec::new(),
    };
    let video = e
        .conference_data
        .into_iter()
        .flat_map(|c| c.entry_points)
        .filter(|p| p.entry_point_type == "video")
        .find_map(|p| p.uri);
    Some(Event {
        id: e.id,
        calendar_id: calendar.id.clone(),
        title: e.summary.trim().to_owned(),
        location: e.location.trim().to_owned(),
        start: time(e.start?)?,
        end: time(e.end?)?,
        url: e.html_link.filter(|u| is_google_link(u)),
        join_url: video.or(e.hangout_link).filter(|u| is_web_link(u)),
        reminders: reminders
            .into_iter()
            .map(|minutes| Reminder {
                minutes,
                fired: false,
            })
            .collect(),
        own_reminders,
        declined: e
            .attendees
            .iter()
            .any(|a| a.is_self && a.response_status == "declined"),
        working_location: e.event_type == "workingLocation",
        quiet: false,
        status: Status::Future,
        known_ahead: false,
        missed: false,
    })
}

/// Opening a link hands it to Windows, which would just as happily start a program or reach
/// for a file share. Only ordinary secure web pages get through.
///
/// Returns the link as parsed, which has quotes and spaces escaped. The original text could
/// otherwise smuggle extra arguments onto the browser's command line.
pub fn web_link(link: &str) -> Option<String> {
    let url = Url::parse(link).ok()?;
    let safe = url.scheme() == "https"
        && url.host_str().is_some()
        && url.username().is_empty()
        && url.password().is_none();
    safe.then(|| url.into())
}

pub fn is_web_link(link: &str) -> bool {
    web_link(link).is_some()
}

pub fn is_google_link(link: &str) -> bool {
    is_web_link(link)
        && Url::parse(link).is_ok_and(|u| {
            u.host_str()
                .is_some_and(|h| h == "google.com" || h.ends_with(".google.com"))
        })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;

    #[test]
    fn pkce_matches_the_rfc_example() {
        assert_eq!(
            challenge("dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk"),
            "E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM"
        );
        assert_eq!(random_token().unwrap().len(), 43);
    }

    #[test]
    fn redirect_needs_the_right_state() {
        let ok = parse_redirect("GET /?state=s1&code=4%2Fabc HTTP/1.1\r", "s1");
        assert_eq!(ok.unwrap().unwrap(), "4/abc");
        assert!(parse_redirect("GET /?state=bad&code=x HTTP/1.1", "s1").is_none());
        assert!(parse_redirect("GET /?code=x HTTP/1.1", "s1").is_none());
        assert!(parse_redirect("GET /favicon.ico HTTP/1.1", "s1").is_none());
        assert!(parse_redirect("POST /?state=s1&code=x HTTP/1.1", "s1").is_none());
        let denied = parse_redirect("GET /?state=s1&error=access_denied HTTP/1.1", "s1");
        assert!(matches!(denied, Some(Err(Error::Other(_)))));
    }

    #[test]
    fn listener_skips_strangers_then_takes_the_answer() {
        let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let port = listener.local_addr().unwrap().port();
        let get = move |target: &str| {
            let mut s = TcpStream::connect(("127.0.0.1", port)).unwrap();
            write!(s, "GET {target} HTTP/1.1\r\n\r\n").unwrap();
            let mut reply = String::new();
            let _ = s.read_to_string(&mut reply);
            reply
        };
        let browser = std::thread::spawn(move || {
            assert!(get("/?state=wrong&code=evil").starts_with("HTTP/1.1 404"));
            assert!(get("/?state=right&code=good").starts_with("HTTP/1.1 200"));
        });
        let cancelled = AtomicBool::new(false);
        let code = wait_for_code(&listener, "right", &cancelled, StdDuration::from_secs(10));
        assert_eq!(code.unwrap(), "good");
        browser.join().unwrap();
    }

    #[test]
    fn sign_in_can_be_cancelled() {
        let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let cancelled = Arc::new(AtomicBool::new(true));
        let result = wait_for_code(&listener, "s", &cancelled, StdDuration::from_secs(10));
        assert!(matches!(result, Err(Error::Other(m)) if m.contains("cancelled")));
    }

    #[test]
    fn links_are_checked() {
        assert!(is_google_link(
            "https://www.google.com/calendar/event?eid=x"
        ));
        assert!(is_web_link("https://zoom.us/j/123"));
        for bad in [
            "http://www.google.com/",
            "https://google.com.evil.example/",
            "https://evilgoogle.com/",
            "https://google.com@evil.example/",
            "file:///C:/Windows/System32/calc.exe",
            "ms-settings:",
            r"\\evil\share",
            "C:\\Windows\\System32\\calc.exe",
            "javascript:alert(1)",
        ] {
            assert!(!is_google_link(bad), "{bad}");
        }
        assert!(!is_web_link("file://evil/share/a.exe"));
        let link = web_link(" https://zoom.us/j/1\" --evil?a=\"b#\"c ").unwrap();
        assert!(!link.contains(['"', ' ']), "{link}");
    }

    #[test]
    fn rate_limits_are_told_from_missing_permission() {
        let body = |r| format!(r#"{{"error":{{"code":403,"errors":[{{"reason":"{r}"}}]}}}}"#);
        assert!(is_rate_limit(&body("userRateLimitExceeded")));
        assert!(!is_rate_limit(&body("forbiddenForNonOrganizer")));
        assert!(!is_rate_limit("not json"));
    }

    #[test]
    fn calendar_ids_are_escaped() {
        assert_eq!(
            events_url("en.usa#holiday@group.v.calendar.google.com", None).as_str(),
            "https://www.googleapis.com/calendar/v3/calendars/\
             en.usa%23holiday@group.v.calendar.google.com/events"
        );
        assert!(
            events_url("a/../../b?x", Some("quickAdd"))
                .as_str()
                .ends_with("/calendars/a%2F..%2F..%2Fb%3Fx/events/quickAdd")
        );
    }

    #[test]
    fn client_files() {
        let good = r#"{"installed":{"client_id":"1.apps.googleusercontent.com",
            "client_secret":"s","token_uri":"https://evil.example/"}}"#;
        assert_eq!(parse_client(good).unwrap().secret, "s");
        assert!(
            parse_client(r#"{"web":{"client_id":"1.apps.googleusercontent.com"}}"#)
                .err()
                .unwrap()
                .contains("Desktop app")
        );
        assert!(parse_client("{}").is_err());
        assert!(parse_client(r#"{"installed":{"client_id":"nope"}}"#).is_err());
    }

    #[test]
    fn events_are_converted() {
        let calendar = Calendar {
            id: "cal".into(),
            default_reminders: vec![10],
            ..Default::default()
        };
        let page: Page<ApiEvent> = serde_json::from_str(
            r#"{"items":[
              {"id":"1","summary":" Standup ","htmlLink":"https://www.google.com/calendar/event?eid=1",
               "start":{"dateTime":"2026-06-10T10:00:00-04:00","timeZone":"America/New_York"},
               "end":{"dateTime":"2026-06-10T10:15:00-04:00"},
               "reminders":{"useDefault":true},"eventType":"default",
               "attendees":[{"self":true,"responseStatus":"declined"}],
               "conferenceData":{"entryPoints":[{"entryPointType":"phone","uri":"tel:+1"},
                 {"entryPointType":"video","uri":"https://meet.google.com/abc"}]}},
              {"id":"2","start":{"date":"2026-06-11"},"end":{"date":"2026-06-12"},
               "htmlLink":"file:///evil","eventType":"workingLocation",
               "attendees":[{"responseStatus":"declined"}],
               "reminders":{"useDefault":false,"overrides":[{"method":"email","minutes":5},
                 {"method":"popup","minutes":30}]}},
              {"id":"3","status":"cancelled"}]}"#,
        )
        .unwrap();
        let events: Vec<_> = page
            .items
            .into_iter()
            .filter_map(|e| convert_event(e, &calendar))
            .collect();
        assert_eq!(events.len(), 2);
        assert_eq!(events[0].title, "Standup");
        assert_eq!(events[0].reminders[0].minutes, 10);
        assert_eq!(
            events[0].join_url.as_deref(),
            Some("https://meet.google.com/abc")
        );
        assert!(events[0].declined && !events[0].working_location);
        assert!(!events[0].own_reminders && events[1].own_reminders);
        assert!(!events[1].declined && events[1].working_location);
        assert!(events[1].start.is_date());
        assert_eq!(events[1].url, None);
        assert_eq!(events[1].reminders.len(), 1);
        assert_eq!(events[1].reminders[0].minutes, 30);
    }
}
