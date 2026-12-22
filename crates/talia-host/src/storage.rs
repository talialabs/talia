//! `server.getDatabaseStorage` (upstream `persistence/DatabaseStorage.ts`).
//! talia's databases give freed pages back by themselves, so there is no repair
//! to offer: the command is what one would run by hand with the server stopped.

use async_trait::async_trait;
use serde_json::{Value, json};
use talia_app::{Need, RpcError, RpcRequest, RpcSink, ServerOptions, Streaming};
use talia_store::{StateDir, Store};

pub(crate) fn compact_command(state: &StateDir) -> String {
    let database = state.database().to_string_lossy().replace('\'', r"'\''");
    format!("sqlite3 '{database}' VACUUM")
}

#[derive(Clone)]
pub(crate) struct DatabaseStorage {
    pub(crate) store: Need<Store>,
    pub(crate) options: Need<ServerOptions>,
}

impl DatabaseStorage {
    async fn status(&self) -> Result<Value, talia_store::Error> {
        let pragma = |connection: &talia_store::rusqlite::Connection, name: &str| {
            connection.query_row(&format!("PRAGMA {name}"), [], |row| row.get::<_, i64>(0))
        };
        let (bytes, free, incremental) = self
            .store
            .get()
            .read(move |connection| {
                let page = pragma(connection, "page_size")?;
                let pages = pragma(connection, "page_count")?;
                let free = pragma(connection, "freelist_count")?;
                let incremental = pragma(connection, "auto_vacuum")? == 2;
                Ok::<_, talia_store::Error>((pages * page, free * page, incremental))
            })
            .await?;
        let state = StateDir::new(&self.options.get().state_dir);
        Ok(json!({
            "databaseBytes": bytes,
            "reclaimableBytes": free,
            "incrementalVacuumEnabled": incremental,
            "compactCommand": compact_command(&state),
            "canReclaim": false,
        }))
    }
}

#[async_trait]
impl Streaming for DatabaseStorage {
    async fn run(&self, request: RpcRequest, sink: &mut dyn RpcSink) -> Result<(), RpcError> {
        let status = self.status().await;
        let status = status.map_err(|error| RpcError::Die(error.to_string()))?;
        sink.send(vec![status]).await?;
        request.cancelled.cancelled().await;
        Err(RpcError::Interrupted)
    }
}
