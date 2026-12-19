use std::collections::{HashMap, HashSet};
use std::time::Duration;

use base64::Engine;
use futures::{SinkExt, StreamExt};
use irc_proto::{Message, Source, caps, isupport::ISupport};
use tokio::sync::mpsc;
use tokio::time::{Instant, MissedTickBehavior};
use tokio_util::codec::Framed;

use crate::codec::IrcCodec;
use crate::transport::{self, Io};
use crate::{Config, Error, Event};

/// Send a PING after this long without hearing from the server.
const PING_AFTER: Duration = Duration::from_secs(90);
/// Give up after this long without hearing from the server.
const TIMEOUT_AFTER: Duration = Duration::from_secs(180);
/// How long to wait for the server to close the connection after QUIT.
const QUIT_GRACE: Duration = Duration::from_secs(5);
/// SASL `AUTHENTICATE` payloads are split into chunks of this size.
const SASL_CHUNK: usize = 400;

enum Command {
    Send(Message),
    Quit(Option<String>),
}

/// A handle to a running connection. Cheap to clone.
///
/// The connection keeps running while any handle exists. When the last one
/// is dropped it sends QUIT and closes.
#[derive(Clone, Debug)]
pub struct Client {
    tx: mpsc::UnboundedSender<Command>,
}

impl std::fmt::Debug for Command {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Command::Send(m) => write!(f, "Send({m})"),
            Command::Quit(r) => write!(f, "Quit({r:?})"),
        }
    }
}

impl Client {
    /// Connects and starts registering. Events arrive on the returned receiver;
    /// the last one is always [`Event::Disconnected`].
    pub async fn connect(config: Config) -> Result<(Self, mpsc::UnboundedReceiver<Event>), Error> {
        let io = transport::open(&config).await?;
        Ok(Self::from_stream(io, config))
    }

    /// Runs a session over an already-open stream. Used by [`Client::connect`]
    /// and by tests (with an in-memory stream).
    pub fn from_stream<S: Io>(stream: S, config: Config) -> (Self, mpsc::UnboundedReceiver<Event>) {
        let (cmd_tx, cmd_rx) = mpsc::unbounded_channel();
        let (ev_tx, ev_rx) = mpsc::unbounded_channel();
        tokio::spawn(async move {
            let mut session = Session::new(config, ev_tx.clone());
            let result = session
                .run(Framed::new(stream, IrcCodec::default()), cmd_rx)
                .await;
            let error = match result {
                Ok(()) => None,
                Err(e) => Some(match session.server_error.take() {
                    Some(reason) => format!("{e} ({reason})"),
                    None => e.to_string(),
                }),
            };
            let _ = ev_tx.send(Event::Disconnected { error });
        });
        (Self { tx: cmd_tx }, ev_rx)
    }

    /// Sends a raw message.
    pub fn send(&self, msg: Message) -> Result<(), Error> {
        self.tx.send(Command::Send(msg)).map_err(|_| Error::Closed)
    }

    pub fn privmsg(&self, target: &str, text: &str) -> Result<(), Error> {
        self.send(Message::new("PRIVMSG", [target, text]))
    }

    pub fn notice(&self, target: &str, text: &str) -> Result<(), Error> {
        self.send(Message::new("NOTICE", [target, text]))
    }

    pub fn join(&self, channel: &str) -> Result<(), Error> {
        self.send(Message::new("JOIN", [channel]))
    }

    pub fn part(&self, channel: &str, reason: Option<&str>) -> Result<(), Error> {
        let mut params = vec![channel];
        params.extend(reason);
        self.send(Message::new("PART", params))
    }

    /// Sends QUIT and closes the connection.
    pub fn quit(&self, reason: Option<&str>) -> Result<(), Error> {
        self.tx
            .send(Command::Quit(reason.map(str::to_owned)))
            .map_err(|_| Error::Closed)
    }

    pub fn is_closed(&self) -> bool {
        self.tx.is_closed()
    }
}

#[derive(Debug, PartialEq, Eq)]
enum SaslState {
    Idle,
    InProgress,
    Done,
}

struct Session {
    config: Config,
    events: mpsc::UnboundedSender<Event>,
    nick: String,
    available: HashMap<String, Option<String>>,
    enabled: HashSet<String>,
    /// True until we send `CAP END` (or the server registers us without CAP).
    negotiating: bool,
    sasl: SaslState,
    account: Option<String>,
    registered: bool,
    isupport: ISupport,
    network_name_sent: bool,
    /// Text of the last `ERROR` from the server, shown on disconnect.
    server_error: Option<String>,
    /// Set when an STS policy tells us to reconnect with TLS.
    sts_upgrade: Option<u16>,
}

impl Session {
    fn new(config: Config, events: mpsc::UnboundedSender<Event>) -> Self {
        Self {
            nick: config.nick.clone(),
            config,
            events,
            available: HashMap::new(),
            enabled: HashSet::new(),
            negotiating: true,
            sasl: SaslState::Idle,
            account: None,
            registered: false,
            isupport: ISupport::default(),
            network_name_sent: false,
            server_error: None,
            sts_upgrade: None,
        }
    }

    fn emit(&self, event: Event) {
        let _ = self.events.send(event);
    }

    async fn run<S: Io>(
        &mut self,
        mut framed: Framed<S, IrcCodec>,
        mut commands: mpsc::UnboundedReceiver<Command>,
    ) -> Result<(), Error> {
        for msg in self.registration_messages() {
            framed.send(msg).await?;
        }

        let mut ticker = tokio::time::interval(Duration::from_secs(15));
        ticker.set_missed_tick_behavior(MissedTickBehavior::Delay);
        let mut last_heard = Instant::now();
        let mut ping_sent = false;
        let mut quit_at: Option<Instant> = None;
        let mut out = Vec::new();

        loop {
            tokio::select! {
                frame = framed.next() => match frame {
                    Some(Ok(msg)) => {
                        last_heard = Instant::now();
                        ping_sent = false;
                        self.handle(msg, &mut out);
                        for m in out.drain(..) {
                            framed.send(m).await?;
                        }
                        if let Some(port) = self.sts_upgrade {
                            // Per the spec: stop registering and reconnect securely.
                            self.emit(Event::StsUpgrade { port });
                            return Ok(());
                        }
                    }
                    Some(Err(e)) => return Err(e.into()),
                    None if quit_at.is_some() => return Ok(()),
                    None => {
                        return Err(Error::Io(std::io::Error::new(
                            std::io::ErrorKind::UnexpectedEof,
                            "server closed the connection",
                        )));
                    }
                },
                cmd = commands.recv(), if quit_at.is_none() => {
                    match cmd {
                        Some(Command::Send(msg)) => {
                            self.echo_if_needed(&msg);
                            framed.send(msg).await?;
                        }
                        Some(Command::Quit(reason)) => {
                            framed.send(Message::new("QUIT", reason)).await?;
                            quit_at = Some(Instant::now());
                        }
                        None => {
                            // Every handle was dropped.
                            framed.send(Message::new("QUIT", None::<String>)).await?;
                            quit_at = Some(Instant::now());
                        }
                    }
                }
                // Don't wait forever for the server to close after QUIT.
                _ = tokio::time::sleep_until(quit_at.unwrap_or_else(Instant::now) + QUIT_GRACE), if quit_at.is_some() => {
                    return Ok(());
                }
                _ = ticker.tick() => {
                    let idle = last_heard.elapsed();
                    if idle > TIMEOUT_AFTER {
                        return Err(Error::Io(std::io::Error::new(
                            std::io::ErrorKind::TimedOut,
                            "ping timeout",
                        )));
                    }
                    if idle > PING_AFTER && !ping_sent {
                        framed.send(Message::new("PING", ["keepalive"])).await?;
                        ping_sent = true;
                    }
                }
            }
        }
    }

    fn registration_messages(&self) -> Vec<Message> {
        let mut msgs = vec![Message::new("CAP", ["LS", "302"])];
        if let Some(pass) = &self.config.server_password {
            msgs.push(Message::new("PASS", [pass.0.as_str()]));
        }
        msgs.push(Message::new("NICK", [self.nick.as_str()]));
        msgs.push(Message::new(
            "USER",
            [self.config.username(), "0", "*", self.config.realname()],
        ));
        msgs
    }

    /// Handles one inbound message, pushing any replies onto `out`.
    fn handle(&mut self, msg: Message, out: &mut Vec<Message>) {
        match msg.command.as_str() {
            "PING" => {
                out.push(Message::new("PONG", msg.params));
                return;
            }
            "PONG" => return,
            "AUTHENTICATE" => {
                if msg.param(0) == Some("+") && self.sasl == SaslState::InProgress {
                    self.send_sasl_plain(out);
                }
                return;
            }
            "CAP" => self.on_cap(&msg, out),
            // RPL_LOGGEDIN: <nick> <nick!user@host> <account> :text
            "900" => self.account = msg.param(2).map(str::to_owned),
            // RPL_SASLSUCCESS
            "903" if self.sasl == SaslState::InProgress => {
                self.sasl = SaslState::Done;
                self.emit(Event::SaslSucceeded {
                    account: self.account.clone(),
                });
                self.end_cap(out);
            }
            // ERR_NICKLOCKED, ERR_SASLFAIL, ERR_SASLTOOLONG, ERR_SASLABORTED
            "902" | "904" | "905" | "906" if self.sasl == SaslState::InProgress => {
                self.sasl = SaslState::Done;
                self.emit(Event::SaslFailed {
                    reason: msg.trailing().unwrap_or("SASL failed").to_owned(),
                });
                self.end_cap(out);
            }
            "001" => {
                self.registered = true;
                self.negotiating = false;
                if let Some(nick) = msg.param(0) {
                    self.nick = nick.to_owned();
                }
                self.emit(Event::Registered {
                    nick: self.nick.clone(),
                });
                if !self.config.channels.is_empty() {
                    out.push(Message::new("JOIN", [self.config.channels.join(",")]));
                }
            }
            "005" => {
                self.isupport.apply(&msg);
                if !self.network_name_sent
                    && let Some(name) = self.isupport.network()
                {
                    self.network_name_sent = true;
                    self.emit(Event::NetworkName(name.to_owned()));
                }
            }
            // ERR_NICKNAMEINUSE before we're registered: try another nick.
            "433" if !self.registered => {
                self.nick.push('_');
                out.push(Message::new("NICK", [self.nick.as_str()]));
            }
            "NICK" => {
                if let (Some(old), Some(new)) = (msg.nick(), msg.param(0))
                    && old.eq_ignore_ascii_case(&self.nick)
                {
                    let old = std::mem::replace(&mut self.nick, new.to_owned());
                    self.emit(Event::NickChanged {
                        old,
                        new: new.to_owned(),
                    });
                }
            }
            "ERROR" => self.server_error = msg.trailing().map(str::to_owned),
            _ => {}
        }
        self.emit(Event::Message(msg));
    }

    fn on_cap(&mut self, msg: &Message, out: &mut Vec<Message>) {
        // CAP <target> <subcommand> [*] :<list>
        let sub = msg.param(1).unwrap_or("").to_ascii_uppercase();
        let list = msg.trailing().unwrap_or("");
        match sub.as_str() {
            "LS" => {
                let more = msg.param(2) == Some("*") && msg.params.len() > 3;
                for cap in caps::parse_list(list) {
                    self.available.insert(cap.name, cap.value);
                }
                if !more
                    && !self.config.tls
                    && let Some(port) = self
                        .available
                        .get("sts")
                        .and_then(|v| sts_port(v.as_deref()))
                {
                    self.sts_upgrade = Some(port);
                    return;
                }
                if !more && self.negotiating {
                    let names: Vec<String> = self.available.keys().cloned().collect();
                    let wanted = self.wanted(&names, true);
                    if wanted.is_empty() {
                        self.end_cap(out);
                    } else {
                        out.push(Message::new("CAP", ["REQ".to_owned(), wanted.join(" ")]));
                    }
                }
            }
            "ACK" => {
                let (on, off) = caps::parse_ack(list);
                for c in &on {
                    self.enabled.insert(c.clone());
                }
                for c in &off {
                    self.enabled.remove(c);
                }
                let sasl_acked = on.iter().any(|c| c == "sasl");
                if !on.is_empty() {
                    self.emit(Event::CapsEnabled(on));
                }
                if !off.is_empty() {
                    self.emit(Event::CapsDisabled(off));
                }
                if self.negotiating && self.sasl == SaslState::Idle {
                    if sasl_acked && self.config.sasl.is_some() {
                        self.sasl = SaslState::InProgress;
                        out.push(Message::new("AUTHENTICATE", ["PLAIN"]));
                    } else {
                        self.end_cap(out);
                    }
                }
            }
            "NAK" => {
                if self.negotiating && self.sasl == SaslState::Idle {
                    self.end_cap(out);
                }
            }
            "NEW" => {
                let new = caps::parse_list(list);
                let names: Vec<String> = new.iter().map(|c| c.name.clone()).collect();
                for cap in new {
                    self.available.insert(cap.name, cap.value);
                }
                let wanted = self.wanted(&names, false);
                if !wanted.is_empty() {
                    out.push(Message::new("CAP", ["REQ".to_owned(), wanted.join(" ")]));
                }
            }
            "DEL" => {
                let gone: Vec<String> = list
                    .split(' ')
                    .filter(|c| !c.is_empty())
                    .map(str::to_owned)
                    .collect();
                for c in &gone {
                    self.available.remove(c);
                    self.enabled.remove(c);
                }
                if !gone.is_empty() {
                    self.emit(Event::CapsDisabled(gone));
                }
            }
            _ => {}
        }
    }

    /// The caps from `names` that we support and want to enable.
    fn wanted(&self, names: &[String], allow_sasl: bool) -> Vec<String> {
        let mut wanted: Vec<String> = names
            .iter()
            .filter(|n| caps::SUPPORTED.contains(&n.as_str()))
            .filter(|n| !self.enabled.contains(*n))
            .filter(|n| *n != "sasl" || (allow_sasl && self.can_sasl_plain()))
            .cloned()
            .collect();
        wanted.sort();
        wanted
    }

    fn can_sasl_plain(&self) -> bool {
        self.config.sasl.is_some()
            && match self.available.get("sasl") {
                Some(Some(mechs)) => mechs.split(',').any(|m| m.eq_ignore_ascii_case("PLAIN")),
                Some(None) => true, // CAP 301 servers don't list mechanisms
                None => false,
            }
    }

    fn end_cap(&mut self, out: &mut Vec<Message>) {
        if self.negotiating {
            self.negotiating = false;
            out.push(Message::new("CAP", ["END"]));
        }
    }

    fn send_sasl_plain(&self, out: &mut Vec<Message>) {
        let Some(sasl) = &self.config.sasl else {
            out.push(Message::new("AUTHENTICATE", ["*"])); // abort
            return;
        };
        let payload = format!("{0}\0{0}\0{1}", sasl.username, sasl.password.0);
        let encoded = base64::engine::general_purpose::STANDARD.encode(payload);
        // Split into 400-byte chunks; a final exact-multiple needs a "+" after it.
        let mut rest = encoded.as_str();
        while rest.len() >= SASL_CHUNK {
            let (chunk, r) = rest.split_at(SASL_CHUNK);
            out.push(Message::new("AUTHENTICATE", [chunk]));
            rest = r;
        }
        out.push(Message::new(
            "AUTHENTICATE",
            [if rest.is_empty() { "+" } else { rest }],
        ));
    }

    /// Without `echo-message`, report our own messages ourselves.
    fn echo_if_needed(&self, msg: &Message) {
        if self.enabled.contains("echo-message") {
            return;
        }
        if matches!(msg.command.as_str(), "PRIVMSG" | "NOTICE" | "TAGMSG") {
            let mut echo = msg.clone();
            echo.source = Some(Source {
                name: self.nick.clone(),
                user: None,
                host: None,
            });
            self.emit(Event::Message(echo));
        }
    }
}

/// The `port` key of an STS policy value such as `port=6697,duration=300`.
fn sts_port(value: Option<&str>) -> Option<u16> {
    value?
        .split(',')
        .find_map(|kv| kv.strip_prefix("port="))
        .and_then(|p| p.parse().ok())
}
