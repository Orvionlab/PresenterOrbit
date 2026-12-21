//! The sharing computer orders editor presence and routes Loro packets between matching objects.
use orbit_host::collaboration::Link;
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, VecDeque},
    rc::Weak,
};
use uuid::Uuid;

#[derive(Serialize, Deserialize, Clone)]
#[serde(deny_unknown_fields)]
pub(crate) struct Focus {
    pub object: [String; 3],
    pub name: String,
    pub token: String,
}
impl Focus {
    fn valid(&self) -> bool {
        !self.name.trim().is_empty()
            && self.name.chars().count() <= 63
            && !self.name.chars().any(char::is_control)
            && Uuid::parse_str(&self.token).is_ok()
            && self
                .object
                .iter()
                .all(|id| !id.is_empty() && id.len() <= 1024)
    }
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
enum Message {
    Focus(Focus),
    Leave(String),
    Roster(Vec<Focus>),
    Edit { from: String, initial: bool },
}

pub(crate) struct Update {
    pub from: String,
    pub initial: bool,
    pub data: Vec<u8>,
}

pub(crate) struct Room {
    host: bool,
    links: BTreeMap<Uuid, Weak<Link>>,
    owners: BTreeMap<Uuid, String>,
    pub roster: Vec<Focus>,
    pub inbox: VecDeque<Update>,
    local: Option<Focus>,
    pub path: String,
}
impl Room {
    pub(super) fn new(host: bool, path: String) -> Self {
        Self {
            host,
            path,
            links: BTreeMap::new(),
            owners: BTreeMap::new(),
            roster: Vec::new(),
            inbox: VecDeque::new(),
            local: None,
        }
    }

    pub(super) fn attach(&mut self, id: Uuid, link: Weak<Link>) {
        self.links.insert(id, link);
        if self.host {
            self.announce();
        } else if let Some(local) = self.local.clone() {
            self.broadcast(Message::Focus(local), &[], None);
        }
    }

    pub(super) fn detach(&mut self, id: Uuid) {
        self.links.remove(&id);
        if self.host {
            self.remove(id);
            self.announce();
        } else {
            self.roster.clear();
            self.inbox.clear();
        }
    }

    fn remove(&mut self, id: Uuid) {
        if let Some(token) = self.owners.remove(&id) {
            self.roster.retain(|p| p.token != token);
        }
    }

    fn broadcast(&self, message: Message, data: &[u8], except: Option<Uuid>) -> bool {
        let Ok(mut frame) = serde_json::to_vec(&message) else {
            return false;
        };
        frame.push(b'\n');
        frame.extend_from_slice(data);
        let mut ok = true;
        for (id, link) in &self.links {
            if Some(*id) == except {
                continue;
            }
            if let Message::Edit { from, .. } = &message {
                if self.host {
                    let sender = self.roster.iter().find(|peer| &peer.token == from);
                    let recipient = self
                        .owners
                        .get(id)
                        .and_then(|token| self.roster.iter().find(|peer| &peer.token == token));
                    if !sender
                        .zip(recipient)
                        .is_some_and(|(a, b)| a.object == b.object)
                    {
                        continue;
                    }
                }
            }
            if let Some(link) = link.upgrade() {
                ok &= link.editor(frame.clone());
            }
        }
        ok
    }

    fn announce(&self) -> bool {
        self.broadcast(Message::Roster(self.roster.clone()), &[], None)
    }

    fn register(&mut self, id: Uuid, focus: Focus) -> bool {
        if !focus.valid() || self.roster.iter().any(|f| f.token == focus.token) {
            return false;
        }
        self.remove(id);
        self.owners.insert(id, focus.token.clone());
        self.roster.push(focus);
        self.announce()
    }

    pub fn enter(&mut self, focus: Focus) -> bool {
        self.inbox.clear();
        self.local = Some(focus.clone());
        if self.host {
            self.register(Uuid::nil(), focus)
        } else {
            self.broadcast(Message::Focus(focus), &[], None)
        }
    }

    pub fn leave(&mut self, token: &str) {
        if self.local.as_ref().is_some_and(|p| p.token == token) {
            self.local = None;
            self.inbox.clear();
            if self.host {
                self.remove(Uuid::nil());
                self.announce();
            } else {
                self.broadcast(Message::Leave(token.to_owned()), &[], None);
            }
        }
    }

    pub fn edit(&self, from: &str, initial: bool, data: &[u8]) -> bool {
        self.local.as_ref().is_some_and(|p| p.token == from)
            && self.broadcast(
                Message::Edit {
                    from: from.to_owned(),
                    initial,
                },
                data,
                None,
            )
    }

    pub(super) fn receive(&mut self, id: Uuid, frame: &[u8]) -> Result<(), String> {
        if !self.links.contains_key(&id) {
            return Err("Unauthorized editor".into());
        }
        let end = frame
            .iter()
            .position(|c| *c == b'\n')
            .filter(|end| *end < 65536)
            .ok_or("Malformed editor message")?;
        let data = &frame[end + 1..];
        match serde_json::from_slice(&frame[..end]).map_err(|e| e.to_string())? {
            Message::Focus(focus) if self.host && data.is_empty() => {
                if !self.register(id, focus) {
                    return Err("Invalid editor identity".into());
                }
            }
            Message::Leave(token) if self.host && data.is_empty() => {
                if self.owners.get(&id) == Some(&token) {
                    self.remove(id);
                    self.announce();
                }
            }
            Message::Roster(roster)
                if !self.host && data.is_empty() && roster.iter().all(Focus::valid) =>
            {
                self.roster = roster;
            }
            Message::Edit { from, initial } if !data.is_empty() => {
                if self.host && self.owners.get(&id) != Some(&from) {
                    return Err("Editor identity mismatch".into());
                }
                let sender = self
                    .roster
                    .iter()
                    .find(|p| p.token == from)
                    .ok_or("Unknown editor")?;
                if initial
                    && self
                        .roster
                        .iter()
                        .find(|p| p.object == sender.object)
                        .is_none_or(|p| p.token != from)
                {
                    return Ok(());
                }
                if self.host
                    && !self.broadcast(
                        Message::Edit {
                            from: from.clone(),
                            initial,
                        },
                        data,
                        Some(id),
                    )
                {
                    return Err("Editor transfer failed".into());
                }
                if self
                    .local
                    .as_ref()
                    .is_some_and(|p| p.object == sender.object)
                {
                    if self.inbox.len() >= 128 {
                        return Err("Editor queue full".into());
                    }
                    self.inbox.push_back(Update {
                        from,
                        initial,
                        data: data.to_vec(),
                    });
                }
            }
            _ => return Err("Invalid editor message".into()),
        }
        Ok(())
    }
}
