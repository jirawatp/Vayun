//! The one rule for a proxy between this PC and a hosted service. Every place that opens a connection to another
//! computer asks here, the planner, the voices, the setup check, the decision model and the speech download alike.
//!
//! * What Python took: HTTPS_PROXY, else ALL_PROXY, of this app's environment, and NO_PROXY for the hosts that go
//!   direct. If the environment names no proxy at all, the address and the exceptions a person set in Windows. A setup
//!   script (PAC) is not run: Python did not either, and the setup check says so.
//! * A proxy only ever gets a host name, a port and its own login, and then passes TLS between this PC and the
//!   provider (CONNECT). It cannot read a request, a picture or a key. So plain `http://` never goes to one.
//! * This PC itself is never reached through a proxy, whatever the settings say.
//! * A proxy that is set and cannot be used ends the connection. Going around it is not ours to decide.
//! * Its login is a secret: nothing here has a Debug or an error that shows it, and the password is hidden in all text.
use reqwest::{ClientBuilder, Url};
use std::net::{IpAddr, SocketAddr};

#[cfg(test)]
pub(crate) mod tests;
#[cfg(all(windows, feature = "native-runtime"))]
mod windows;

/// No real address of a proxy is longer.
const LONGEST: usize = 2048;

pub(crate) const NOT_THROUGH: &str =
    "Could not connect through your proxy. Check that it works, and its address in HTTPS_PROXY or in Windows proxy settings.";
pub(crate) const UNUSABLE: &str = "Vayun cannot use the proxy that is set, and does not go around it. Set HTTPS_PROXY or Windows proxy settings to an address such as http://proxy.example:8080.";
pub(crate) const NO_TLS_TO_IT: &str = "Realtime connections cannot use a proxy with an https:// address. Set HTTPS_PROXY to its http:// address, or use another model or voice.";

/// How a host is reached.
pub(crate) enum Way {
    Direct,
    Through(Proxy),
    /// A proxy is set that this app cannot use.
    Blocked,
}

/// Where an address came from, in words for a person.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Origin {
    Variable(&'static str),
    Windows,
}

impl Origin {
    pub(crate) fn name(self) -> &'static str {
        match self {
            Self::Variable(name) => name,
            Self::Windows => "Windows proxy settings",
        }
    }
}

/// The name and password a proxy asks for.
pub(crate) struct Login {
    pub(crate) user: String,
    pub(crate) password: String,
}

/// A proxy that can be used. It has no Debug, because of its login.
pub(crate) struct Proxy {
    /// The way to the proxy itself is TLS. WinHTTP cannot do that.
    tls: bool,
    /// An IPv6 address keeps its brackets.
    host: String,
    port: u16,
    pub(crate) login: Option<Login>,
}

impl Proxy {
    /// A listener of this process.
    #[cfg(all(windows, feature = "native-runtime"))]
    pub(crate) fn here(port: u16) -> Self {
        Self {
            tls: false,
            host: "127.0.0.1".into(),
            port,
            login: None,
        }
    }

    /// Its name and port. Never its login.
    pub(crate) fn place(&self) -> String {
        format!("{}:{}", self.host, self.port)
    }

    pub(crate) fn tls(&self) -> bool {
        self.tls
    }

    /// The address with the login in it, as reqwest wants it.
    fn url(&self) -> Option<Url> {
        let scheme = if self.tls { "https" } else { "http" };
        let mut url = Url::parse(&format!("{scheme}://{}", self.place())).ok()?;
        if let Some(login) = &self.login {
            url.set_username(&login.user).ok()?;
            url.set_password(Some(&login.password)).ok()?;
        }
        Some(url)
    }
}

/// What Windows itself says.
#[derive(Clone, Default)]
pub(crate) struct Manual {
    pub(crate) server: Option<String>,
    pub(crate) except: Option<String>,
    /// A setup script is set as well, or instead.
    pub(crate) script: bool,
}

/// Everything the rule looks at. It has no Debug: an address can hold a login.
#[derive(Clone, Default)]
pub(crate) struct Settings {
    https: Option<String>,
    all: Option<String>,
    /// HTTP_PROXY alone names no proxy for TLS, but it does say that the environment decides.
    http: bool,
    except: Option<String>,
    windows: Manual,
    /// What this PC is called.
    own: Option<String>,
}

impl Settings {
    pub(crate) fn read(var: impl Fn(&str) -> Option<String>, windows: impl FnOnce() -> Manual) -> Self {
        // As urllib: the lower-case spelling wins, also when it is empty. Windows does not tell the two apart.
        let set = |name: &str| {
            var(&name.to_ascii_lowercase())
                .or_else(|| var(name))
                .map(|value| value.trim().to_owned())
                .filter(|value| !value.is_empty())
        };
        let mut found = Self {
            https: set("HTTPS_PROXY"),
            all: set("ALL_PROXY"),
            http: set("HTTP_PROXY").is_some(),
            except: set("NO_PROXY"),
            windows: Manual::default(),
            own: var("COMPUTERNAME").map(|name| name.trim().to_ascii_lowercase()),
        };
        if !found.environment() {
            found.windows = windows();
        }
        found
    }

    #[cfg(not(test))]
    fn now() -> Self {
        let var = |name: &str| Some(std::env::var_os(name)?.to_string_lossy().into_owned());
        #[cfg(all(windows, feature = "native-runtime"))]
        return Self::read(var, windows::manual);
        #[cfg(not(all(windows, feature = "native-runtime")))]
        return Self::read(var, Manual::default);
    }

    /// A test sees no proxy of the computer it runs on, only the one it made up on its own thread.
    #[cfg(test)]
    fn now() -> Self {
        tests::PRETEND.with_borrow(Clone::clone)
    }

    /// Whether the environment names a proxy of any kind. Then it decides alone, as Python had it.
    fn environment(&self) -> bool {
        self.https.is_some() || self.all.is_some() || self.http
    }

    /// The address for TLS, still as it was typed.
    fn named(&self) -> Option<(Origin, String)> {
        if self.environment() {
            let https = self.https.clone().map(|value| (Origin::Variable("HTTPS_PROXY"), value));
            return https.or_else(|| Some((Origin::Variable("ALL_PROXY"), self.all.clone()?)));
        }
        Some((Origin::Windows, for_tls(self.windows.server.as_deref()?)?))
    }

    fn excepted(&self, from: Origin, host: &str, port: u16) -> bool {
        self.except.as_deref().is_some_and(|list| no_proxy(list, host, port))
            || (from == Origin::Windows
                && self
                    .windows
                    .except
                    .as_deref()
                    .is_some_and(|list| bypassed(list, host, port)))
    }

    /// How to reach `host` with TLS.
    fn way(&self, host: &str, port: u16) -> Way {
        let Some((from, value)) = self.named() else {
            return Way::Direct;
        };
        let host = host
            .trim_start_matches('[')
            .trim_end_matches(']')
            .trim_end_matches('.')
            .to_ascii_lowercase();
        if this_pc(&host, self.own.as_deref()) || self.excepted(from, &host, port) {
            return Way::Direct;
        }
        parse(&value).map_or(Way::Blocked, Way::Through)
    }

    fn way_to(&self, url: &Url) -> Way {
        match (url.scheme(), url.host_str(), url.port_or_known_default()) {
            ("https" | "wss", Some(host), Some(port)) => self.way(host, port),
            // A proxy would read all of it.
            _ => Way::Direct,
        }
    }
}

/// How to reach `host` with TLS, now. A change counts from the next connection.
#[cfg_attr(not(all(windows, feature = "native-runtime")), allow(dead_code))]
pub(crate) fn way(host: &str, port: u16) -> Way {
    Settings::now().way(host, port)
}

/// Why `url` may have been out of reach, if a proxy stands in between. None without one.
pub(crate) fn trouble(url: &Url) -> Option<&'static str> {
    match Settings::now().way_to(url) {
        Way::Direct => None,
        Way::Through(_) => Some(NOT_THROUGH),
        Way::Blocked => Some(UNUSABLE),
    }
}

/// The same for a realtime socket, which cannot speak TLS to a proxy.
#[cfg_attr(not(all(windows, feature = "native-runtime")), allow(dead_code))]
pub(crate) fn socket_trouble(host: &str) -> Option<&'static str> {
    match way(host, 443) {
        Way::Direct => None,
        Way::Through(proxy) if proxy.tls() => Some(NO_TLS_TO_IT),
        Way::Through(_) => Some(NOT_THROUGH),
        Way::Blocked => Some(UNUSABLE),
    }
}

/// What the setup check tells. Its report is often pasted into an issue, so it says where the address is set and not
/// what it is.
#[cfg_attr(not(all(windows, feature = "native-runtime")), allow(dead_code))]
pub(crate) enum Report {
    Through {
        from: &'static str,
        tls: bool,
    },
    Unusable(&'static str),
    /// Windows has only a setup script, which this app does not run.
    Script,
}

#[cfg_attr(not(all(windows, feature = "native-runtime")), allow(dead_code))]
pub(crate) fn report() -> Option<Report> {
    let now = Settings::now();
    // A name that no list can hold but `*`.
    let everything = now.except.as_deref().is_some_and(|list| no_proxy(list, "", 443));
    if everything {
        return None;
    }
    match now.named() {
        Some((from, value)) => Some(match parse(&value) {
            Some(proxy) => Report::Through {
                from: from.name(),
                tls: proxy.tls(),
            },
            None => Report::Unusable(from.name()),
        }),
        None => now.windows.script.then_some(Report::Script),
    }
}

/// Makes a client follow the rule, and nothing that reqwest would find by itself.
pub(crate) fn honour(builder: ClientBuilder) -> ClientBuilder {
    honour_with(builder, Settings::now)
}

pub(crate) fn honour_with(
    builder: ClientBuilder,
    read: impl Fn() -> Settings + Send + Sync + 'static,
) -> ClientBuilder {
    // reqwest asks for each new connection, so a client that lives long follows a change too.
    builder
        .no_proxy()
        .proxy(reqwest::Proxy::custom(move |url| match read().way_to(url) {
            Way::Direct => None,
            Way::Through(proxy) => Some(proxy.url().unwrap_or_else(nowhere)),
            Way::Blocked => Some(nowhere()),
        }))
}

/// Nothing can listen at port 0, so a connection through it fails at once. reqwest would take an error for "direct".
fn nowhere() -> Url {
    Url::parse("http://127.0.0.1:0").expect("a fixed address")
}

fn parse(value: &str) -> Option<Proxy> {
    if value.len() > LONGEST {
        return None;
    }
    let url = if value.contains("://") {
        Url::parse(value)
    } else {
        Url::parse(&format!("http://{value}"))
    }
    .ok()?;
    let tls = match url.scheme() {
        "http" => false,
        "https" => true,
        // SOCKS needs another client. Python's had none either.
        _ => return None,
    };
    // A password with an unescaped `/`, `?` or `#` ends the host early. Then what looks like a host is not one.
    if !matches!(url.path(), "" | "/") || url.query().is_some() || url.fragment().is_some() {
        return None;
    }
    let login = if url.username().is_empty() && url.password().is_none() {
        None
    } else {
        let user = plain(url.username()).filter(|user| !user.contains(':'))?;
        let password = plain(url.password().unwrap_or_default())?;
        crate::mcp_native::scrub::remember(&password);
        Some(Login { user, password })
    };
    Some(Proxy {
        tls,
        host: url.host_str().filter(|host| !host.is_empty())?.to_owned(),
        port: url.port_or_known_default().filter(|port| *port != 0)?,
        login,
    })
}

/// Percent escapes undone. None for one that is no text or could end a header line.
fn plain(text: &str) -> Option<String> {
    let mut bytes = Vec::with_capacity(text.len());
    let mut rest = text.bytes();
    while let Some(byte) = rest.next() {
        let digit = |byte: Option<u8>| (byte? as char).to_digit(16);
        bytes.push(match byte {
            b'%' => (digit(rest.next())? * 16 + digit(rest.next())?) as u8,
            other => other,
        });
    }
    String::from_utf8(bytes)
        .ok()
        .filter(|text| !text.chars().any(char::is_control))
}

/// Windows keeps one address for everything, or one for each kind: `http=a:80;https=b:80;socks=c:1080`.
fn for_tls(server: &str) -> Option<String> {
    let mut entries = server
        .split(|c: char| c == ';' || c.is_whitespace())
        .filter(|entry| !entry.is_empty());
    if !server.contains('=') {
        return entries.next().map(str::to_owned);
    }
    let kinds: Vec<_> = entries.filter_map(|entry| entry.split_once('=')).collect();
    let of = |kind: &str| {
        let mut values = kinds.iter().filter(|(name, _)| name.eq_ignore_ascii_case(kind));
        values.next().map(|(_, value)| *value).filter(|value| !value.is_empty())
    };
    // Windows sends TLS to SOCKS where no address for it is set. It is named as such, so that it is refused.
    of("https").map(str::to_owned).or_else(|| {
        let socks = of("socks")?;
        Some(format!("socks://{}", socks.rsplit("://").next().unwrap_or(socks)))
    })
}

/// `name`, `name:443`, `[::1]` or `[::1]:443`. None if the port is no number.
fn with_port(entry: &str) -> Option<(&str, Option<u16>)> {
    if let Some((address, rest)) = entry.strip_prefix('[').and_then(|entry| entry.split_once(']')) {
        return match rest.strip_prefix(':') {
            Some(port) => Some((address, Some(port.parse().ok()?))),
            None => rest.is_empty().then_some((address, None)),
        };
    }
    match entry.split_once(':') {
        Some((name, port)) if !port.contains(':') => Some((name, Some(port.parse().ok()?))),
        _ => Some((entry, None)),
    }
}

/// NO_PROXY: `*` for all, or names with everything below them, and single addresses. A port narrows an entry.
fn no_proxy(list: &str, host: &str, port: u16) -> bool {
    list.split(',').map(str::trim).any(|entry| {
        if entry == "*" {
            return true;
        }
        let entry = entry.rsplit("://").next().unwrap_or(entry);
        let Some((name, only)) = with_port(entry) else {
            return false;
        };
        let name = name.strip_prefix('*').unwrap_or(name);
        let name = name.trim_matches('.').to_ascii_lowercase();
        if name.is_empty() || host.is_empty() || only.is_some_and(|only| only != port) {
            return false;
        }
        match (name.parse::<IpAddr>(), host.parse::<IpAddr>()) {
            (Ok(name), Ok(host)) => name.to_canonical() == host.to_canonical(),
            (Err(_), Err(_)) => {
                host == name || host.strip_suffix(name.as_str()).is_some_and(|rest| rest.ends_with('.'))
            }
            _ => false,
        }
    })
}

/// The exceptions of Windows: patterns with `*`, and `<local>` for a name without a dot.
fn bypassed(list: &str, host: &str, port: u16) -> bool {
    list.split(|c: char| c == ';' || c.is_whitespace())
        .filter(|entry| !entry.is_empty())
        .any(|entry| {
            if entry.eq_ignore_ascii_case("<local>") {
                return !host.contains(['.', ':']);
            }
            let entry = match entry.split_once("://") {
                Some((scheme, rest)) if scheme.eq_ignore_ascii_case("https") => rest,
                Some(_) => return false,
                None => entry,
            };
            with_port(entry).is_some_and(|(pattern, only)| {
                only.is_none_or(|only| only == port) && matches(&pattern.to_ascii_lowercase(), host)
            })
        })
}

/// `*` stands for any run of characters. It takes no more steps than both lengths multiplied.
fn matches(pattern: &str, text: &str) -> bool {
    let (pattern, text) = (pattern.as_bytes(), text.as_bytes());
    let (mut p, mut t, mut star) = (0, 0, None);
    while t < text.len() {
        if pattern.get(p) == Some(&b'*') {
            star = Some((p, t));
            p += 1;
        } else if pattern.get(p) == Some(&text[t]) {
            (p, t) = (p + 1, t + 1);
        } else if let Some((at, from)) = star {
            star = Some((at, from + 1));
            (p, t) = (at + 1, from + 1);
        } else {
            return false;
        }
    }
    pattern[p..].iter().all(|byte| *byte == b'*')
}

/// Whether `host` is this very PC: loopback, its name, or an address of one of its own network cards.
fn this_pc(host: &str, own: Option<&str>) -> bool {
    if let Ok(address) = host.parse::<IpAddr>() {
        let address = address.to_canonical();
        return address.is_loopback() || address.is_unspecified() || ours(address);
    }
    host == "localhost"
        || host.ends_with(".localhost")
        || own.is_some_and(|own| !own.is_empty() && (host == own || host.strip_suffix(".local") == Some(own)))
}

/// Only an address of this PC can be taken for a socket. Nothing is sent, and nothing listens.
fn ours(address: IpAddr) -> bool {
    let place = SocketAddr::new(address, 0);
    socket2::Socket::new(socket2::Domain::for_address(place), socket2::Type::STREAM, None)
        .and_then(|socket| socket.bind(&place.into()))
        .is_ok()
}
