//! Parsing channel `MODE` changes.

use crate::isupport::ISupport;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ModeChange {
    pub add: bool,
    pub mode: char,
    pub arg: Option<String>,
}

/// Parses `+o-v alice bob`, given as the params after the channel name.
///
/// Which modes take an argument comes from `PREFIX` and `CHANMODES`:
/// type A (lists) and B always take one, type C only when set, type D never.
pub fn parse_channel_modes(params: &[String], isupport: &ISupport) -> Vec<ModeChange> {
    let Some((modestring, args)) = params.split_first() else {
        return Vec::new();
    };
    let (prefix_modes, _) = isupport.prefix();
    let [a, b, c, _d] = isupport.chanmodes();
    let mut args = args.iter();
    let mut add = true;
    let mut out = Vec::new();
    for mode in modestring.chars() {
        match mode {
            '+' => add = true,
            '-' => add = false,
            _ => {
                let takes_arg = prefix_modes.contains(mode)
                    || a.contains(mode)
                    || b.contains(mode)
                    || (add && c.contains(mode));
                let arg = if takes_arg {
                    args.next().cloned()
                } else {
                    None
                };
                out.push(ModeChange { add, mode, arg });
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Message;

    fn params(s: &str) -> Vec<String> {
        s.split(' ').map(str::to_owned).collect()
    }

    #[test]
    fn mixed_modes() {
        let mut is = ISupport::default();
        is.apply(&Message::parse(":s 005 me PREFIX=(qov)~@+ CHANMODES=beI,k,l,imnst :ok").unwrap());
        let changes = parse_channel_modes(&params("+ol-v+bm-l alice 10 bob *!*@spam"), &is);
        // Args are consumed in order: o→alice, +l→10, v→bob, b→mask; -l takes none.
        let expect = [
            ModeChange {
                add: true,
                mode: 'o',
                arg: Some("alice".into()),
            },
            ModeChange {
                add: true,
                mode: 'l',
                arg: Some("10".into()),
            },
            ModeChange {
                add: false,
                mode: 'v',
                arg: Some("bob".into()),
            },
            ModeChange {
                add: true,
                mode: 'b',
                arg: Some("*!*@spam".into()),
            },
            ModeChange {
                add: true,
                mode: 'm',
                arg: None,
            },
            ModeChange {
                add: false,
                mode: 'l',
                arg: None,
            },
        ];
        assert_eq!(changes, expect);
    }

    #[test]
    fn defaults_without_isupport() {
        let changes = parse_channel_modes(&params("+kv secret bob"), &ISupport::default());
        assert_eq!(changes[0].arg.as_deref(), Some("secret"));
        assert_eq!(changes[1].arg.as_deref(), Some("bob"));
    }
}
