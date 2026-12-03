//! State shared by the Vue TypeScript guest and the protocol bridge.

use super::documents::DocumentId;
use serde_json::Value;
use std::{
    collections::{HashMap, HashSet},
    path::Path,
};
use tempest_lsp::lifecycle::ServerId;
use tempest_project::DocumentKey;

pub(crate) const REQUEST: &str = "tsserver/request";
pub(crate) const RESPONSE: &str = "tsserver/response";
pub(crate) const EXECUTE: &str = "typescript.tsserverRequest";
pub(crate) const HOLD: std::time::Duration = std::time::Duration::from_secs(3);

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) struct Peer {
    pub(crate) server: ServerId,
    pub(crate) generation: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) struct RequestId {
    pub(crate) vue: Peer,
    pub(crate) id: u64,
}

pub(crate) struct Request {
    pub(crate) command: String,
    pub(crate) args: Value,
}

impl Request {
    pub(crate) fn parse(vue: Peer, params: Value) -> Option<(RequestId, Self)> {
        let [tuple] = params.as_array()?.as_slice() else {
            return None;
        };
        let [id, command, args] = tuple.as_array()?.as_slice() else {
            return None;
        };
        Some((
            RequestId {
                vue,
                id: id.as_u64()?,
            },
            Self {
                command: command.as_str()?.to_owned(),
                args: args.clone(),
            },
        ))
    }

    pub(crate) fn file(&self) -> Option<&Path> {
        self.args
            .get("file")
            .or_else(|| self.args.get(0))?
            .as_str()
            .map(Path::new)
    }
}

#[derive(Default)]
pub(crate) struct Bridge {
    pub(crate) guests: HashMap<DocumentId, DocumentKey>,
    pub(crate) pending: HashMap<RequestId, Request>,
    pub(crate) resync: HashSet<DocumentId>,
    pub(crate) plugin_loaded: bool,
    pub(crate) epoch: u64,
}

impl Bridge {
    pub(crate) fn open_epoch(&mut self, epoch: u64) {
        if self.epoch != epoch {
            self.epoch = epoch;
            self.plugin_loaded = false;
            self.guests.clear();
            self.resync.clear();
        }
    }
}

pub(crate) fn response_body(result: Value) -> Value {
    if result["success"] == true {
        result.get("body").cloned().unwrap_or(Value::Null)
    } else {
        Value::Null
    }
}
