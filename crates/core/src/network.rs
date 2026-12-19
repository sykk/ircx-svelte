//! Per-network state: turns connection events into [`CoreEvent`]s and tracks
//! which channels we're in and who is in them.

use std::collections::{BTreeMap, HashMap, HashSet};

use irc_client::Event;

use crate::bouncer::{self, BouncerUpdate};
use irc_client::proto::{Message, Source, format, isupport::ISupport, modes};

use crate::events::{
    CoreEvent, Line, LineKind, MultilineLimits, NetworkId, SERVER_BUFFER, Status, TypingState, User,
};

/// Token we put in our automatic WHOX queries so we can recognise the replies.
const WHOX_TOKEN: &str = "42";
const CLIENT_VERSION: &str = concat!("ircx ", env!("CARGO_PKG_VERSION"));

#[derive(Debug, Default)]
struct Channel {
    name: String,
    /// Keyed by case-folded nick.
    users: BTreeMap<String, User>,
}

pub(crate) struct NetworkState {
    id: NetworkId,
    nick: String,
    isupport: ISupport,
    /// Keyed by case-folded channel name.
    channels: HashMap<String, Channel>,
    /// NAMES replies collected until `366 RPL_ENDOFNAMES`.
    pending_names: HashMap<String, Vec<User>>,
    /// Channels we sent an automatic WHO for; their replies aren't shown.
    auto_who: HashSet<String>,
    /// Set when the server echoes our own QUIT.
    quitting: bool,
    /// Messages to send to the server (WHO after joining, CTCP replies).
    outgoing: Vec<Message>,
    /// Nicks to MONITOR once registration (the MOTD) is done.
    monitor: Vec<String>,
    monitor_sent: bool,
    /// Open `BATCH`es: reference tag -> batch type.
    batches: HashMap<String, Batch>,
    /// msgids seen on this connection, so history doesn't repeat live lines.
    seen: HashSet<String>,
    /// Newest known message per buffer key: where chat history resumes.
    resume: HashMap<String, Resume>,
    /// Private buffers to fetch history for once registered.
    queries: Vec<String>,
    /// Buffers we've asked history for on this connection.
    history_asked: HashSet<String>,
    /// The server supports `CHATHISTORY` (cap enabled).
    chathistory: bool,
    /// True while handling a message from a chat history batch.
    replaying: bool,
    /// `message-tags` is enabled: client tags (replies, reactions) get through.
    message_tags: bool,
    /// `draft/message-redaction` is enabled.
    redaction: bool,
    /// `draft/multiline` is enabled, with these limits.
    multiline: Option<MultilineLimits>,
    /// Its value from CAP LS, kept until the cap is enabled.
    multiline_offer: Option<MultilineLimits>,
    /// `soju.im/bouncer-networks` and `-notify` are enabled.
    bouncer: bool,
    bouncer_notify: bool,
    /// Registration has finished (end of MOTD), so ISUPPORT is known.
    welcomed: bool,
    /// What the bouncer said about its networks, for the core to apply.
    bouncer_updates: Vec<BouncerUpdate>,
    /// Chat history batches that ended: (target, messages in it).
    history_ends: Vec<(String, usize)>,
}

/// An open BATCH. Multiline batches collect their messages until they close.
#[derive(Debug)]
struct Batch {
    kind: String,
    /// The opening BATCH message (its tags carry msgid, time, reply…).
    open: Message,
    lines: Vec<Message>,
    /// Messages a chat history batch carried.
    count: usize,
}

fn is_history_batch(kind: &str) -> bool {
    kind == "chathistory" || kind == "draft/chathistory"
}

/// `CHATHISTORY BEFORE` for `limit` messages older than an anchor (a msgid
/// when known, else a time), or the latest ones when there's no anchor.
pub(crate) fn older_request(
    target: &str,
    msgid: Option<&str>,
    time: Option<i64>,
    limit: usize,
) -> Message {
    let anchor = match (msgid, time) {
        (Some(id), _) => Some(format!("msgid={id}")),
        (None, Some(t)) => Some(format!("timestamp={}", iso_time(t))),
        (None, None) => None,
    };
    let params = match anchor {
        Some(a) => ["BEFORE".to_owned(), target.to_owned(), a, limit.to_string()],
        None => [
            "LATEST".to_owned(),
            target.to_owned(),
            "*".to_owned(),
            limit.to_string(),
        ],
    };
    Message::new("CHATHISTORY", params)
}

/// The batch type of a bouncer's network list.
const BOUNCER_BATCH: &str = "soju.im/bouncer-networks";

/// Most lines kept for one incoming multiline batch (servers enforce their
/// own, smaller limit; this only bounds memory).
const MULTILINE_KEEP: usize = 1000;

/// Where to resume a buffer's chat history from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Resume {
    pub time: i64,
    pub msgid: Option<String>,
}

/// The most messages to ask for at once.
const HISTORY_LIMIT: usize = 200;
/// How many to show for a buffer with no stored history (say, a new channel).
const HISTORY_FIRST: usize = 50;
const SEEN_MAX: usize = 10_000;

impl NetworkState {
    pub(crate) fn new(id: NetworkId, nick: String) -> Self {
        Self {
            id,
            nick,
            isupport: ISupport::default(),
            channels: HashMap::new(),
            pending_names: HashMap::new(),
            auto_who: HashSet::new(),
            quitting: false,
            outgoing: Vec::new(),
            monitor: Vec::new(),
            monitor_sent: false,
            batches: HashMap::new(),
            seen: HashSet::new(),
            resume: HashMap::new(),
            queries: Vec::new(),
            history_asked: HashSet::new(),
            chathistory: false,
            replaying: false,
            message_tags: false,
            redaction: false,
            multiline: None,
            multiline_offer: None,
            bouncer: false,
            bouncer_notify: false,
            welcomed: false,
            bouncer_updates: Vec::new(),
            history_ends: Vec::new(),
        }
    }

    /// Where each buffer's history resumes (keys folded like `buffer_key`),
    /// and the private buffers to fetch history for after registering.
    pub(crate) fn with_history(
        mut self,
        resume: HashMap<String, Resume>,
        queries: Vec<String>,
    ) -> Self {
        self.resume = resume;
        self.queries = queries;
        self
    }

    /// Asks the server for what was said in `target` since we last saw it.
    fn request_history(&mut self, target: &str) {
        if !self.chathistory {
            return;
        }
        let key = crate::buffer_key(target);
        if !self.history_asked.insert(key.clone()) {
            return;
        }
        let server_max = self
            .isupport
            .get("CHATHISTORY")
            .and_then(|v| v.parse::<usize>().ok())
            .filter(|&n| n > 0)
            .unwrap_or(usize::MAX);
        let params = match self.resume.get(&key) {
            Some(r) => {
                let anchor = match &r.msgid {
                    Some(id) => format!("msgid={id}"),
                    None => format!("timestamp={}", iso_time(r.time)),
                };
                vec![
                    "AFTER".into(),
                    target.to_owned(),
                    anchor,
                    HISTORY_LIMIT.min(server_max).to_string(),
                ]
            }
            None => vec![
                "LATEST".into(),
                target.to_owned(),
                "*".into(),
                HISTORY_FIRST.min(server_max).to_string(),
            ],
        };
        self.outgoing.push(Message::new("CHATHISTORY", params));
    }

    /// Nicks to watch with MONITOR on this connection.
    pub(crate) fn with_monitor(mut self, nicks: Vec<String>) -> Self {
        self.monitor = nicks;
        self
    }

    /// Sends `MONITOR +` for the watch list, if the server supports it.
    fn send_monitor(&mut self, out: &mut Vec<CoreEvent>) {
        if self.monitor_sent || self.monitor.is_empty() {
            return;
        }
        self.monitor_sent = true;
        if self.isupport.get("MONITOR").is_none() {
            out.push(self.server_line(
                LineKind::Server,
                "This server doesn't support MONITOR, so watched nicks won't show as online".into(),
            ));
            return;
        }
        for chunk in monitor_commands('+', &self.monitor) {
            self.outgoing.push(chunk);
        }
    }

    pub(crate) fn is_channel(&self, target: &str) -> bool {
        self.isupport.is_channel(target)
    }

    /// Case-folds per the server's CASEMAPPING, for map keys.
    pub(crate) fn key(&self, s: &str) -> String {
        self.isupport.casemapping().fold(s)
    }

    fn is_me(&self, nick: &str) -> bool {
        self.isupport.casemapping().eq(nick, &self.nick)
    }

    /// Messages the state wants sent to the server.
    /// Chat history batches that ended since last asked: (target, count).
    pub(crate) fn take_history_ends(&mut self) -> Vec<(String, usize)> {
        std::mem::take(&mut self.history_ends)
    }

    pub(crate) fn take_bouncer_updates(&mut self) -> Vec<BouncerUpdate> {
        std::mem::take(&mut self.bouncer_updates)
    }

    /// This connection is a soju account, not bound to one of its networks:
    /// it lists and manages the account's networks. Known once registered
    /// (soju only takes BIND before that, and ISUPPORT says if we're bound).
    fn bouncer_account(&self) -> bool {
        self.bouncer && self.welcomed && self.isupport.get("BOUNCER_NETID").is_none()
    }

    pub(crate) fn take_outgoing(&mut self) -> Vec<Message> {
        std::mem::take(&mut self.outgoing)
    }

    pub(crate) fn handle(&mut self, event: Event) -> Vec<CoreEvent> {
        let out = self.handle_inner(event);
        for e in &out {
            if let CoreEvent::Line(l) = e
                && l.buffer != SERVER_BUFFER
            {
                // Resume from server msgids; lines without one (our own quit,
                // local notices) carry our clock, which can't place them in the
                // server's history. Timestamps only for servers without msgids.
                let key = crate::buffer_key(&l.buffer);
                let better = match self.resume.get(&key) {
                    None => true,
                    Some(r) if l.msgid.is_some() => r.msgid.is_none() || r.time <= l.time,
                    Some(r) => r.msgid.is_none() && r.time <= l.time,
                };
                if better {
                    self.resume.insert(
                        key,
                        Resume {
                            time: l.time,
                            msgid: l.msgid.clone(),
                        },
                    );
                }
            }
        }
        out
    }

    fn handle_inner(&mut self, event: Event) -> Vec<CoreEvent> {
        let mut out = Vec::new();
        match event {
            Event::Registered { nick } => {
                self.nick = nick.clone();
                self.quitting = false;
                out.push(self.status(Status::Connected { nick: nick.clone() }));
                out.push(CoreEvent::Nick {
                    network: self.id,
                    nick: nick.clone(),
                });
                out.push(self.server_line(LineKind::Server, format!("Connected as {nick}")));
            }
            Event::NetworkName(name) => out.push(CoreEvent::NetworkName {
                network: self.id,
                name,
            }),
            Event::CapValues(values) => {
                for (name, value) in values {
                    if name == "draft/multiline" {
                        self.multiline_offer = MultilineLimits::parse(&value);
                    }
                }
            }
            Event::CapsEnabled(caps) => {
                if caps.iter().any(|c| c == "message-tags") {
                    self.message_tags = true;
                }
                if caps.iter().any(|c| c == "draft/message-redaction") {
                    self.redaction = true;
                }
                if caps.iter().any(|c| c == "draft/multiline") {
                    // No usable limits: don't send batches (still receive them).
                    self.multiline = self.multiline_offer;
                }
                if caps.iter().any(|c| c == "soju.im/bouncer-networks") {
                    self.bouncer = true;
                }
                if caps.iter().any(|c| c == "soju.im/bouncer-networks-notify") {
                    self.bouncer_notify = true;
                }
                if caps.iter().any(|c| {
                    c == "message-tags" || c == "draft/message-redaction" || c == "draft/multiline"
                }) {
                    out.push(self.features());
                }
                if caps
                    .iter()
                    .any(|c| c == "chathistory" || c == "draft/chathistory")
                {
                    self.chathistory = true;
                }
                out.push(self.server_line(
                    LineKind::Server,
                    format!("Capabilities enabled: {}", caps.join(" ")),
                ));
            }
            Event::CapsDisabled(caps) => {
                if caps.iter().any(|c| c == "message-tags") {
                    self.message_tags = false;
                }
                if caps.iter().any(|c| c == "draft/message-redaction") {
                    self.redaction = false;
                }
                if caps.iter().any(|c| c == "draft/multiline") {
                    self.multiline = None;
                }
                if caps.iter().any(|c| c == "soju.im/bouncer-networks") {
                    self.bouncer = false;
                }
                if caps.iter().any(|c| c == "soju.im/bouncer-networks-notify") {
                    self.bouncer_notify = false;
                }
                if caps.iter().any(|c| {
                    c == "message-tags" || c == "draft/message-redaction" || c == "draft/multiline"
                }) {
                    out.push(self.features());
                }
                if caps
                    .iter()
                    .any(|c| c == "chathistory" || c == "draft/chathistory")
                {
                    self.chathistory = false;
                }
                out.push(self.server_line(
                    LineKind::Server,
                    format!("Capabilities removed: {}", caps.join(" ")),
                ));
            }
            Event::SaslSucceeded { account, mechanism } => {
                let who = account.unwrap_or_else(|| "your account".into());
                out.push(self.server_line(
                    LineKind::Server,
                    format!("Logged in as {who} ({mechanism})"),
                ));
            }
            Event::SaslFailed { reason } => {
                out.push(self.server_line(LineKind::Error, format!("SASL login failed: {reason}")));
            }
            Event::NickChanged { new, .. } => {
                // The NICK message that follows updates channel lists.
                out.push(CoreEvent::Nick {
                    network: self.id,
                    nick: new,
                });
            }
            Event::StsUpgrade { port } => {
                out.push(self.server_line(
                    LineKind::Server,
                    format!("The server requires TLS; reconnecting securely on port {port}"),
                ));
            }
            Event::Message(msg) => self.on_message(msg, &mut out),
            Event::Disconnected { error } => {
                self.welcomed = false;
                self.channels.clear();
                self.pending_names.clear();
                self.auto_who.clear();
                let (kind, text) = match &error {
                    Some(e) => (LineKind::Error, format!("Disconnected: {e}")),
                    None => (LineKind::Server, "Disconnected".into()),
                };
                out.push(self.server_line(kind, text));
                out.push(self.status(Status::Disconnected { error }));
            }
        }
        out
    }

    fn on_message(&mut self, msg: Message, out: &mut Vec<CoreEvent>) {
        // Batches open and close whatever they're in (a multiline message
        // can sit inside a chat history batch).
        if msg.command == "BATCH" {
            self.on_batch(msg, out);
            return;
        }
        // A line of an open multiline message: kept until the batch closes.
        if let Some(batch) = msg.tags.get("batch").and_then(|r| self.batches.get_mut(r))
            && batch.kind == "draft/multiline"
        {
            if matches!(msg.command.as_str(), "PRIVMSG" | "NOTICE")
                && batch.lines.len() < MULTILINE_KEEP
            {
                batch.lines.push(msg);
            }
            return;
        }
        // BOUNCER NETWORK <netid> <attributes>: a line of the network list, or
        // (outside one) a network added, changed or deleted.
        if msg.command == "BOUNCER" {
            if msg.param(0) == Some("NETWORK")
                && self.bouncer_account()
                && let (Some(netid), Some(attrs)) = (msg.param(1), msg.param(2))
            {
                let netid = netid.to_owned();
                let listed = msg
                    .tags
                    .get("batch")
                    .and_then(|r| self.batches.get_mut(r))
                    .filter(|b| b.kind == BOUNCER_BATCH);
                if let Some(batch) = listed {
                    batch.lines.push(msg.clone());
                } else if attrs == "*" {
                    self.bouncer_updates.push(BouncerUpdate::Deleted(netid));
                } else {
                    self.bouncer_updates
                        .push(BouncerUpdate::Changed(netid, bouncer::parse_attrs(attrs)));
                }
            }
            return; // replies to our own requests say nothing new
        }
        let history_batch = msg
            .tags
            .get("batch")
            .and_then(|r| self.batches.get_mut(r))
            .filter(|b| is_history_batch(&b.kind));
        self.replaying = history_batch.is_some();
        if let Some(b) = history_batch {
            b.count += 1; // counts repeats too: fewer than asked means the end
        }
        let is_chat = matches!(
            msg.command.as_str(),
            "PRIVMSG" | "NOTICE" | "TAGMSG" | "REDACT"
        );
        if self.replaying && !is_chat {
            return; // only messages are replayed (no event-playback)
        }
        if is_chat && let Some(id) = msg.tags.get("msgid").filter(|m| !m.is_empty()) {
            if self.seen.contains(id) {
                return; // already shown (live, or in an earlier batch)
            }
            if self.seen.len() >= SEEN_MAX {
                self.seen.clear();
            }
            self.seen.insert(id.to_owned());
        }
        let from = msg.nick().unwrap_or("").to_owned();
        let p = |i: usize| msg.param(i);
        // FAIL CHATHISTORY <code> <subcommand> <target> …: nothing's coming
        // (shown like any other FAIL below).
        if msg.command == "FAIL"
            && p(0) == Some("CHATHISTORY")
            && let Some(target) = p(3)
        {
            self.history_ends.push((target.to_owned(), 0));
        }

        match msg.command.as_str() {
            "PRIVMSG" | "NOTICE" => self.on_privmsg(&msg, &from, out),
            "TAGMSG" => self.on_tagmsg(&msg, &from, out),
            // REDACT <target> <msgid> [:<reason>]
            "REDACT" => {
                let (Some(target), Some(msgid)) = (p(0), p(1)) else {
                    return;
                };
                if from.is_empty() || msgid.is_empty() {
                    return;
                }
                let buffer = self.chat_buffer(&msg, target, &from);
                if buffer == SERVER_BUFFER {
                    return;
                }
                out.push(CoreEvent::Redacted {
                    network: self.id,
                    buffer,
                    msgid: msgid.to_owned(),
                    by: from.clone(),
                    reason: p(2).filter(|r| !r.is_empty()).map(str::to_owned),
                });
            }
            "JOIN" => {
                let Some(chan) = p(0) else { return };
                let key = self.key(chan);
                if self.is_me(&from) {
                    self.channels.insert(
                        key.clone(),
                        Channel {
                            name: chan.to_owned(),
                            users: BTreeMap::new(),
                        },
                    );
                    out.push(CoreEvent::Joined {
                        network: self.id,
                        channel: chan.to_owned(),
                    });
                    self.request_history(chan);
                    // Learn who's away and logged in.
                    self.auto_who.insert(key);
                    let who = if self.isupport.whox() {
                        Message::new("WHO", [chan.to_owned(), format!("%tcnfa,{WHOX_TOKEN}")])
                    } else {
                        Message::new("WHO", [chan])
                    };
                    self.outgoing.push(who);
                } else {
                    let mut user = User::new(&from);
                    // extended-join: JOIN <channel> <account> :<realname>
                    user.account = p(1).filter(|a| *a != "*").map(str::to_owned);
                    let nick_key = self.key(&from);
                    if let Some(c) = self.channels.get_mut(&key) {
                        c.users.insert(nick_key, user);
                        out.push(self.users_event(chan));
                    }
                }
                out.push(self.line(
                    &msg,
                    chan,
                    LineKind::Join,
                    Some(&from),
                    format!("{from} joined {chan}"),
                ));
            }
            "PART" => {
                let Some(chan) = p(0) else { return };
                let reason = p(1).map(|r| format!(" ({r})")).unwrap_or_default();
                out.push(self.line(
                    &msg,
                    chan,
                    LineKind::Part,
                    Some(&from),
                    format!("{from} left {chan}{reason}"),
                ));
                self.remove_member(chan, &from, out);
            }
            "KICK" => {
                let (Some(chan), Some(victim)) = (p(0), p(1)) else {
                    return;
                };
                let reason = p(2).map(|r| format!(" ({r})")).unwrap_or_default();
                out.push(self.line(
                    &msg,
                    chan,
                    LineKind::Kick,
                    Some(&from),
                    format!("{from} kicked {victim}{reason}"),
                ));
                self.remove_member(chan, victim, out);
            }
            "QUIT" => {
                if self.is_me(&from) {
                    self.quitting = true;
                }
                let reason = p(0).map(|r| format!(" ({r})")).unwrap_or_default();
                let nick_key = self.key(&from);
                let chans: Vec<String> = self
                    .channels
                    .values_mut()
                    .filter_map(|c| c.users.remove(&nick_key).map(|_| c.name.clone()))
                    .collect();
                for chan in chans {
                    out.push(self.line(
                        &msg,
                        &chan,
                        LineKind::Quit,
                        Some(&from),
                        format!("{from} quit{reason}"),
                    ));
                    out.push(self.users_event(&chan));
                }
            }
            "NICK" => {
                let Some(new) = p(0) else { return };
                if self.is_me(&from) {
                    self.nick = new.to_owned();
                }
                let (old_key, new_key) = (self.key(&from), self.key(new));
                let mut chans = Vec::new();
                for c in self.channels.values_mut() {
                    if let Some(mut u) = c.users.remove(&old_key) {
                        u.nick = new.to_owned();
                        c.users.insert(new_key.clone(), u);
                        chans.push(c.name.clone());
                    }
                }
                for chan in chans {
                    out.push(self.line(
                        &msg,
                        &chan,
                        LineKind::Nick,
                        Some(&from),
                        format!("{from} is now known as {new}"),
                    ));
                    out.push(self.users_event(&chan));
                }
            }
            "MODE" => {
                let Some(target) = p(0) else { return };
                let args = msg.params.get(1..).unwrap_or(&[]).join(" ");
                if !self.is_channel(target) {
                    out.push(self.line(
                        &msg,
                        SERVER_BUFFER,
                        LineKind::Mode,
                        None,
                        format!("Your modes: {args}"),
                    ));
                    return;
                }
                let changes =
                    modes::parse_channel_modes(msg.params.get(1..).unwrap_or(&[]), &self.isupport);
                if self.apply_prefix_changes(target, &changes) {
                    out.push(self.users_event(target));
                }
                let who = if from.is_empty() {
                    "The server".to_owned()
                } else {
                    from.clone()
                };
                out.push(self.line(
                    &msg,
                    target,
                    LineKind::Mode,
                    Some(&from),
                    format!("{who} sets mode {args}"),
                ));
            }
            // away-notify: AWAY [:message]
            "AWAY" => {
                let away = p(0).is_some_and(|m| !m.is_empty());
                self.update_user_everywhere(&from, |u| u.away = away, out);
            }
            // account-notify: ACCOUNT <account|*>
            "ACCOUNT" => {
                let account = p(0).filter(|a| *a != "*").map(str::to_owned);
                self.update_user_everywhere(&from, |u| u.account = account.clone(), out);
            }
            // chghost/setname: nothing to show (that's the point of the caps).
            "CHGHOST" | "SETNAME" => {}
            "INVITE" => {
                let (Some(target), Some(chan)) = (p(0), p(1)) else {
                    return;
                };
                if self.is_me(target) {
                    let mut ev = self.line(
                        &msg,
                        SERVER_BUFFER,
                        LineKind::Invite,
                        Some(&from),
                        format!("{from} invited you to {chan}"),
                    );
                    if let CoreEvent::Line(l) = &mut ev {
                        l.highlight = true;
                    }
                    out.push(ev);
                } else {
                    // invite-notify: someone else was invited.
                    out.push(self.line(
                        &msg,
                        chan,
                        LineKind::Invite,
                        Some(&from),
                        format!("{from} invited {target}"),
                    ));
                }
            }
            "TOPIC" => {
                let (Some(chan), Some(topic)) = (p(0), p(1)) else {
                    return;
                };
                out.push(CoreEvent::Topic {
                    network: self.id,
                    channel: chan.to_owned(),
                    topic: topic.to_owned(),
                });
                out.push(self.line(
                    &msg,
                    chan,
                    LineKind::Topic,
                    Some(&from),
                    format!("{from} changed the topic to: {topic}"),
                ));
            }
            // RPL_TOPIC: <me> <channel> :<topic>
            // RPL_UNAWAY / RPL_NOWAWAY: the core decides whether to show them.
            "305" | "306" => out.push(CoreEvent::OwnAway {
                network: self.id,
                away: msg.command == "306",
                text: p(1).unwrap_or_default().to_owned(),
            }),
            "332" => {
                if let (Some(chan), Some(topic)) = (p(1), p(2)) {
                    out.push(CoreEvent::Topic {
                        network: self.id,
                        channel: chan.to_owned(),
                        topic: topic.to_owned(),
                    });
                }
            }
            // RPL_TOPICWHOTIME, RPL_CREATIONTIME: not shown yet.
            "333" | "329" => {}
            // RPL_NAMREPLY: <me> <symbol> <channel> :<names>
            "353" => {
                let (Some(chan), Some(names)) = (p(2), p(3)) else {
                    return;
                };
                let (_, prefixes) = self.isupport.prefix();
                let key = self.key(chan);
                let users = self.pending_names.entry(key).or_default();
                for entry in names.split(' ').filter(|n| !n.is_empty()) {
                    let nick_start = entry
                        .find(|c: char| !prefixes.contains(c))
                        .unwrap_or(entry.len());
                    let (prefix, rest) = entry.split_at(nick_start);
                    // userhost-in-names gives nick!user@host.
                    let mut user = User::new(Source::parse(rest).name);
                    user.prefix = prefix.to_owned();
                    users.push(user);
                }
            }
            // RPL_ENDOFNAMES: <me> <channel> :End of /NAMES list
            "366" => {
                let Some(chan) = p(1) else { return };
                let key = self.key(chan);
                let users = self.pending_names.remove(&key).unwrap_or_default();
                let keyed: BTreeMap<String, User> =
                    users.into_iter().map(|u| (self.key(&u.nick), u)).collect();
                if let Some(c) = self.channels.get_mut(&key) {
                    // Keep away/account info a WHO reply may already have filled in.
                    let merged = keyed
                        .into_iter()
                        .map(|(k, mut u)| {
                            if let Some(old) = c.users.get(&k) {
                                u.away = old.away;
                                u.account = old.account.clone();
                            }
                            (k, u)
                        })
                        .collect();
                    c.users = merged;
                    out.push(self.users_event(chan));
                }
            }
            // RPL_WHOREPLY: <me> <channel> <user> <host> <server> <nick> <flags> :<hops> <realname>
            "352" => {
                let (Some(chan), Some(nick), Some(flags)) = (p(1), p(5), p(6)) else {
                    return;
                };
                let auto = self.auto_who.contains(&self.key(chan));
                self.apply_who(chan, nick, flags, None);
                if !auto {
                    self.default_line(&msg, out);
                }
            }
            // RPL_WHOSPCRPL (WHOX): <me> <token> <channel> <nick> <flags> <account>
            "354" if p(1) == Some(WHOX_TOKEN) => {
                let (Some(chan), Some(nick), Some(flags)) = (p(2), p(3), p(4)) else {
                    return;
                };
                let account = p(5).filter(|a| *a != "0").map(str::to_owned);
                self.apply_who(chan, nick, flags, Some(account));
            }
            // RPL_ENDOFWHO: <me> <mask> :End of WHO list
            "315" => {
                let Some(mask) = p(1) else { return };
                if self.auto_who.remove(&self.key(mask)) {
                    if self.channels.contains_key(&self.key(mask)) {
                        out.push(self.users_event(mask));
                    }
                } else {
                    self.default_line(&msg, out);
                }
            }
            "005" => self.isupport.apply(&msg),
            // End of MOTD / no MOTD: registration is done.
            "376" | "422" => {
                self.default_line(&msg, out);
                self.welcomed = true;
                out.push(self.features());
                // Without notifications, the list has to be asked for.
                if self.bouncer_account() && !self.bouncer_notify {
                    self.outgoing
                        .push(Message::new("BOUNCER", ["LISTNETWORKS"]));
                }
                self.send_monitor(out);
                for q in std::mem::take(&mut self.queries) {
                    self.request_history(&q);
                }
            }
            // RPL_MONONLINE / RPL_MONOFFLINE: <me> :target[!user@host][,target...]
            "730" | "731" => {
                let online = msg.command == "730";
                for target in msg
                    .trailing()
                    .unwrap_or("")
                    .split(',')
                    .filter(|t| !t.is_empty())
                {
                    let nick = target.split('!').next().unwrap_or(target).to_owned();
                    let state = if online { "online" } else { "offline" };
                    out.push(self.server_line(LineKind::Server, format!("{nick} is {state}")));
                    out.push(CoreEvent::Presence {
                        network: self.id,
                        nick,
                        online,
                    });
                }
            }
            // ERR_MONLISTFULL: <me> <limit> <targets> :Monitor list is full.
            "734" => {
                let limit = p(1).unwrap_or("?");
                out.push(self.server_line(
                    LineKind::Error,
                    format!(
                        "Can't watch {}: the server allows {limit} watched nicks",
                        p(2).unwrap_or("more nicks")
                    ),
                ));
            }
            // MARKREAD <target> <timestamp=… | *>: how far we've read, synced
            // across our clients. "*" means the server has no marker.
            "MARKREAD" => {
                let (Some(target), Some(ts)) = (p(0), p(1)) else {
                    return;
                };
                let time = ts.strip_prefix("timestamp=").and_then(parse_iso_time);
                out.push(CoreEvent::ReadMarker {
                    network: self.id,
                    buffer: target.to_owned(),
                    time: time.unwrap_or(0),
                });
            }
            "CAP" | "PING" | "PONG" | "ACK" => {}
            // Standard replies: FAIL/WARN/NOTE <command> <code> [context...] :<description>
            // FAIL REDACT <code> <target> <msgid> :<description>
            "FAIL" if p(0) == Some("REDACT") && p(2).is_some() && p(3).is_some() => {
                let (target, msgid) = (p(2).unwrap_or(""), p(3).unwrap_or(""));
                // The target is where we tried: a channel, or the person
                // whose conversation it is.
                out.push(CoreEvent::RedactFailed {
                    network: self.id,
                    buffer: target.to_owned(),
                    msgid: msgid.to_owned(),
                    reason: msg.trailing().unwrap_or("not allowed").to_owned(),
                });
            }
            "FAIL" | "WARN" | "NOTE" => {
                let kind = if msg.command == "FAIL" {
                    LineKind::Error
                } else {
                    LineKind::Server
                };
                let cmd = p(0).unwrap_or("*");
                let desc = msg.trailing().unwrap_or("");
                out.push(self.line(&msg, SERVER_BUFFER, kind, None, format!("{cmd}: {desc}")));
            }
            "ERROR" => {
                // After our own QUIT the server says goodbye with ERROR; that's not a failure.
                let kind = if self.quitting {
                    LineKind::Server
                } else {
                    LineKind::Error
                };
                out.push(self.line(
                    &msg,
                    SERVER_BUFFER,
                    kind,
                    None,
                    msg.trailing().unwrap_or("").to_owned(),
                ));
            }
            _ => self.default_line(&msg, out),
        }
    }

    /// BATCH +ref <type> [params…] / BATCH -ref. A closing multiline batch
    /// becomes one message: its lines joined with line breaks, except
    /// lines tagged `draft/multiline-concat`, which continue the one before.
    fn on_batch(&mut self, msg: Message, out: &mut Vec<CoreEvent>) {
        let Some(r) = msg.param(0) else { return };
        if let Some(r) = r.strip_prefix('+') {
            let kind = msg.param(1).unwrap_or("").to_owned();
            self.batches.insert(
                r.to_owned(),
                Batch {
                    kind,
                    open: msg.clone(),
                    lines: Vec::new(),
                    count: 0,
                },
            );
            return;
        }
        let Some(r) = r.strip_prefix('-') else { return };
        let Some(batch) = self.batches.remove(r) else {
            return;
        };
        if is_history_batch(&batch.kind) {
            if let Some(target) = batch.open.param(2) {
                self.history_ends.push((target.to_owned(), batch.count));
            }
            return;
        }
        if batch.kind == BOUNCER_BATCH {
            let networks = batch
                .lines
                .iter()
                .filter_map(|m| {
                    let netid = m.param(1)?.to_owned();
                    Some((netid, bouncer::parse_attrs(m.param(2)?)))
                })
                .collect();
            self.bouncer_updates.push(BouncerUpdate::List(networks));
            return;
        }
        if batch.kind != "draft/multiline" {
            return;
        }
        let Some(first) = batch.lines.first() else {
            return;
        };
        let target = batch
            .open
            .param(2)
            .or_else(|| first.param(0))
            .unwrap_or("")
            .to_owned();
        let mut text = String::new();
        for (i, line) in batch.lines.iter().enumerate() {
            if i > 0 && !line.tags.contains("draft/multiline-concat") {
                text.push('\n');
            }
            text.push_str(line.param(1).unwrap_or(""));
        }
        // The batch's own tags (msgid, time, reply, outer batch) describe the
        // whole message; the first line fills in anything it lacks.
        let mut whole = Message::new(first.command.clone(), [target, text]);
        whole.source = batch.open.source.clone().or_else(|| first.source.clone());
        whole.tags = batch.open.tags.clone();
        for (k, v) in first.tags.iter() {
            if k != "batch" && !whole.tags.contains(k) {
                whole.tags.insert(k, v.map(str::to_owned));
            }
        }
        self.on_message(whole, out);
    }

    /// Whether a client-only tag (without its `+`) gets through: needs
    /// `message-tags`, and the server mustn't deny it with CLIENTTAGDENY
    /// (`*` denies all, `-tag` exempts one).
    pub(crate) fn client_tag_allowed(&self, tag: &str) -> bool {
        if !self.message_tags {
            return false;
        }
        let Some(deny) = self.isupport.get("CLIENTTAGDENY") else {
            return true;
        };
        let mut allowed = true;
        for item in deny.split(',').filter(|i| !i.is_empty()) {
            match item.strip_prefix('-') {
                Some(t) if t == tag => return true,
                Some(_) => {}
                None if item == "*" || item == tag => allowed = false,
                None => {}
            }
        }
        allowed
    }

    fn features(&self) -> CoreEvent {
        CoreEvent::Features {
            network: self.id,
            replies: self.client_tag_allowed("draft/reply"),
            reactions: self.client_tag_allowed("draft/react"),
            typing: self.client_tag_allowed("typing"),
            redaction: self.redaction,
            // Batches carry our reply tag and are echoed with tags.
            multiline: self.multiline.filter(|_| self.message_tags),
            bouncer: self.bouncer_account(),
        }
    }

    /// The buffer a PRIVMSG/NOTICE/TAGMSG to `target` from `from` belongs in.
    fn chat_buffer(&self, msg: &Message, target: &str, from: &str) -> String {
        let from_user = from_user(msg);
        // STATUSMSG targets like "@#chan" (to ops only) belong to the channel.
        let statusmsg = self.isupport.get("STATUSMSG").unwrap_or("@+");
        let channel = target.trim_start_matches(|c| statusmsg.contains(c));
        if self.is_channel(channel) {
            channel.to_owned()
        } else if !from_user || target == "*" || from.is_empty() {
            SERVER_BUFFER.to_owned()
        } else if self.is_me(from) {
            target.to_owned()
        } else {
            from.to_owned()
        }
    }

    /// TAGMSG carries only tags: here, emoji reactions (`+draft/react`, or
    /// `+draft/unreact` to take one back) to the message in `+draft/reply`.
    fn on_tagmsg(&mut self, msg: &Message, from: &str, out: &mut Vec<CoreEvent>) {
        let Some(target) = msg.param(0) else { return };
        if let Some(state) = msg.tags.get("+typing") {
            let state = match state {
                "active" => TypingState::Active,
                "paused" => TypingState::Paused,
                "done" => TypingState::Done,
                _ => return,
            };
            // Old typing from history, our own echo, or a server: nothing to show.
            if self.replaying || from.is_empty() || self.is_me(from) || !from_user(msg) {
                return;
            }
            let buffer = self.chat_buffer(msg, target, from);
            if buffer != SERVER_BUFFER {
                out.push(CoreEvent::Typing {
                    network: self.id,
                    buffer,
                    nick: from.to_owned(),
                    state,
                });
            }
            return;
        }
        let Some(parent) = msg.tags.get("+draft/reply").filter(|m| !m.is_empty()) else {
            return;
        };
        let (emoji, remove) = match (msg.tags.get("+draft/react"), msg.tags.get("+draft/unreact")) {
            (Some(e), _) => (e, false),
            (None, Some(e)) => (e, true),
            _ => return,
        };
        // A reaction is a short emoji (or word), not a message.
        if emoji.is_empty() || emoji.chars().count() > 32 || from.is_empty() {
            return;
        }
        let buffer = self.chat_buffer(msg, target, from);
        if buffer == SERVER_BUFFER {
            return;
        }
        out.push(CoreEvent::Reaction {
            network: self.id,
            buffer,
            msgid: parent.to_owned(),
            nick: from.to_owned(),
            emoji: emoji.to_owned(),
            remove,
            own: self.is_me(from),
            time: message_time(msg),
        });
    }

    fn on_privmsg(&mut self, msg: &Message, from: &str, out: &mut Vec<CoreEvent>) {
        let (Some(target), Some(text)) = (msg.param(0), msg.param(1)) else {
            return;
        };
        let buffer = self.chat_buffer(msg, target, from);
        let from_user = from_user(msg);
        let is_notice = msg.command == "NOTICE";
        let mut kind = if is_notice {
            LineKind::Notice
        } else {
            LineKind::Message
        };
        let mut body = text;
        if let Some(ctcp) = text.strip_prefix('\x01') {
            let ctcp = ctcp.strip_suffix('\x01').unwrap_or(ctcp);
            let (name, arg) = ctcp.split_once(' ').unwrap_or((ctcp, ""));
            if name.eq_ignore_ascii_case("ACTION") {
                kind = LineKind::Action;
                body = arg;
            } else if self.replaying {
                return; // old CTCP requests: nothing to show or answer
            } else {
                let what = if is_notice {
                    "CTCP reply"
                } else {
                    "CTCP request"
                };
                let detail = if arg.is_empty() {
                    String::new()
                } else {
                    format!(": {arg}")
                };
                out.push(self.line(
                    msg,
                    SERVER_BUFFER,
                    LineKind::Server,
                    Some(from),
                    format!("{what} {name} from {from}{detail}"),
                ));
                if !is_notice && from_user && !self.is_me(from) {
                    let reply = match name.to_ascii_uppercase().as_str() {
                        "VERSION" => Some(format!("\x01VERSION {CLIENT_VERSION}\x01")),
                        "PING" => Some(format!("\x01PING {arg}\x01")),
                        _ => None,
                    };
                    if let Some(reply) = reply {
                        self.outgoing
                            .push(Message::new("NOTICE", [from.to_owned(), reply]));
                    }
                }
                return;
            }
        }
        out.push(self.line(msg, &buffer, kind, Some(from), body.to_owned()));
    }

    /// Shows a message in the server buffer: numerics without our nick,
    /// other commands with their name.
    fn default_line(&self, msg: &Message, out: &mut Vec<CoreEvent>) {
        let params = if msg.is_numeric() {
            msg.params.get(1..).unwrap_or(&[])
        } else {
            &msg.params[..]
        };
        let mut text = params.join(" ");
        if !msg.is_numeric() {
            text = format!("{} {text}", msg.command);
        }
        let kind = if msg.is_numeric() && msg.command.starts_with(['4', '5']) {
            LineKind::Error
        } else {
            LineKind::Server
        };
        out.push(self.line(msg, SERVER_BUFFER, kind, None, text.trim().to_owned()));
    }

    /// Applies prefix-mode changes (+o, -v, ...) to channel members.
    /// Returns whether anything changed.
    fn apply_prefix_changes(&mut self, chan: &str, changes: &[modes::ModeChange]) -> bool {
        let (modes, prefixes) = self.isupport.prefix();
        let chan_key = self.key(chan);
        let mut changed = false;
        for change in changes {
            let (Some(i), Some(nick)) = (modes.find(change.mode), change.arg.as_deref()) else {
                continue;
            };
            let Some(symbol) = prefixes.chars().nth(i) else {
                continue;
            };
            let nick_key = self.key(nick);
            let Some(user) = self
                .channels
                .get_mut(&chan_key)
                .and_then(|c| c.users.get_mut(&nick_key))
            else {
                continue;
            };
            if change.add && !user.prefix.contains(symbol) {
                user.prefix.push(symbol);
                // Keep prefixes in rank order, highest first.
                let mut chars: Vec<char> = user.prefix.chars().collect();
                chars.sort_by_key(|c| prefixes.find(*c).unwrap_or(usize::MAX));
                user.prefix = chars.into_iter().collect();
                changed = true;
            } else if !change.add && user.prefix.contains(symbol) {
                user.prefix.retain(|c| c != symbol);
                changed = true;
            }
        }
        changed
    }

    fn apply_who(&mut self, chan: &str, nick: &str, flags: &str, account: Option<Option<String>>) {
        let (chan_key, nick_key) = (self.key(chan), self.key(nick));
        if let Some(user) = self
            .channels
            .get_mut(&chan_key)
            .and_then(|c| c.users.get_mut(&nick_key))
        {
            user.away = flags.starts_with('G');
            if let Some(account) = account {
                user.account = account;
            }
        }
    }

    fn update_user_everywhere(
        &mut self,
        nick: &str,
        f: impl Fn(&mut User),
        out: &mut Vec<CoreEvent>,
    ) {
        let nick_key = self.key(nick);
        let mut chans = Vec::new();
        for c in self.channels.values_mut() {
            if let Some(u) = c.users.get_mut(&nick_key) {
                f(u);
                chans.push(c.name.clone());
            }
        }
        for chan in chans {
            out.push(self.users_event(&chan));
        }
    }

    fn remove_member(&mut self, chan: &str, nick: &str, out: &mut Vec<CoreEvent>) {
        let chan_key = self.key(chan);
        if self.is_me(nick) {
            if let Some(c) = self.channels.remove(&chan_key) {
                out.push(CoreEvent::Parted {
                    network: self.id,
                    channel: c.name,
                });
            }
        } else {
            let nick_key = self.key(nick);
            if let Some(c) = self.channels.get_mut(&chan_key) {
                c.users.remove(&nick_key);
                out.push(self.users_event(chan));
            }
        }
    }

    fn users_event(&self, chan: &str) -> CoreEvent {
        let (_, prefixes) = self.isupport.prefix();
        let rank = |u: &User| {
            u.prefix
                .chars()
                .next()
                .and_then(|c| prefixes.find(c))
                .unwrap_or(usize::MAX)
        };
        let mut users: Vec<User> = self
            .channels
            .get(&self.key(chan))
            .map(|c| c.users.values().cloned().collect())
            .unwrap_or_default();
        users.sort_by(|a, b| {
            rank(a)
                .cmp(&rank(b))
                .then_with(|| self.key(&a.nick).cmp(&self.key(&b.nick)))
        });
        let channel = self
            .channels
            .get(&self.key(chan))
            .map_or(chan, |c| c.name.as_str())
            .to_owned();
        CoreEvent::Users {
            network: self.id,
            channel,
            users,
        }
    }

    /// Builds a line for a message from the server, working out `own` and `highlight`.
    fn line(
        &self,
        msg: &Message,
        buffer: &str,
        kind: LineKind,
        nick: Option<&str>,
        text: String,
    ) -> CoreEvent {
        let own = nick.is_some_and(|n| self.is_me(n));
        let highlight = kind.is_chat()
            && !own
            && nick.is_some_and(|n| !n.is_empty())
            && buffer != SERVER_BUFFER
            && (!self.is_channel(buffer) || self.mentions_me(&text));
        CoreEvent::Line(Line {
            network: self.id,
            buffer: buffer.to_owned(),
            time: message_time(msg),
            kind,
            nick: nick.filter(|n| !n.is_empty()).map(str::to_owned),
            text,
            own,
            highlight,
            msgid: msg
                .tags
                .get("msgid")
                .filter(|m| !m.is_empty())
                .map(str::to_owned),
            reply_to: kind
                .is_chat()
                .then(|| msg.tags.get("+draft/reply"))
                .flatten()
                .filter(|m| !m.is_empty())
                .map(str::to_owned),
            history: self.replaying,
        })
    }

    /// Whether `text` contains our nick as a whole word.
    fn mentions_me(&self, text: &str) -> bool {
        let map = self.isupport.casemapping();
        let hay: Vec<char> = format::strip(text)
            .chars()
            .map(|c| map.fold_char(c))
            .collect();
        let needle: Vec<char> = self.nick.chars().map(|c| map.fold_char(c)).collect();
        if needle.is_empty() || hay.len() < needle.len() {
            return false;
        }
        let is_nick_char = |c: char| c.is_alphanumeric() || "_-[]\\`^{}|".contains(c);
        (0..=hay.len() - needle.len()).any(|i| {
            hay[i..i + needle.len()] == needle[..]
                && (i == 0 || !is_nick_char(hay[i - 1]))
                && hay.get(i + needle.len()).is_none_or(|c| !is_nick_char(*c))
        })
    }

    fn status(&self, status: Status) -> CoreEvent {
        CoreEvent::Status {
            network: self.id,
            status,
        }
    }

    pub(crate) fn server_line(&self, kind: LineKind, text: String) -> CoreEvent {
        server_line(self.id, kind, text)
    }
}

/// `MONITOR +/- a,b,c` commands for `nicks`, split to stay well under the line limit.
pub(crate) fn monitor_commands(sign: char, nicks: &[String]) -> Vec<Message> {
    let mut out = Vec::new();
    let mut batch = String::new();
    for nick in nicks {
        if !batch.is_empty() && batch.len() + nick.len() + 1 > 400 {
            out.push(Message::new(
                "MONITOR",
                [sign.to_string(), std::mem::take(&mut batch)],
            ));
        }
        if !batch.is_empty() {
            batch.push(',');
        }
        batch.push_str(nick);
    }
    if !batch.is_empty() {
        out.push(Message::new("MONITOR", [sign.to_string(), batch]));
    }
    out
}

/// Whether `text` (formatting stripped) contains `word` as a whole word or
/// phrase, ignoring case.
pub(crate) fn contains_word(text: &str, word: &str) -> bool {
    let hay: Vec<char> = format::strip(text).to_lowercase().chars().collect();
    let needle: Vec<char> = word.trim().to_lowercase().chars().collect();
    if needle.is_empty() || hay.len() < needle.len() {
        return false;
    }
    let boundary = |c: char| !c.is_alphanumeric() && c != '_';
    (0..=hay.len() - needle.len()).any(|i| {
        hay[i..i + needle.len()] == needle[..]
            && (i == 0 || boundary(hay[i - 1]) || boundary(needle[0]))
            && hay
                .get(i + needle.len())
                .is_none_or(|c| boundary(*c) || boundary(needle[needle.len() - 1]))
    })
}

/// `2026-12-18T20:00:00.000Z`, the timestamp format CHATHISTORY uses.
pub(crate) fn iso_time(ms: i64) -> String {
    jiff::Timestamp::from_millisecond(ms)
        .map(|t| t.strftime("%Y-%m-%dT%H:%M:%S%.3fZ").to_string())
        .unwrap_or_else(|_| "*".into())
}

/// Whether a message comes from a user rather than a server. A server name
/// has a dot and no user@host; a user has user@host, or (for our own local
/// echo) just a nick.
fn from_user(msg: &Message) -> bool {
    msg.source
        .as_ref()
        .is_some_and(|s| s.user.is_some() || s.host.is_some() || !s.name.contains('.'))
}

fn parse_iso_time(s: &str) -> Option<i64> {
    s.parse::<jiff::Timestamp>()
        .ok()
        .map(|t| t.as_millisecond())
}

pub(crate) fn server_line(network: NetworkId, kind: LineKind, text: String) -> CoreEvent {
    CoreEvent::Line(Line {
        network,
        buffer: SERVER_BUFFER.to_owned(),
        time: now_ms(),
        kind,
        nick: None,
        text,
        own: false,
        highlight: false,
        msgid: None,
        reply_to: None,
        history: false,
    })
}

fn message_time(msg: &Message) -> i64 {
    msg.tags
        .get("time")
        .and_then(|t| t.parse::<jiff::Timestamp>().ok())
        .map(|t| t.as_millisecond())
        .unwrap_or_else(now_ms)
}

pub(crate) fn now_ms() -> i64 {
    jiff::Timestamp::now().as_millisecond()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn feed(state: &mut NetworkState, line: &str) -> Vec<CoreEvent> {
        state.handle(Event::Message(Message::parse(line).unwrap()))
    }

    fn lines(events: &[CoreEvent]) -> Vec<(&str, LineKind, &str)> {
        events
            .iter()
            .filter_map(|e| match e {
                CoreEvent::Line(l) => Some((l.buffer.as_str(), l.kind, l.text.as_str())),
                _ => None,
            })
            .collect()
    }

    fn first_line(events: &[CoreEvent]) -> &Line {
        events
            .iter()
            .find_map(|e| {
                if let CoreEvent::Line(l) = e {
                    Some(l)
                } else {
                    None
                }
            })
            .unwrap()
    }

    fn users(events: &[CoreEvent]) -> Option<Vec<String>> {
        events.iter().rev().find_map(|e| match e {
            CoreEvent::Users { users, .. } => Some(
                users
                    .iter()
                    .map(|u| {
                        format!(
                            "{}{}{}",
                            u.prefix,
                            u.nick,
                            if u.away { " (away)" } else { "" }
                        )
                    })
                    .collect(),
            ),
            _ => None,
        })
    }

    fn with_chathistory(resume: &[(&str, i64, Option<&str>)], queries: &[&str]) -> NetworkState {
        let resume = resume
            .iter()
            .map(|(k, t, m)| {
                (
                    k.to_string(),
                    Resume {
                        time: *t,
                        msgid: m.map(Into::into),
                    },
                )
            })
            .collect();
        let mut s = NetworkState::new(NetworkId(1), "me".into())
            .with_history(resume, queries.iter().map(|q| q.to_string()).collect());
        s.handle(Event::CapsEnabled(vec![
            "draft/chathistory".into(),
            "batch".into(),
        ]));
        feed(&mut s, ":srv 005 me CHATHISTORY=100 :are supported");
        s
    }

    fn sent(s: &mut NetworkState) -> Vec<String> {
        s.take_outgoing().iter().map(|m| m.to_string()).collect()
    }

    #[test]
    fn asks_for_history_on_join_and_after_registering() {
        let mut s = with_chathistory(
            &[
                ("#known", 1_000, Some("abc")),
                ("#old", 1_797_640_000_000, None),
                ("bob", 5, Some("b1")),
            ],
            &["bob"],
        );
        feed(&mut s, ":me!m@h JOIN #known");
        feed(&mut s, ":me!m@h JOIN #new");
        feed(&mut s, ":me!m@h JOIN #old");
        let out: Vec<String> = sent(&mut s)
            .into_iter()
            .filter(|l| l.starts_with("CHATHISTORY"))
            .collect();
        assert_eq!(
            out,
            [
                "CHATHISTORY AFTER #known msgid=abc 100",
                "CHATHISTORY LATEST #new * 50",
                "CHATHISTORY AFTER #old timestamp=2026-12-19T00:26:40.000Z 100",
            ]
        );
        feed(&mut s, ":srv 376 me :End of MOTD");
        assert_eq!(sent(&mut s), ["CHATHISTORY AFTER bob msgid=b1 100"]);
        // Asked once per connection.
        feed(&mut s, ":me!m@h PART #known");
        feed(&mut s, ":me!m@h JOIN #known");
        assert!(sent(&mut s).iter().all(|l| !l.starts_with("CHATHISTORY")));
    }

    #[test]
    fn no_history_requests_without_the_cap() {
        let mut s = NetworkState::new(NetworkId(1), "me".into());
        feed(&mut s, ":me!m@h JOIN #rust");
        assert!(sent(&mut s).iter().all(|l| !l.starts_with("CHATHISTORY")));
    }

    #[test]
    fn replies_and_reactions() {
        let mut s = NetworkState::new(NetworkId(1), "me".into());
        let reply = feed(
            &mut s,
            "@msgid=r1;+draft/reply=p1 :bob!b@h PRIVMSG #rust :agreed",
        );
        assert_eq!(first_line(&reply).reply_to.as_deref(), Some("p1"));

        let ev = feed(
            &mut s,
            "@msgid=t1;+draft/reply=p1;+draft/react=👍 :bob!b@h TAGMSG #rust",
        );
        assert_eq!(
            ev,
            [CoreEvent::Reaction {
                network: NetworkId(1),
                buffer: "#rust".into(),
                msgid: "p1".into(),
                nick: "bob".into(),
                emoji: "👍".into(),
                remove: false,
                own: false,
                time: match &ev[0] {
                    CoreEvent::Reaction { time, .. } => *time,
                    _ => unreachable!(),
                },
            }]
        );
        // Taken back; in a private chat it belongs to the other person's buffer.
        let ev = feed(
            &mut s,
            "@+draft/reply=p2;+draft/unreact=🎉 :bob!b@h TAGMSG me",
        );
        assert!(
            matches!(&ev[..], [CoreEvent::Reaction { buffer, remove: true, own: false, .. }] if buffer == "bob")
        );
        // Our own (echoed) reaction to a private message goes in the target's buffer.
        let ev = feed(
            &mut s,
            "@+draft/reply=p3;+draft/react=👀 :me!m@h TAGMSG bob",
        );
        assert!(
            matches!(&ev[..], [CoreEvent::Reaction { buffer, own: true, .. }] if buffer == "bob")
        );
        // A repeat of an already seen msgid, or a TAGMSG that isn't a reaction, shows nothing.
        assert!(
            feed(
                &mut s,
                "@msgid=t1;+draft/reply=p1;+draft/react=👍 :bob!b@h TAGMSG #rust"
            )
            .is_empty()
        );
        assert!(
            matches!(
                &feed(&mut s, "@+typing=active :bob!b@h TAGMSG #rust")[..],
                [CoreEvent::Typing { .. }]
            ),
            "typing isn't a reaction"
        );
        assert!(
            feed(&mut s, "@+draft/react=👍 :bob!b@h TAGMSG #rust").is_empty(),
            "needs a message to react to"
        );
    }

    #[test]
    fn multiline_limits() {
        let l = MultilineLimits::parse("max-bytes=4096,max-lines=100").unwrap();
        assert_eq!((l.max_bytes, l.max_lines), (4096, 100));
        assert_eq!(
            MultilineLimits::parse("max-bytes=40").unwrap().max_lines,
            40
        );
        assert!(
            MultilineLimits::parse("max-lines=5").is_none(),
            "max-bytes is required"
        );
        assert!(MultilineLimits::parse("max-bytes=0").is_none());

        let mut s = NetworkState::new(NetworkId(1), "me".into());
        s.handle(Event::CapValues(vec![(
            "draft/multiline".into(),
            "max-bytes=4096,max-lines=100".into(),
        )]));
        let ev = s.handle(Event::CapsEnabled(vec![
            "draft/multiline".into(),
            "message-tags".into(),
        ]));
        assert!(ev.iter().any(
            |e| matches!(e, CoreEvent::Features { multiline: Some(l), .. } if l.max_lines == 100)
        ));
    }

    fn bouncer_state(caps: &[&str], isupport: &str) -> NetworkState {
        let mut s = NetworkState::new(NetworkId(1), "me".into());
        s.handle(Event::CapsEnabled(
            caps.iter().map(|c| c.to_string()).collect(),
        ));
        feed(&mut s, &format!(":soju 005 me {isupport} :are supported"));
        s
    }

    #[test]
    fn bouncer_account_lists_its_networks() {
        let mut s = bouncer_state(
            &[
                "soju.im/bouncer-networks",
                "soju.im/bouncer-networks-notify",
            ],
            "CASEMAPPING=ascii",
        );
        assert!(!s.bouncer_account(), "only once registered");
        let end = feed(&mut s, ":soju 422 me :No MOTD");
        assert!(
            end.iter()
                .any(|e| matches!(e, CoreEvent::Features { bouncer: true, .. }))
        );
        assert!(
            sent(&mut s).is_empty(),
            "notifications send the list unasked"
        );

        feed(&mut s, "BATCH +1 soju.im/bouncer-networks");
        feed(
            &mut s,
            "@batch=1 BOUNCER NETWORK 42 name=Libera\\sChat;state=connected",
        );
        feed(&mut s, "@batch=1 BOUNCER NETWORK 43 host=irc.oftc.net");
        assert!(
            s.take_bouncer_updates().is_empty(),
            "nothing until the list ends"
        );
        feed(&mut s, "BATCH -1");
        assert_eq!(
            s.take_bouncer_updates(),
            [BouncerUpdate::List(vec![
                (
                    "42".into(),
                    vec![
                        ("name".into(), Some("Libera Chat".into())),
                        ("state".into(), Some("connected".into())),
                    ]
                ),
                (
                    "43".into(),
                    vec![("host".into(), Some("irc.oftc.net".into()))]
                ),
            ])]
        );

        let ev = feed(&mut s, "BOUNCER NETWORK 42 error;state=disconnected");
        assert!(lines(&ev).is_empty());
        feed(&mut s, "BOUNCER NETWORK 43 *");
        feed(&mut s, "BOUNCER ADDNETWORK 44"); // a reply: nothing to do
        assert_eq!(
            s.take_bouncer_updates(),
            [
                BouncerUpdate::Changed(
                    "42".into(),
                    vec![
                        ("error".into(), None),
                        ("state".into(), Some("disconnected".into())),
                    ]
                ),
                BouncerUpdate::Deleted("43".into()),
            ]
        );
    }

    #[test]
    fn bouncer_without_notify_asks_for_the_list() {
        let mut s = bouncer_state(&["soju.im/bouncer-networks"], "CASEMAPPING=ascii");
        feed(&mut s, ":soju 376 me :End of MOTD");
        assert_eq!(sent(&mut s), ["BOUNCER LISTNETWORKS"]);
    }

    #[test]
    fn bound_connections_are_not_accounts() {
        let mut s = bouncer_state(
            &[
                "soju.im/bouncer-networks",
                "soju.im/bouncer-networks-notify",
            ],
            "BOUNCER_NETID=42",
        );
        let end = feed(&mut s, ":soju 422 me :No MOTD");
        assert!(
            end.iter()
                .any(|e| matches!(e, CoreEvent::Features { bouncer: false, .. }))
        );
        feed(&mut s, "BOUNCER NETWORK 42 state=connected");
        assert!(s.take_bouncer_updates().is_empty());
        // Nor is a server without the cap.
        let mut plain = NetworkState::new(NetworkId(1), "me".into());
        feed(&mut plain, "BOUNCER NETWORK 1 name=x");
        assert!(plain.take_bouncer_updates().is_empty());
    }

    #[test]
    fn multiline_batches_become_one_message() {
        let mut s = NetworkState::new(NetworkId(1), "me".into());
        assert!(feed(&mut s, "@msgid=ml1;time=2026-12-18T20:00:00.000Z;+draft/reply=p1 :bob!b@h BATCH +m draft/multiline #rust").is_empty());
        assert!(feed(&mut s, "@batch=m :bob!b@h PRIVMSG #rust :first line").is_empty());
        assert!(feed(&mut s, "@batch=m :bob!b@h PRIVMSG #rust :").is_empty());
        assert!(
            feed(
                &mut s,
                "@batch=m :bob!b@h PRIVMSG #rust :a long line that was "
            )
            .is_empty()
        );
        assert!(
            feed(
                &mut s,
                "@batch=m;draft/multiline-concat :bob!b@h PRIVMSG #rust :split in two, me"
            )
            .is_empty()
        );
        let ev = feed(&mut s, ":bob!b@h BATCH -m");
        let l = first_line(&ev);
        assert_eq!(
            l.text,
            "first line\n\na long line that was split in two, me"
        );
        assert_eq!(
            (l.buffer.as_str(), l.nick.as_deref()),
            ("#rust", Some("bob"))
        );
        assert_eq!(l.msgid.as_deref(), Some("ml1"));
        assert_eq!(l.reply_to.as_deref(), Some("p1"));
        assert_eq!(l.time, 1_797_624_000_000);
        assert!(l.highlight, "a mention anywhere in it counts");
        // The same msgid again (say, from history) isn't shown twice.
        feed(&mut s, "@msgid=ml1 :bob!b@h BATCH +n draft/multiline #rust");
        feed(&mut s, "@batch=n :bob!b@h PRIVMSG #rust :first line");
        assert!(feed(&mut s, ":bob!b@h BATCH -n").is_empty());

        // Inside chat history, it's history.
        s.handle(Event::CapsEnabled(vec![
            "draft/chathistory".into(),
            "batch".into(),
        ]));
        feed(&mut s, ":srv BATCH +h chathistory #rust");
        feed(
            &mut s,
            "@batch=h;msgid=ml2 :carol!c@h BATCH +x draft/multiline #rust",
        );
        feed(&mut s, "@batch=x :carol!c@h PRIVMSG #rust :one");
        feed(&mut s, "@batch=x :carol!c@h PRIVMSG #rust :two");
        let ev = feed(&mut s, "@batch=h :carol!c@h BATCH -x");
        assert!(first_line(&ev).history && first_line(&ev).text == "one\ntwo");
        feed(&mut s, ":srv BATCH -h");
        // An empty batch shows nothing.
        feed(&mut s, ":bob!b@h BATCH +e draft/multiline #rust");
        assert!(feed(&mut s, ":bob!b@h BATCH -e").is_empty());
    }

    #[test]
    fn redaction() {
        let mut s = NetworkState::new(NetworkId(1), "me".into());
        let ev = feed(&mut s, ":bob!b@h REDACT #rust m1 :oops, wrong channel");
        assert_eq!(
            ev,
            [CoreEvent::Redacted {
                network: NetworkId(1),
                buffer: "#rust".into(),
                msgid: "m1".into(),
                by: "bob".into(),
                reason: Some("oops, wrong channel".into()),
            }]
        );
        // In a private chat: the other person's conversation; no reason.
        let ev = feed(&mut s, ":bob!b@h REDACT me m2");
        assert!(
            matches!(&ev[..], [CoreEvent::Redacted { buffer, reason: None, .. }] if buffer == "bob")
        );
        // Our own, echoed: the conversation we sent it to.
        let ev = feed(&mut s, ":me!m@h REDACT bob m3");
        assert!(matches!(&ev[..], [CoreEvent::Redacted { buffer, .. }] if buffer == "bob"));
        assert!(feed(&mut s, ":bob!b@h REDACT #rust").is_empty(), "no msgid");

        let ev = feed(
            &mut s,
            ":srv FAIL REDACT REDACT_FORBIDDEN #rust m9 :You may only delete your own messages",
        );
        assert_eq!(
            ev,
            [CoreEvent::RedactFailed {
                network: NetworkId(1),
                buffer: "#rust".into(),
                msgid: "m9".into(),
                reason: "You may only delete your own messages".into(),
            }]
        );
        // Other FAILs still go to the server buffer.
        let ev = feed(&mut s, ":srv FAIL REDACT UNKNOWN_ERROR :Something broke");
        assert!(matches!(first_line(&ev).kind, LineKind::Error));

        let ev = s.handle(Event::CapsEnabled(vec!["draft/message-redaction".into()]));
        assert!(ev.iter().any(|e| matches!(
            e,
            CoreEvent::Features {
                redaction: true,
                replies: false,
                ..
            }
        )));
    }

    #[test]
    fn typing_notifications() {
        let mut s = NetworkState::new(NetworkId(1), "me".into());
        let typing = |buffer: &str, nick: &str, state| CoreEvent::Typing {
            network: NetworkId(1),
            buffer: buffer.into(),
            nick: nick.into(),
            state,
        };
        assert_eq!(
            feed(&mut s, "@+typing=active :bob!b@h TAGMSG #rust"),
            [typing("#rust", "bob", TypingState::Active)]
        );
        assert_eq!(
            feed(&mut s, "@+typing=paused :bob!b@h TAGMSG me"),
            [typing("bob", "bob", TypingState::Paused)]
        );
        assert_eq!(
            feed(&mut s, "@+typing=done :bob!b@h TAGMSG #rust"),
            [typing("#rust", "bob", TypingState::Done)]
        );
        assert!(
            feed(&mut s, "@+typing=sleeping :bob!b@h TAGMSG #rust").is_empty(),
            "unknown state"
        );
        assert!(
            feed(&mut s, "@+typing=active :me!m@h TAGMSG #rust").is_empty(),
            "our own echo"
        );
        assert!(
            feed(&mut s, "@+typing=active :irc.example.com TAGMSG #rust").is_empty(),
            "not from a user"
        );

        // Typing in a history batch is long over.
        s.handle(Event::CapsEnabled(vec![
            "draft/chathistory".into(),
            "batch".into(),
        ]));
        feed(&mut s, ":srv BATCH +h chathistory #rust");
        assert!(feed(&mut s, "@batch=h;+typing=active :bob!b@h TAGMSG #rust").is_empty());
        feed(&mut s, ":srv BATCH -h");
    }

    #[test]
    fn replies_and_reactions_need_client_tags() {
        let features = |s: &NetworkState| match s.features() {
            CoreEvent::Features {
                replies, reactions, ..
            } => (replies, reactions),
            _ => unreachable!(),
        };
        let mut s = NetworkState::new(NetworkId(1), "me".into());
        assert_eq!(features(&s), (false, false), "no message-tags");
        let ev = s.handle(Event::CapsEnabled(vec!["message-tags".into()]));
        assert!(ev.iter().any(|e| matches!(
            e,
            CoreEvent::Features {
                replies: true,
                reactions: true,
                ..
            }
        )));
        feed(
            &mut s,
            ":srv 005 me CLIENTTAGDENY=*,-draft/reply :are supported",
        );
        assert_eq!(features(&s), (true, false));
        feed(
            &mut s,
            ":srv 005 me CLIENTTAGDENY=draft/react :are supported",
        );
        assert_eq!(features(&s), (true, false));
        feed(&mut s, ":srv 005 me CLIENTTAGDENY=typing :are supported");
        assert_eq!(features(&s), (true, true));
        let end = feed(&mut s, ":srv 376 me :End of MOTD");
        assert!(
            end.iter().any(|e| matches!(e, CoreEvent::Features { .. })),
            "announced after registering"
        );
    }

    #[test]
    fn read_markers_from_the_server() {
        let mut s = NetworkState::new(NetworkId(1), "me".into());
        let ev = feed(
            &mut s,
            ":srv MARKREAD #rust timestamp=2026-12-18T20:00:01.000Z",
        );
        assert_eq!(
            ev,
            [CoreEvent::ReadMarker {
                network: NetworkId(1),
                buffer: "#rust".into(),
                time: 1_797_624_001_000
            }]
        );
        let ev = feed(&mut s, ":srv MARKREAD bob *");
        assert_eq!(
            ev,
            [CoreEvent::ReadMarker {
                network: NetworkId(1),
                buffer: "bob".into(),
                time: 0
            }]
        );
        assert_eq!(iso_time(1_797_624_001_000), "2026-12-18T20:00:01.000Z");
    }

    #[test]
    fn resumes_from_server_msgids_not_local_lines() {
        let mut s = with_chathistory(&[], &[]);
        feed(&mut s, ":me!m@h JOIN #rust");
        feed(
            &mut s,
            "@msgid=m9;time=2026-12-18T20:00:00.000Z :bob!b@h PRIVMSG #rust :hi",
        );
        // Our own quit has no msgid and our clock's time; it mustn't become the anchor.
        feed(&mut s, ":me!m@h QUIT :bye");
        assert_eq!(s.resume["#rust"].msgid.as_deref(), Some("m9"));
    }

    #[test]
    fn older_history_requests_and_their_end() {
        assert_eq!(
            older_request("#rust", Some("m9"), Some(1), 100).to_string(),
            "CHATHISTORY BEFORE #rust msgid=m9 100"
        );
        assert_eq!(
            older_request("#rust", None, Some(0), 50).to_string(),
            "CHATHISTORY BEFORE #rust timestamp=1970-01-01T00:00:00.000Z 50"
        );
        assert_eq!(
            older_request("bob", None, None, 50).to_string(),
            "CHATHISTORY LATEST bob * 50"
        );

        let mut s = with_chathistory(&[], &[]);
        feed(&mut s, ":srv BATCH +h1 chathistory #rust");
        feed(&mut s, "@batch=h1;msgid=o1 :alice!a@h PRIVMSG #rust :one");
        feed(&mut s, "@batch=h1;msgid=o1 :alice!a@h PRIVMSG #rust :one"); // a repeat still counts
        feed(&mut s, "@batch=h1 :dave!d@h JOIN #rust"); // so do events
        // A multiline message inside counts once.
        feed(&mut s, "@batch=h1;msgid=ml BATCH +ml draft/multiline #rust");
        feed(&mut s, "@batch=ml :alice!a@h PRIVMSG #rust :a");
        feed(&mut s, "@batch=ml :alice!a@h PRIVMSG #rust :b");
        feed(&mut s, ":srv BATCH -ml");
        assert!(s.take_history_ends().is_empty(), "not until it ends");
        feed(&mut s, ":srv BATCH -h1");
        feed(&mut s, ":srv BATCH +h2 chathistory bob");
        feed(&mut s, ":srv BATCH -h2");
        let ev = feed(
            &mut s,
            ":srv FAIL CHATHISTORY INVALID_TARGET BEFORE #nope :No such channel",
        );
        assert_eq!(lines(&ev).len(), 1, "the failure is still shown");
        assert_eq!(
            s.take_history_ends(),
            [
                ("#rust".to_owned(), 4),
                ("bob".to_owned(), 0),
                ("#nope".to_owned(), 0)
            ]
        );
    }

    #[test]
    fn history_batches_are_marked_and_deduplicated() {
        let mut s = with_chathistory(&[], &[]);
        feed(&mut s, ":me!m@h JOIN #rust");
        sent(&mut s);
        // A live message arrives before the history reply that also contains it.
        let live = feed(
            &mut s,
            "@msgid=m2;time=2026-12-18T20:00:02.000Z :bob!b@h PRIVMSG #rust :live one",
        );
        assert!(!first_line(&live).history);

        feed(&mut s, ":srv BATCH +h1 chathistory #rust");
        let old = feed(
            &mut s,
            "@batch=h1;msgid=m1;time=2026-12-18T20:00:01.000Z :alice!a@h PRIVMSG #rust :earlier, me",
        );
        let dup = feed(
            &mut s,
            "@batch=h1;msgid=m2;time=2026-12-18T20:00:02.000Z :bob!b@h PRIVMSG #rust :live one",
        );
        let ctcp = feed(
            &mut s,
            "@batch=h1;msgid=m3 :carol!c@h PRIVMSG me :\x01VERSION\x01",
        );
        let join = feed(&mut s, "@batch=h1 :dave!d@h JOIN #rust");
        feed(&mut s, ":srv BATCH -h1");

        let l = first_line(&old);
        assert!(
            l.history && l.highlight,
            "history keeps highlights (for unread), marked as history"
        );
        assert_eq!(l.time, 1_797_624_001_000);
        assert!(dup.is_empty(), "a msgid already shown live isn't repeated");
        assert!(
            ctcp.is_empty() && sent(&mut s).is_empty(),
            "old CTCP requests are neither shown nor answered"
        );
        assert!(join.is_empty(), "only messages are replayed");

        // After the batch, messages are live again.
        let after = feed(&mut s, "@msgid=m4 :bob!b@h PRIVMSG #rust :now");
        assert!(!first_line(&after).history);
    }

    #[test]
    fn monitor_after_motd_and_presence() {
        let mut s = NetworkState::new(NetworkId(1), "me".into())
            .with_monitor(vec!["alice".into(), "bob".into()]);
        feed(&mut s, ":srv 005 me MONITOR=100 :are supported");
        assert!(
            s.take_outgoing().is_empty(),
            "waits for the end of the MOTD"
        );
        feed(&mut s, ":srv 376 me :End of MOTD");
        let out: Vec<String> = s.take_outgoing().iter().map(|m| m.to_string()).collect();
        assert_eq!(out, ["MONITOR + alice,bob"]);
        feed(&mut s, ":srv 422 me :No MOTD");
        assert!(s.take_outgoing().is_empty(), "sent once");

        let ev = feed(&mut s, ":srv 730 me :alice!a@host,bob!b@host");
        let presence: Vec<(String, bool)> = ev
            .iter()
            .filter_map(|e| match e {
                CoreEvent::Presence { nick, online, .. } => Some((nick.clone(), *online)),
                _ => None,
            })
            .collect();
        assert_eq!(presence, [("alice".into(), true), ("bob".into(), true)]);
        let ev = feed(&mut s, ":srv 731 me :alice");
        assert!(
            ev.iter()
                .any(|e| matches!(e, CoreEvent::Presence { online: false, .. }))
        );
    }

    #[test]
    fn monitor_unsupported_says_so() {
        let mut s = NetworkState::new(NetworkId(1), "me".into()).with_monitor(vec!["alice".into()]);
        let ev = feed(&mut s, ":srv 422 me :No MOTD");
        assert!(s.take_outgoing().is_empty());
        assert!(
            lines(&ev)
                .iter()
                .any(|(_, _, t)| t.contains("doesn't support MONITOR"))
        );
    }

    #[test]
    fn monitor_commands_split() {
        let nicks: Vec<String> = (0..100).map(|i| format!("nickname{i:03}")).collect();
        let cmds = monitor_commands('+', &nicks);
        assert!(cmds.len() > 1);
        assert!(cmds.iter().all(|m| m.to_string().len() < 450));
        let total: usize = cmds.iter().map(|m| m.params[1].split(',').count()).sum();
        assert_eq!(total, 100);
    }

    #[test]
    fn highlight_words_match_whole_words() {
        assert!(contains_word("I like Pineapple!", "pineapple"));
        assert!(contains_word("\x02rust\x02 is fun", "rust"));
        assert!(contains_word("ask the release team", "release team"));
        assert!(!contains_word("pineapples", "pineapple"));
        assert!(!contains_word("trusty", "rust"));
        assert!(contains_word("ping @ops now", "@ops"));
        assert!(contains_word("Ünïcode café", "café"));
        assert!(!contains_word("anything", " "));
    }

    fn joined_state() -> NetworkState {
        let mut s = NetworkState::new(NetworkId(1), "me".into());
        feed(
            &mut s,
            ":srv 005 me PREFIX=(ov)@+ CHANMODES=beI,k,l,imnst WHOX :are supported",
        );
        feed(&mut s, ":me!m@h JOIN #rust");
        feed(&mut s, ":srv 353 me = #rust :me +zed @Alice bob!b@h");
        feed(&mut s, ":srv 366 me #rust :End of /NAMES list");
        s
    }

    #[test]
    fn routes_messages_to_buffers() {
        let mut s = NetworkState::new(NetworkId(1), "me".into());
        let ev = feed(
            &mut s,
            "@time=2026-12-18T10:00:00.000Z :bob!b@h PRIVMSG #rust :\x02hi\x02 all",
        );
        assert_eq!(lines(&ev), [("#rust", LineKind::Message, "\x02hi\x02 all")]);
        assert_eq!(first_line(&ev).time, 1_797_588_000_000);

        let ev = feed(&mut s, ":bob!b@h PRIVMSG me :psst");
        assert_eq!(lines(&ev)[0].0, "bob");
        let ev = feed(&mut s, ":me!m@h PRIVMSG bob :reply");
        assert_eq!(lines(&ev)[0].0, "bob");
        let ev = feed(
            &mut s,
            ":irc.example.net NOTICE * :Looking up your hostname",
        );
        assert_eq!(lines(&ev)[0].0, SERVER_BUFFER);
        let ev = feed(&mut s, ":bob!b@h PRIVMSG #rust :\x01ACTION waves\x01");
        assert_eq!(lines(&ev), [("#rust", LineKind::Action, "waves")]);
        let ev = feed(&mut s, ":bob!b@h NOTICE @#rust :ops only");
        assert_eq!(lines(&ev)[0].0, "#rust");
    }

    #[test]
    fn highlights() {
        let mut s = NetworkState::new(NetworkId(1), "Me[x]".into());
        let hl = |s: &mut NetworkState, line: &str| first_line(&feed(s, line)).highlight;
        assert!(hl(&mut s, ":bob!b@h PRIVMSG #c :hey me{x}, look")); // rfc1459 casemapping
        assert!(hl(&mut s, ":bob!b@h PRIVMSG #c :\x02me[x]\x02: hi"));
        assert!(!hl(&mut s, ":bob!b@h PRIVMSG #c :someme[x]"));
        assert!(!hl(&mut s, ":bob!b@h PRIVMSG #c :hello all"));
        assert!(hl(&mut s, ":bob!b@h PRIVMSG Me[x] :private")); // queries always
        assert!(!hl(
            &mut s,
            ":Me[x]!m@h PRIVMSG #c :me[x] talking about myself"
        ));
        assert!(!hl(&mut s, ":srv.example NOTICE Me[x] :server notice"));
    }

    #[test]
    fn tracks_channel_members_and_sends_who() {
        let mut s = NetworkState::new(NetworkId(1), "me".into());
        feed(&mut s, ":srv 005 me PREFIX=(ov)@+ WHOX :are supported");
        let ev = feed(&mut s, ":me!m@h JOIN #rust");
        assert!(ev.contains(&CoreEvent::Joined {
            network: NetworkId(1),
            channel: "#rust".into()
        }));
        assert_eq!(
            s.take_outgoing(),
            [Message::new("WHO", ["#rust", "%tcnfa,42"])]
        );

        feed(&mut s, ":srv 353 me = #rust :me +zed @Alice bob!b@h");
        let ev = feed(&mut s, ":srv 366 me #rust :End of /NAMES list");
        assert_eq!(users(&ev).unwrap(), ["@Alice", "+zed", "bob", "me"]);

        // WHOX replies fill in away/account and aren't shown.
        let ev = feed(&mut s, ":srv 354 me 42 #rust bob G bobacct");
        assert!(lines(&ev).is_empty());
        let ev = feed(&mut s, ":srv 315 me #rust :End of WHO list");
        assert!(lines(&ev).is_empty());
        assert_eq!(users(&ev).unwrap(), ["@Alice", "+zed", "bob (away)", "me"]);

        let ev = feed(&mut s, ":carol!c@h JOIN #rust carolacct :Carol");
        assert!(users(&ev).unwrap().contains(&"carol".to_string()));
        let ev = feed(&mut s, ":bob!b@h NICK robert");
        assert_eq!(lines(&ev)[0].2, "bob is now known as robert");
        let ev = feed(&mut s, ":robert!b@h QUIT :bye");
        assert_eq!(users(&ev).unwrap(), ["@Alice", "+zed", "carol", "me"]);
        let ev = feed(&mut s, ":Alice!a@h KICK #rust carol :spam");
        assert_eq!(users(&ev).unwrap(), ["@Alice", "+zed", "me"]);

        let ev = feed(&mut s, ":me!m@h PART #rust");
        assert!(ev.contains(&CoreEvent::Parted {
            network: NetworkId(1),
            channel: "#rust".into()
        }));
        assert!(s.channels.is_empty());
    }

    #[test]
    fn mode_changes_update_prefixes() {
        let mut s = joined_state();
        let ev = feed(&mut s, ":Alice!a@h MODE #rust +ov-v+l bob bob zed 50");
        assert_eq!(users(&ev).unwrap(), ["@Alice", "@+bob", "me", "zed"]);
        assert_eq!(
            lines(&ev),
            [(
                "#rust",
                LineKind::Mode,
                "Alice sets mode +ov-v+l bob bob zed 50"
            )]
        );
        let ev = feed(&mut s, ":Alice!a@h MODE #rust -o bob");
        assert_eq!(users(&ev).unwrap(), ["@Alice", "+bob", "me", "zed"]);
    }

    #[test]
    fn away_and_account_notify() {
        let mut s = joined_state();
        let ev = feed(&mut s, ":bob!b@h AWAY :lunch");
        assert!(users(&ev).unwrap().contains(&"bob (away)".to_string()));
        assert!(lines(&ev).is_empty());
        let ev = feed(&mut s, ":bob!b@h AWAY");
        assert!(users(&ev).unwrap().contains(&"bob".to_string()));
        feed(&mut s, ":bob!b@h ACCOUNT bobby");
        let acct = s.channels["#rust"].users["bob"].account.clone();
        assert_eq!(acct.as_deref(), Some("bobby"));
    }

    #[test]
    fn casemapping_is_used_for_keys() {
        let mut s = NetworkState::new(NetworkId(1), "me".into());
        feed(&mut s, ":srv 005 me CASEMAPPING=rfc1459 :are supported");
        feed(&mut s, ":me!m@h JOIN #Chan[1]");
        let ev = feed(&mut s, ":me!m@h PART #chan{1}");
        assert!(ev.contains(&CoreEvent::Parted {
            network: NetworkId(1),
            channel: "#Chan[1]".into()
        }));
    }

    #[test]
    fn invites_standard_replies_and_ctcp() {
        let mut s = NetworkState::new(NetworkId(1), "me".into());
        let ev = feed(&mut s, ":bob!b@h INVITE me #secret");
        assert_eq!(
            lines(&ev),
            [(
                SERVER_BUFFER,
                LineKind::Invite,
                "bob invited you to #secret"
            )]
        );
        assert!(first_line(&ev).highlight);

        let ev = feed(&mut s, ":srv FAIL JOIN CHANNEL_FULL #c :Channel is full");
        assert_eq!(
            lines(&ev),
            [(SERVER_BUFFER, LineKind::Error, "JOIN: Channel is full")]
        );

        feed(&mut s, ":bob!b@h PRIVMSG me :\x01VERSION\x01");
        let out = s.take_outgoing();
        assert_eq!(out[0].command, "NOTICE");
        assert!(out[0].params[1].starts_with("\x01VERSION ircx"));
    }

    #[test]
    fn own_away_replies_become_events() {
        let mut s = NetworkState::new(NetworkId(1), "me".into());
        let ev = feed(&mut s, ":srv 306 me :You have been marked as being away");
        assert!(lines(&ev).is_empty(), "the core decides whether to show it");
        assert!(matches!(
            &ev[..],
            [CoreEvent::OwnAway { away: true, text, .. }] if text == "You have been marked as being away"
        ));
        let ev = feed(
            &mut s,
            ":srv 305 me :You are no longer marked as being away",
        );
        assert!(matches!(&ev[..], [CoreEvent::OwnAway { away: false, .. }]));
    }

    #[test]
    fn numerics_go_to_server_buffer() {
        let mut s = NetworkState::new(NetworkId(1), "me".into());
        let ev = feed(&mut s, ":srv 372 me :- Welcome to the MOTD");
        assert_eq!(
            lines(&ev),
            [(SERVER_BUFFER, LineKind::Server, "- Welcome to the MOTD")]
        );
        let ev = feed(&mut s, ":srv 401 me nobody :No such nick");
        assert_eq!(
            lines(&ev),
            [(SERVER_BUFFER, LineKind::Error, "nobody No such nick")]
        );
    }

    #[test]
    fn events_serialize_for_the_ui() {
        let ev = CoreEvent::Status {
            network: NetworkId(3),
            status: Status::Reconnecting {
                attempt: 2,
                delay_ms: 2000,
            },
        };
        let json = serde_json::to_string(&ev).unwrap();
        assert_eq!(
            json,
            r#"{"type":"status","network":3,"status":{"state":"reconnecting","attempt":2,"delayMs":2000}}"#
        );
    }
}
