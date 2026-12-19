//! soju bouncer networks (`soju.im/bouncer-networks`).
//!
//! A soju login added as a network is the *account*. Its connection isn't
//! bound to any one network, so soju lists the account's networks on it and
//! says when one is added, changed or deleted. Each becomes a network of its
//! own here, linked to the account by a [`BouncerLink`]: it connects with the
//! account's server and login and sends `BOUNCER BIND <netid>` while logging
//! in. Nothing here runs unless a server offers the capability.

use std::collections::{BTreeMap, HashMap, HashSet};

use irc_client::proto::{Message, Tags};
use serde::Deserialize;

use crate::events::CoreEvent;
use crate::settings::{BouncerLink, NetworkSettings};
use crate::{Core, CoreError, Net, NetworkId, Result};

/// Attributes from a `BOUNCER NETWORK` line; `None` means removed.
pub(crate) type Attrs = Vec<(String, Option<String>)>;

/// What the bouncer said about the account's networks.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum BouncerUpdate {
    /// The complete list (a `soju.im/bouncer-networks` batch).
    List(Vec<(String, Attrs)>),
    /// One network added, or changed (only the attributes that changed).
    Changed(String, Attrs),
    Deleted(String),
}

/// Attributes use the message-tag format: `name=Libera;tls=1;error`.
pub(crate) fn parse_attrs(raw: &str) -> Attrs {
    Tags::parse(raw)
        .iter()
        .map(|(k, v)| (k.to_owned(), v.map(str::to_owned)))
        .collect()
}

/// A network to add to the bouncer, or new values for one.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BouncerNetworkForm {
    #[serde(default)]
    pub name: String,
    pub host: String,
    /// The bouncer picks 6697 or 6667 (by `tls`) if left out.
    #[serde(default)]
    pub port: Option<u16>,
    pub tls: bool,
    #[serde(default)]
    pub nickname: Option<String>,
    #[serde(default)]
    pub realname: Option<String>,
    /// The upstream server's password. `None` leaves it as it is; empty
    /// removes it.
    #[serde(default)]
    pub pass: Option<String>,
}

impl BouncerNetworkForm {
    /// The attribute list for ADDNETWORK or CHANGENETWORK.
    fn attrs(&self, adding: bool) -> Result<String> {
        let host = self.host.trim();
        if host.is_empty() || host.contains(char::is_whitespace) {
            return Err(CoreError::Invalid("Enter a server address".into()));
        }
        if self.port == Some(0) {
            return Err(CoreError::Invalid(
                "Enter a port between 1 and 65535".into(),
            ));
        }
        let nickname = self.nickname.as_deref().map(str::trim).unwrap_or("");
        if nickname.contains([' ', ',', '*', '?', '!', '@'])
            || nickname.starts_with(['#', '&', ':', '$'])
        {
            return Err(CoreError::Invalid(
                "Enter a nickname without spaces or special characters like # , * ? ! @".into(),
            ));
        }
        let mut tags = Tags::new();
        let mut set = |key: &str, value: &str| {
            if !value.is_empty() {
                tags.insert(key, Some(value.to_owned()));
            } else if !adding {
                tags.insert(key, None); // clears it on the bouncer
            }
        };
        set("name", self.name.trim());
        set("host", host);
        if let Some(port) = self.port {
            set("port", &port.to_string());
        }
        set("tls", if self.tls { "1" } else { "0" });
        set("nickname", nickname);
        set(
            "realname",
            self.realname.as_deref().map(str::trim).unwrap_or(""),
        );
        if let Some(pass) = &self.pass {
            set("pass", pass);
        }
        Ok(tags.to_string())
    }
}

/// Applies attributes to what we know (`full` replaces it all).
fn merge(known: &mut BTreeMap<String, String>, attrs: Attrs, full: bool) {
    if full {
        known.clear();
    }
    for (k, v) in attrs {
        if k == "pass" {
            continue; // never kept here
        }
        match v.filter(|v| !v.is_empty()) {
            Some(v) => {
                known.insert(k, v);
            }
            None => {
                known.remove(&k);
            }
        }
    }
}

/// What the sidebar calls a bouncer network.
fn display_name(netid: &str, attrs: &BTreeMap<String, String>) -> String {
    attrs
        .get("name")
        .or_else(|| attrs.get("host"))
        .cloned()
        .unwrap_or_else(|| format!("Network {netid}"))
}

impl Core {
    /// The account's networks here, by their id on the bouncer.
    pub(crate) fn bouncer_networks(&self, account: NetworkId) -> HashMap<String, NetworkId> {
        self.nets()
            .iter()
            .filter_map(|(id, n)| {
                let link = n.settings.bouncer.as_ref()?;
                (link.account == account).then(|| (link.netid.clone(), *id))
            })
            .collect()
    }

    /// Creates, updates and removes networks to match the bouncer.
    pub(crate) async fn apply_bouncer(&self, account: NetworkId, update: BouncerUpdate) {
        // A bound connection never lists networks; ignore one that tries.
        if !self
            .with_net(account, |n| n.settings.bouncer.is_none())
            .unwrap_or(false)
        {
            return;
        }
        match update {
            BouncerUpdate::List(networks) => {
                let listed: HashSet<String> = networks.iter().map(|(id, _)| id.clone()).collect();
                for (netid, attrs) in networks {
                    self.upsert_bouncer_network(account, netid, attrs, true)
                        .await;
                }
                for (netid, id) in self.bouncer_networks(account) {
                    if !listed.contains(&netid) {
                        let _ = self.remove_local(id).await;
                    }
                }
            }
            BouncerUpdate::Changed(netid, attrs) => {
                self.upsert_bouncer_network(account, netid, attrs, false)
                    .await;
            }
            BouncerUpdate::Deleted(netid) => {
                if let Some(id) = self.bouncer_networks(account).get(&netid) {
                    let _ = self.remove_local(*id).await;
                }
            }
        }
    }

    async fn upsert_bouncer_network(
        &self,
        account: NetworkId,
        netid: String,
        attrs: Attrs,
        full: bool,
    ) {
        if let Some(id) = self.bouncer_networks(account).get(&netid).copied() {
            let changed = self
                .with_net(id, |n| {
                    let link = n.settings.bouncer.as_mut()?;
                    let before = link.attrs.clone();
                    merge(&mut link.attrs, attrs, full);
                    if link.attrs == before {
                        return Some(false);
                    }
                    n.settings.name = display_name(&link.netid, &link.attrs);
                    if let Some(nick) = link.attrs.get("nickname") {
                        n.settings.nick = nick.clone();
                    }
                    Some(true)
                })
                .ok()
                .flatten()
                .unwrap_or(false);
            if changed {
                if let Err(e) = self.save_settings(id) {
                    tracing::warn!(error = %e, "couldn't save a bouncer network");
                }
                if let Ok(info) = self.info(id).await {
                    self.emit(CoreEvent::NetworkUpdated { network: info });
                }
            }
            return;
        }

        // New: it connects through the account's server, so start from that.
        let Ok((login, account_online)) =
            self.with_net(account, |n| (n.settings.clone(), n.client.is_some()))
        else {
            return;
        };
        let mut known = BTreeMap::new();
        merge(&mut known, attrs, true);
        let nick = known.get("nickname").cloned().unwrap_or(login.nick.clone());
        let mut settings = NetworkSettings::new(login.host, login.port, login.tls, nick);
        settings.name = display_name(&netid, &known);
        settings.autoconnect = login.autoconnect;
        settings.bouncer = Some(BouncerLink {
            account,
            netid,
            attrs: known,
        });
        let id = match serde_json::to_string(&settings)
            .map_err(|e| CoreError::Internal(e.to_string()))
            .and_then(|json| Ok(self.inner.store.add_network(&json)?))
        {
            Ok(id) => NetworkId(id),
            Err(e) => {
                tracing::warn!(error = %e, "couldn't save a bouncer network");
                return;
            }
        };
        self.nets().insert(id, Net::new(settings));
        if let Ok(info) = self.info(id).await {
            self.emit(CoreEvent::NetworkUpdated { network: info });
        }
        if account_online {
            let _ = self.connect(id);
        }
    }

    /// The account's connection, if it can manage networks right now.
    fn bouncer_client(&self, account: NetworkId) -> Result<irc_client::Client> {
        let (client, bouncer) = self.with_net(account, |n| (n.client.clone(), n.bouncer))?;
        match client {
            Some(client) if bouncer => Ok(client),
            Some(_) => Err(CoreError::Invalid(
                "This server doesn't manage bouncer networks".into(),
            )),
            None => Err(CoreError::NotConnected),
        }
    }

    /// The account and id on the bouncer of one of its networks.
    fn bouncer_link(&self, network: NetworkId) -> Result<BouncerLink> {
        self.with_net(network, |n| n.settings.bouncer.clone())?
            .ok_or_else(|| CoreError::Invalid("This isn't a bouncer network".into()))
    }

    /// Asks the bouncer to add a network. It shows up here once the bouncer
    /// confirms; a refusal is shown in the account's server buffer.
    pub fn bouncer_add(&self, account: NetworkId, form: BouncerNetworkForm) -> Result<()> {
        let attrs = form.attrs(true)?;
        let client = self.bouncer_client(account)?;
        client
            .send(Message::new("BOUNCER", ["ADDNETWORK".to_owned(), attrs]))
            .map_err(|_| CoreError::NotConnected)
    }

    /// Asks the bouncer to change one of its networks.
    pub fn bouncer_update(&self, network: NetworkId, form: BouncerNetworkForm) -> Result<()> {
        let link = self.bouncer_link(network)?;
        let attrs = form.attrs(false)?;
        let client = self.bouncer_client(link.account)?;
        client
            .send(Message::new(
                "BOUNCER",
                ["CHANGENETWORK".to_owned(), link.netid, attrs],
            ))
            .map_err(|_| CoreError::NotConnected)
    }

    /// Asks the bouncer to delete one of its networks; it's removed here,
    /// history and all, once the bouncer confirms.
    pub fn bouncer_delete(&self, network: NetworkId) -> Result<()> {
        let link = self.bouncer_link(network)?;
        let client = self.bouncer_client(link.account)?;
        // The bouncer drops its connection; leave first rather than reconnect.
        self.disconnect(network, None)?;
        client
            .send(Message::new(
                "BOUNCER",
                ["DELNETWORK".to_owned(), link.netid],
            ))
            .map_err(|_| CoreError::NotConnected)
    }

    /// For a bouncer network: the network whose server and login it uses.
    pub(crate) fn login_for(
        &self,
        settings: &NetworkSettings,
    ) -> Option<(NetworkId, NetworkSettings)> {
        let link = settings.bouncer.as_ref()?;
        let login = self.with_net(link.account, |n| n.settings.clone()).ok()?;
        Some((link.account, login))
    }
}

/// Keeps what can't change from the form: the link to the account, and what
/// the bouncer says (only the bouncer changes those).
pub(crate) fn keep_link(old: &NetworkSettings, new: &mut NetworkSettings) {
    new.bouncer = old.bouncer.clone();
    if let Some(link) = &old.bouncer {
        new.name = display_name(&link.netid, &link.attrs);
        new.host = old.host.clone();
        new.port = old.port;
        new.tls = old.tls;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn attributes_parse_and_merge() {
        let attrs = parse_attrs("name=My\\sNet;tls=1;error;state=connected");
        assert_eq!(
            attrs,
            vec![
                ("name".into(), Some("My Net".into())),
                ("tls".into(), Some("1".into())),
                ("error".into(), None),
                ("state".into(), Some("connected".into())),
            ]
        );
        let mut known = BTreeMap::from([("error".to_owned(), "refused".to_owned())]);
        merge(&mut known, attrs, false);
        assert_eq!(known.get("name").map(String::as_str), Some("My Net"));
        assert!(!known.contains_key("error"), "a bare key removes it");
        merge(
            &mut known,
            vec![
                ("host".into(), Some("h".into())),
                ("pass".into(), Some("x".into())),
            ],
            true,
        );
        assert_eq!(
            known.len(),
            1,
            "a full list replaces, and the password isn't kept"
        );
        assert_eq!(display_name("7", &known), "h");
        assert_eq!(display_name("7", &BTreeMap::new()), "Network 7");
    }

    #[test]
    fn forms_become_attributes() {
        let mut form = BouncerNetworkForm {
            name: "Libera Chat".into(),
            host: " irc.libera.chat ".into(),
            port: None,
            tls: true,
            nickname: Some("me".into()),
            realname: None,
            pass: None,
        };
        assert_eq!(
            form.attrs(true).unwrap(),
            "name=Libera\\sChat;host=irc.libera.chat;tls=1;nickname=me"
        );
        // Changing: empty values are cleared; the password only when given.
        form.pass = Some(String::new());
        assert_eq!(
            form.attrs(false).unwrap(),
            "name=Libera\\sChat;host=irc.libera.chat;tls=1;nickname=me;realname;pass"
        );
        form.host = String::new();
        assert!(form.attrs(true).is_err());
        form.host = "h".into();
        form.nickname = Some("bad nick".into());
        assert!(form.attrs(true).is_err());
    }
}
