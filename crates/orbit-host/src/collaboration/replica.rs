use super::{Result, BASE64, LIMIT};
use base64::Engine;
use loro::{
    cursor::Cursor, ExpandType, ExportMode, LoroDoc, StyleConfig, TextDelta, ToJson, UndoManager,
};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

/// Anchor and head in GPUI UTF-8 bytes. Loro positions count Unicode scalars.
pub type Selection = [usize; 2];
type Anchors = [Option<Cursor>; 2];

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Packet {
    update: String,
    selection: Anchors,
}

pub struct Replica {
    doc: LoroDoc,
    history: UndoManager,
    remote: std::collections::HashMap<String, Anchors>,
    sent: Option<Anchors>,
    version: loro::VersionVector,
}

impl Replica {
    pub fn new(initial: &Value) -> Result<Self> {
        let doc = LoroDoc::new();
        doc.config_default_text_style(Some(StyleConfig {
            expand: ExpandType::After,
        }));
        edit(&doc, initial)?;
        doc.commit();
        let history = UndoManager::new(&doc);
        Ok(Self {
            doc,
            history,
            remote: Default::default(),
            sent: None,
            version: Default::default(),
        })
    }

    pub fn history(&mut self, redo: bool) -> Result<()> {
        if redo {
            self.history.redo()?;
        } else {
            self.history.undo()?;
        }
        Ok(())
    }

    fn anchors(&self, selection: Selection) -> Result<Anchors> {
        let text = self.doc.get_text("body");
        let body = text.to_string();
        let at = |i| -> Result<_> {
            let prefix = body.get(..i).ok_or("Invalid selection")?;
            Ok(text.get_cursor(prefix.chars().count(), Default::default()))
        };
        Ok([at(selection[0])?, at(selection[1])?])
    }

    fn resolve(&self, anchors: &Anchors) -> Result<Selection> {
        let body = self.doc.get_text("body").to_string();
        let at = |cursor: &Option<Cursor>| -> Result<_> {
            let Some(cursor) = cursor else { return Ok(0) };
            let pos = self.doc.try_get_cursor_pos(cursor)?.current.pos;
            Ok(body.chars().take(pos).map(char::len_utf8).sum())
        };
        Ok([at(&anchors[0])?, at(&anchors[1])?])
    }

    pub fn remote_selection(&self, peer: &str) -> Result<Option<Selection>> {
        self.remote.get(peer).map(|a| self.resolve(a)).transpose()
    }

    pub fn retain_participants(&mut self, peers: &[String]) {
        self.remote.retain(|key, _| peers.contains(key));
    }

    pub fn snapshot(&self, selection: Selection) -> Result<Vec<u8>> {
        Ok(serde_json::to_vec(&Packet {
            update: BASE64.encode(self.doc.export(ExportMode::all_updates())?),
            selection: self.anchors(selection)?,
        })?)
    }

    pub fn send(&mut self, runs: &Value, selection: Selection) -> Result<Option<Vec<u8>>> {
        if self.runs()? != *runs {
            edit(&self.doc, runs)?;
            self.doc.commit();
        }
        let anchors = self.anchors(selection)?;
        let version = self.doc.oplog_vv();
        if self.sent.as_ref() == Some(&anchors) && version == self.version {
            return Ok(None);
        }
        let update = if version == self.version {
            String::new()
        } else {
            BASE64.encode(self.doc.export(ExportMode::updates(&self.version))?)
        };
        self.version = version;
        self.sent = Some(anchors.clone());
        let bytes = serde_json::to_vec(&Packet {
            update,
            selection: anchors,
        })?;
        if bytes.len() > LIMIT {
            return Err("Text update too large".into());
        }
        Ok(Some(bytes))
    }

    pub fn receive(&mut self, peer: &str, bytes: &[u8], selection: Selection) -> Result<Selection> {
        let packet: Packet = serde_json::from_slice(bytes)?;
        let local = self.anchors(selection)?;
        if !packet.update.is_empty() {
            let status = self.doc.import(&BASE64.decode(packet.update)?)?;
            if status.pending.is_some() || self.doc.get_text("body").len_unicode() > 65536 {
                return Err("Invalid shared text update".into());
            }
            self.version = self.doc.oplog_vv();
        }
        self.remote.insert(peer.to_owned(), packet.selection);
        self.resolve(&local)
    }

    pub fn runs(&self) -> Result<Value> {
        let mut runs = Vec::new();
        for part in self.doc.get_text("body").to_delta() {
            let TextDelta::Insert { insert, attributes } = part else {
                return Err("Invalid text delta".into());
            };
            let mut run = json!({"text":insert});
            if let Some(attrs) = attributes {
                for (key, value) in attrs {
                    if key != "orbit" {
                        return Err("Unknown style".into());
                    }
                    let value = value.to_json_value();
                    let style: Value =
                        serde_json::from_str(value.as_str().ok_or("Invalid style")?)?;
                    if !style.is_object() {
                        return Err("Invalid text style".into());
                    }
                    run["style"] = style;
                }
            }
            runs.push(run);
        }
        Ok(Value::Array(runs))
    }
}

fn edit(doc: &LoroDoc, runs: &Value) -> Result<()> {
    let runs = runs.as_array().ok_or("Invalid runs")?;
    let mut body = String::new();
    for run in runs {
        body.push_str(run["text"].as_str().ok_or("Missing text")?);
    }
    if body.chars().count() > 65536 {
        return Err("Shared text too large".into());
    }
    let text = doc.get_text("body");
    text.update(&body, Default::default())?;
    let mut offset = 0;
    for run in runs {
        let end = offset + run["text"].as_str().ok_or("Missing text")?.chars().count();
        if end > offset {
            let style = run.get("style").map(serde_json::to_string).transpose()?;
            for part in text.slice_delta(offset, end, loro::cursor::PosType::Unicode)? {
                let TextDelta::Insert { insert, attributes } = part else {
                    return Err("Invalid delta".into());
                };
                let next = offset + insert.chars().count();
                let current = attributes.and_then(|a| a.get("orbit").map(|v| v.to_json_value()));
                if current.as_ref().and_then(Value::as_str) != style.as_deref() {
                    if let Some(style) = &style {
                        text.mark(offset..next, "orbit", style.as_str())?;
                    } else {
                        text.unmark(offset..next, "orbit")?;
                    }
                }
                offset = next;
            }
        }
    }
    Ok(())
}
