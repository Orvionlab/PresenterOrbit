use super::Client;
use crate::Host;
use chrono::{DateTime, Utc};
use std::{collections::HashMap, fs, path::Path, sync::Mutex};

pub type Times = HashMap<Client, DateTime<Utc>>;

#[derive(Default)]
pub(crate) struct Activity(Mutex<Option<History>>);

struct History {
    times: Times,
    save_error: Option<String>,
}

impl History {
    fn load(path: &Path) -> Result<Self, String> {
        let times = match fs::read(path) {
            Ok(bytes) => serde_json::from_slice(&bytes).map_err(|error| error.to_string())?,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Times::new(),
            Err(error) => return Err(error.to_string()),
        };
        Ok(Self {
            times,
            save_error: None,
        })
    }
}

impl Activity {
    // Serialize updates independently of the remote server lock so concurrent clients cannot lose each other's timestamps.
    fn with_history<T>(
        &self,
        app: &Host,
        f: impl FnOnce(&mut History, &Path) -> Result<T, String>,
    ) -> Result<T, String> {
        let path = app.path().app_data_dir()?.join("mcp-activity.json");
        let mut history = self.0.lock().map_err(|_| "MCP activity is unavailable.")?;
        let current = match history.as_mut() {
            Some(current) => current,
            None => history.insert(History::load(&path)?),
        };
        f(current, &path)
    }

    pub(crate) fn snapshot(&self, app: &Host) -> Result<Times, String> {
        self.with_history(app, |history, _| match &history.save_error {
            Some(error) => Err(error.clone()),
            None => Ok(history.times.clone()),
        })
    }

    pub(crate) fn record(&self, app: &Host, client: Client) -> Result<(), String> {
        self.with_history(app, |history, path| {
            let now = Utc::now();
            if history
                .times
                .get(&client)
                .is_some_and(|last| last.timestamp() == now.timestamp())
            {
                return Ok(());
            }
            history.times.insert(client, now);
            let result = serde_json::to_vec(&history.times)
                .map_err(|error| error.to_string())
                .and_then(|bytes| crate::write_settings_file(path, &bytes));
            history.save_error = result.as_ref().err().cloned();
            result
        })
    }
}
