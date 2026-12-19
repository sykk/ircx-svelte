//! Turns what the user typed into an action.

/// What a line of user input asks for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Action {
    /// Plain text to send to the current buffer.
    Say(String),
    /// `/me waves`
    Me(String),
    Join {
        channel: String,
        key: Option<String>,
    },
    /// `/part [#chan] [reason]`; no channel means the current buffer.
    Part {
        channel: Option<String>,
        reason: Option<String>,
    },
    /// `/msg target text`
    Msg {
        target: String,
        text: String,
    },
    Notice {
        target: String,
        text: String,
    },
    Nick(String),
    Topic {
        channel: Option<String>,
        topic: Option<String>,
    },
    /// `/quit` or `/disconnect`: disconnect and don't reconnect.
    Quit(Option<String>),
    /// `/query nick [text]`: open a private buffer, optionally sending text.
    Query {
        target: String,
        text: Option<String>,
    },
    /// `/close`: leave the channel (if joined) and close the buffer.
    Close,
    /// `/connect`: connect (or reconnect) this network.
    Connect,
    /// `/monitor +nick,nick` / `-nick` (or `add`/`del`): change the watch list.
    Monitor {
        add: bool,
        nicks: Vec<String>,
    },
    /// `/away [reason]`: away with a reason, or back without one.
    Away(Option<String>),
    /// `/monitor` alone: show the watch list.
    MonitorList,
    /// `/raw` or `/quote`: send the line as-is.
    Raw(String),
    /// Anything else. The core sends it as a raw command, so `/whois x` works.
    Unknown {
        command: String,
        args: String,
    },
}

#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum InputError {
    #[error("/{0} needs more arguments")]
    MissingArgument(&'static str),
}

/// Parses one line. Lines starting with `//` send the text with one `/` removed.
pub fn parse(line: &str) -> Result<Action, InputError> {
    let Some(rest) = line.strip_prefix('/') else {
        return Ok(Action::Say(line.to_owned()));
    };
    if rest.starts_with('/') {
        return Ok(Action::Say(rest.to_owned()));
    }
    let (cmd, args) = split_word(rest);
    let cmd = cmd.to_ascii_lowercase();
    let need = |name: &'static str, v: &str| {
        if v.is_empty() {
            Err(InputError::MissingArgument(name))
        } else {
            Ok(v.to_owned())
        }
    };
    Ok(match cmd.as_str() {
        "me" => Action::Me(args.to_owned()),
        "join" | "j" => {
            let (channel, key) = split_word(args);
            Action::Join {
                channel: need("join", channel)?,
                key: non_empty(key),
            }
        }
        "part" | "leave" => {
            let (first, rest) = split_word(args);
            if first.starts_with(['#', '&']) {
                Action::Part {
                    channel: Some(first.to_owned()),
                    reason: non_empty(rest),
                }
            } else {
                Action::Part {
                    channel: None,
                    reason: non_empty(args),
                }
            }
        }
        "msg" => {
            let (target, text) = split_word(args);
            Action::Msg {
                target: need("msg", target)?,
                text: need("msg", text)?,
            }
        }
        "query" | "q" => {
            let (target, text) = split_word(args);
            Action::Query {
                target: need("query", target)?,
                text: non_empty(text),
            }
        }
        "close" => Action::Close,
        "monitor" | "watch" => {
            let (first, rest) = split_word(args);
            let (add, list) = match first {
                "" | "l" | "list" | "s" | "status" => return Ok(Action::MonitorList),
                "add" | "+" => (true, rest.to_owned()),
                "del" | "remove" | "rm" | "-" => (false, rest.to_owned()),
                _ if first.starts_with('-') => (false, args[1..].to_owned()),
                _ => (true, args.trim_start_matches('+').to_owned()),
            };
            let nicks: Vec<String> = list
                .split([',', ' '])
                .filter(|n| !n.is_empty())
                .map(str::to_owned)
                .collect();
            if nicks.is_empty() {
                return Err(InputError::MissingArgument("monitor"));
            }
            Action::Monitor { add, nicks }
        }
        "connect" | "reconnect" => Action::Connect,
        "notice" => {
            let (target, text) = split_word(args);
            Action::Notice {
                target: need("notice", target)?,
                text: need("notice", text)?,
            }
        }
        "nick" => Action::Nick(need("nick", args.trim())?),
        "topic" => {
            let (first, rest) = split_word(args);
            if first.starts_with(['#', '&']) {
                Action::Topic {
                    channel: Some(first.to_owned()),
                    topic: non_empty(rest),
                }
            } else {
                Action::Topic {
                    channel: None,
                    topic: non_empty(args),
                }
            }
        }
        "quit" | "disconnect" => Action::Quit(non_empty(args)),
        "away" => Action::Away(non_empty(args)),
        "back" => Action::Away(None),
        "raw" | "quote" => Action::Raw(need("raw", args)?),
        _ => Action::Unknown {
            command: cmd,
            args: args.to_owned(),
        },
    })
}

fn split_word(s: &str) -> (&str, &str) {
    let s = s.trim_start();
    match s.split_once(' ') {
        Some((a, b)) => (a, b.trim_start()),
        None => (s, ""),
    }
}

fn non_empty(s: &str) -> Option<String> {
    let s = s.trim();
    (!s.is_empty()).then(|| s.to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn commands() {
        assert_eq!(parse("hello").unwrap(), Action::Say("hello".into()));
        assert_eq!(parse("//slash").unwrap(), Action::Say("/slash".into()));
        assert_eq!(parse("/me waves").unwrap(), Action::Me("waves".into()));
        assert_eq!(
            parse("/away  lunch ").unwrap(),
            Action::Away(Some("lunch".into()))
        );
        assert_eq!(parse("/away").unwrap(), Action::Away(None));
        assert_eq!(parse("/back").unwrap(), Action::Away(None));
        assert_eq!(
            parse("/join #a key").unwrap(),
            Action::Join {
                channel: "#a".into(),
                key: Some("key".into())
            }
        );
        assert_eq!(
            parse("/part bye all").unwrap(),
            Action::Part {
                channel: None,
                reason: Some("bye all".into())
            }
        );
        assert_eq!(
            parse("/PART #a bye").unwrap(),
            Action::Part {
                channel: Some("#a".into()),
                reason: Some("bye".into())
            }
        );
        assert_eq!(
            parse("/msg bob hi there").unwrap(),
            Action::Msg {
                target: "bob".into(),
                text: "hi there".into()
            }
        );
        assert_eq!(
            parse("/whois bob").unwrap(),
            Action::Unknown {
                command: "whois".into(),
                args: "bob".into()
            }
        );
        assert_eq!(parse("/join"), Err(InputError::MissingArgument("join")));
    }
}

#[cfg(test)]
mod more_tests {
    use super::*;

    #[test]
    fn monitor() {
        let add = |n: &[&str]| Action::Monitor {
            add: true,
            nicks: n.iter().map(|s| s.to_string()).collect(),
        };
        let del = |n: &[&str]| Action::Monitor {
            add: false,
            nicks: n.iter().map(|s| s.to_string()).collect(),
        };
        assert_eq!(parse("/monitor").unwrap(), Action::MonitorList);
        assert_eq!(parse("/monitor list").unwrap(), Action::MonitorList);
        assert_eq!(
            parse("/monitor +alice,bob").unwrap(),
            add(&["alice", "bob"])
        );
        assert_eq!(parse("/monitor alice bob").unwrap(), add(&["alice", "bob"]));
        assert_eq!(parse("/monitor add alice").unwrap(), add(&["alice"]));
        assert_eq!(parse("/monitor -alice").unwrap(), del(&["alice"]));
        assert_eq!(
            parse("/watch del alice,bob").unwrap(),
            del(&["alice", "bob"])
        );
        assert!(parse("/monitor +").is_err());
    }

    #[test]
    fn query_close_connect() {
        assert_eq!(
            parse("/query bob").unwrap(),
            Action::Query {
                target: "bob".into(),
                text: None
            }
        );
        assert_eq!(
            parse("/q bob hi").unwrap(),
            Action::Query {
                target: "bob".into(),
                text: Some("hi".into())
            }
        );
        assert_eq!(parse("/msg bob"), Err(InputError::MissingArgument("msg")));
        assert_eq!(parse("/close").unwrap(), Action::Close);
        assert_eq!(parse("/reconnect").unwrap(), Action::Connect);
    }
}
