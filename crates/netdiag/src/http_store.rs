//! 轻量级 HTTP 调试工作区本地存储（Collections / Environments / History）。
//! 零额外数据库依赖，直接以 JSON 文件持久化至 `<dir>/netdiag-http/`。

use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use uuid::Uuid;

use crate::http_model::{
    HttpCollection, HttpEnvironmentFile, HttpFolder, HttpWorkspaceSnapshot, ResponseSnapshot,
    StoredHttpRequest,
};

const MAX_HISTORY_ITEMS: usize = 100;
const MAX_HISTORY_BODY_BYTES: usize = 64 * 1024;

#[derive(Debug, Clone)]
pub struct HttpWorkspaceStore {
    dir: PathBuf,
}

impl HttpWorkspaceStore {
    pub fn default_dir() -> PathBuf {
        #[cfg(target_os = "windows")]
        {
            if let Some(app_data) = std::env::var_os("APPDATA") {
                return PathBuf::from(app_data)
                    .join("db-studio")
                    .join("netdiag-http");
            }
        }
        if let Some(home) = std::env::var_os("HOME") {
            return PathBuf::from(home)
                .join(".db-studio")
                .join("netdiag-http");
        }
        PathBuf::from(".").join("netdiag-http")
    }

    pub fn open(dir: impl AsRef<Path>) -> Result<Self> {
        let dir = dir.as_ref().to_path_buf();
        std::fs::create_dir_all(&dir)
            .with_context(|| format!("创建 HTTP 调试工作区目录失败: {}", dir.display()))?;
        Ok(Self { dir })
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }

    fn collections_path(&self) -> PathBuf {
        self.dir.join("collections.json")
    }

    fn environments_path(&self) -> PathBuf {
        self.dir.join("environments.json")
    }

    fn history_path(&self) -> PathBuf {
        self.dir.join("history.json")
    }

    fn read_json<T: serde::de::DeserializeOwned + Default>(&self, path: &Path) -> T {
        std::fs::read_to_string(path)
            .ok()
            .and_then(|text| serde_json::from_str::<T>(&text).ok())
            .unwrap_or_default()
    }

    fn write_json<T: serde::Serialize>(&self, path: &Path, value: &T) -> Result<()> {
        let text = serde_json::to_string_pretty(value)?;
        std::fs::write(path, text)
            .with_context(|| format!("写入文件失败: {}", path.display()))?;
        Ok(())
    }

    pub fn load_snapshot(&self) -> HttpWorkspaceSnapshot {
        HttpWorkspaceSnapshot {
            workspace_dir: self.dir.display().to_string(),
            collection: self.load_collection(),
            environments: self.load_environments(),
            history: self.load_history(),
        }
    }

    pub fn load_collection(&self) -> HttpCollection {
        self.read_json(&self.collections_path())
    }

    pub fn save_collection(&self, collection: &HttpCollection) -> Result<()> {
        self.write_json(&self.collections_path(), collection)
    }

    pub fn upsert_folder(&self, mut folder: HttpFolder) -> Result<HttpCollection> {
        let mut collection = self.load_collection();
        if folder.id.trim().is_empty() {
            folder.id = Uuid::new_v4().to_string();
        }
        if let Some(existing) = collection.folders.iter_mut().find(|f| f.id == folder.id) {
            *existing = folder;
        } else {
            collection.folders.push(folder);
        }
        self.save_collection(&collection)?;
        Ok(collection)
    }

    pub fn delete_folder(&self, folder_id: &str) -> Result<HttpCollection> {
        let mut collection = self.load_collection();
        collection.folders.retain(|f| f.id != folder_id);
        for req in &mut collection.requests {
            if req.folder_id == folder_id {
                req.folder_id.clear();
            }
        }
        self.save_collection(&collection)?;
        Ok(collection)
    }

    pub fn upsert_request(&self, mut item: StoredHttpRequest) -> Result<HttpCollection> {
        let mut collection = self.load_collection();
        if item.id.trim().is_empty() {
            item.id = Uuid::new_v4().to_string();
        }
        if let Some(existing) = collection.requests.iter_mut().find(|r| r.id == item.id) {
            *existing = item;
        } else {
            collection.requests.push(item);
        }
        self.save_collection(&collection)?;
        Ok(collection)
    }

    pub fn delete_request(&self, request_id: &str) -> Result<HttpCollection> {
        let mut collection = self.load_collection();
        collection.requests.retain(|r| r.id != request_id);
        self.save_collection(&collection)?;
        Ok(collection)
    }

    pub fn load_environments(&self) -> HttpEnvironmentFile {
        let mut file: HttpEnvironmentFile = self.read_json(&self.environments_path());
        if file.environments.is_empty() {
            file = HttpEnvironmentFile::default();
        }
        file
    }

    pub fn save_environments(&self, environments: &HttpEnvironmentFile) -> Result<()> {
        self.write_json(&self.environments_path(), environments)
    }

    pub fn load_history(&self) -> Vec<ResponseSnapshot> {
        self.read_json(&self.history_path())
    }

    pub fn append_history(&self, mut snapshot: ResponseSnapshot) -> Result<Vec<ResponseSnapshot>> {
        if snapshot.body.len() > MAX_HISTORY_BODY_BYTES {
            let mut end = MAX_HISTORY_BODY_BYTES;
            while end > 0 && !snapshot.body.is_char_boundary(end) {
                end -= 1;
            }
            snapshot.body.truncate(end);
            snapshot.body.push_str("\n... [历史记录已截断至 64 KiB]");
        }
        let mut history = self.load_history();
        history.insert(0, snapshot);
        if history.len() > MAX_HISTORY_ITEMS {
            history.truncate(MAX_HISTORY_ITEMS);
        }
        self.write_json(&self.history_path(), &history)?;
        Ok(history)
    }

    pub fn clear_history(&self) -> Result<()> {
        self.write_json(&self.history_path(), &Vec::<ResponseSnapshot>::new())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::http_model::RequestIR;

    #[test]
    fn persists_collections_envs_and_history() {
        let dir = std::env::temp_dir().join(format!("dbstudio-http-store-{}", Uuid::new_v4()));
        let store = HttpWorkspaceStore::open(&dir).unwrap();

        let col = store
            .upsert_folder(HttpFolder {
                id: "f1".into(),
                name: "GIS API".into(),
                parent_id: String::new(),
            })
            .unwrap();
        assert_eq!(col.folders.len(), 1);

        let ir = RequestIR::default();
        let col = store
            .upsert_request(StoredHttpRequest {
                id: "r1".into(),
                folder_id: "f1".into(),
                name: "MVT Tile".into(),
                ir_json: serde_json::to_string(&ir).unwrap(),
            })
            .unwrap();
        assert_eq!(col.requests.len(), 1);

        let mut envs = store.load_environments();
        envs.environments[0].name = "DEV".into();
        store.save_environments(&envs).unwrap();

        let snap = ResponseSnapshot::failed(&ir, 12, "timeout");
        let hist = store.append_history(snap).unwrap();
        assert_eq!(hist.len(), 1);

        let loaded = store.load_snapshot();
        assert_eq!(loaded.collection.requests.len(), 1);
        assert_eq!(loaded.environments.environments[0].name, "DEV");
        assert_eq!(loaded.history.len(), 1);

        let _ = store.delete_folder("f1").unwrap();
        assert_eq!(store.load_collection().requests[0].folder_id, "");
        store.clear_history().unwrap();
        assert!(store.load_history().is_empty());

        let _ = std::fs::remove_dir_all(&dir);
    }
}
