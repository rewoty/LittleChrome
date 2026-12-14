use chrono::{Duration, Utc};
use rusqlite::{params, Connection, OptionalExtension};
use serde::Serialize;
use std::path::Path;
use std::sync::{Arc, Mutex};

#[derive(Clone)]
pub struct Database {
    conn: Arc<Mutex<Connection>>,
}

#[derive(Debug, Clone, Serialize)]
pub struct UserRecord {
    pub id: String,
    pub email: String,
    pub auth_verifier: String,
    pub created_at: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct VaultRecord {
    pub version: i64,
    pub iv: String,
    pub ciphertext: String,
    pub updated_at: String,
}

#[derive(Debug)]
pub enum DbError {
    EmailExists,
    NotFound,
    VersionConflict(VaultRecord),
    Internal(String),
}

impl From<rusqlite::Error> for DbError {
    fn from(err: rusqlite::Error) -> Self {
        DbError::Internal(err.to_string())
    }
}

impl Database {
    pub fn open<P: AsRef<Path>>(path: P) -> Result<Self, DbError> {
        if let Some(parent) = path.as_ref().parent() {
            if !parent.as_os_str().is_empty() {
                std::fs::create_dir_all(parent)
                    .map_err(|e| DbError::Internal(format!("Failed to create DB directory: {e}")))?;
            }
        }
        let conn = Connection::open(path)?;
        conn.execute_batch(
            "
            PRAGMA journal_mode = WAL;
            PRAGMA foreign_keys = ON;
            PRAGMA busy_timeout = 5000;
            PRAGMA cache_size = -512;
            PRAGMA mmap_size = 0;

            CREATE TABLE IF NOT EXISTS users (
                id TEXT PRIMARY KEY,
                email TEXT NOT NULL UNIQUE,
                auth_verifier TEXT NOT NULL,
                created_at TEXT NOT NULL
            );

            CREATE TABLE IF NOT EXISTS sessions (
                token_hash TEXT PRIMARY KEY,
                user_id TEXT NOT NULL,
                created_at TEXT NOT NULL,
                expires_at TEXT NOT NULL,
                FOREIGN KEY (user_id) REFERENCES users(id) ON DELETE CASCADE
            );

            CREATE TABLE IF NOT EXISTS vaults (
                user_id TEXT PRIMARY KEY,
                version INTEGER NOT NULL DEFAULT 1,
                iv TEXT NOT NULL,
                ciphertext TEXT NOT NULL,
                updated_at TEXT NOT NULL,
                FOREIGN KEY (user_id) REFERENCES users(id) ON DELETE CASCADE
            );

            CREATE INDEX IF NOT EXISTS idx_sessions_user ON sessions(user_id);
            CREATE INDEX IF NOT EXISTS idx_sessions_expires ON sessions(expires_at);
            ",
        )?;

        Ok(Self {
            conn: Arc::new(Mutex::new(conn)),
        })
    }

    /// Освобождает неиспользуемые страницы кэша SQLite обратно в кучу процесса.
    pub fn shrink_memory(&self) {
        if let Ok(conn) = self.conn.lock() {
            let _ = conn.execute_batch("PRAGMA shrink_memory;");
        }
    }

    #[cfg(test)]
    pub fn open_in_memory() -> Result<Self, DbError> {
        Self::open(":memory:")
    }

    pub fn create_user_with_vault(
        &self,
        user_id: &str,
        email: &str,
        auth_verifier: &str,
        initial_iv: &str,
        initial_ciphertext: &str,
    ) -> Result<(), DbError> {
        let mut conn = self
            .conn
            .lock()
            .map_err(|_| DbError::Internal("DB mutex poisoned".into()))?;
        let tx = conn.transaction()?;

        let exists: Option<String> = tx
            .query_row(
                "SELECT id FROM users WHERE email = ?1",
                params![email],
                |row| row.get(0),
            )
            .optional()?;
        if exists.is_some() {
            return Err(DbError::EmailExists);
        }

        let now = Utc::now().to_rfc3339();
        tx.execute(
            "INSERT INTO users (id, email, auth_verifier, created_at) VALUES (?1, ?2, ?3, ?4)",
            params![user_id, email, auth_verifier, now],
        )?;
        tx.execute(
            "INSERT INTO vaults (user_id, version, iv, ciphertext, updated_at) VALUES (?1, 1, ?2, ?3, ?4)",
            params![user_id, initial_iv, initial_ciphertext, now],
        )?;

        tx.commit()?;
        Ok(())
    }

    pub fn find_user_by_email(&self, email: &str) -> Result<Option<UserRecord>, DbError> {
        let conn = self
            .conn
            .lock()
            .map_err(|_| DbError::Internal("DB mutex poisoned".into()))?;
        let user = conn
            .query_row(
                "SELECT id, email, auth_verifier, created_at FROM users WHERE email = ?1",
                params![email],
                |row| {
                    Ok(UserRecord {
                        id: row.get(0)?,
                        email: row.get(1)?,
                        auth_verifier: row.get(2)?,
                        created_at: row.get(3)?,
                    })
                },
            )
            .optional()?;
        Ok(user)
    }

    pub fn find_user_by_id(&self, user_id: &str) -> Result<Option<UserRecord>, DbError> {
        let conn = self
            .conn
            .lock()
            .map_err(|_| DbError::Internal("DB mutex poisoned".into()))?;
        let user = conn
            .query_row(
                "SELECT id, email, auth_verifier, created_at FROM users WHERE id = ?1",
                params![user_id],
                |row| {
                    Ok(UserRecord {
                        id: row.get(0)?,
                        email: row.get(1)?,
                        auth_verifier: row.get(2)?,
                        created_at: row.get(3)?,
                    })
                },
            )
            .optional()?;
        Ok(user)
    }

    pub fn has_any_users(&self) -> Result<bool, DbError> {
        let conn = self
            .conn
            .lock()
            .map_err(|_| DbError::Internal("DB mutex poisoned".into()))?;
        let count: i64 = conn.query_row("SELECT COUNT(*) FROM users", [], |row| row.get(0))?;
        Ok(count > 0)
    }

    pub fn create_session(&self, token_hash: &str, user_id: &str, days: i64) -> Result<(), DbError> {
        let conn = self
            .conn
            .lock()
            .map_err(|_| DbError::Internal("DB mutex poisoned".into()))?;
        let now = Utc::now();
        let expires = now + Duration::days(days);
        conn.execute(
            "DELETE FROM sessions WHERE expires_at < ?1",
            params![now.to_rfc3339()],
        )?;
        conn.execute(
            "INSERT INTO sessions (token_hash, user_id, created_at, expires_at) VALUES (?1, ?2, ?3, ?4)",
            params![token_hash, user_id, now.to_rfc3339(), expires.to_rfc3339()],
        )?;
        Ok(())
    }

    pub fn find_user_by_session(&self, token_hash: &str) -> Result<Option<UserRecord>, DbError> {
        let conn = self
            .conn
            .lock()
            .map_err(|_| DbError::Internal("DB mutex poisoned".into()))?;
        let now = Utc::now().to_rfc3339();
        let user = conn
            .query_row(
                "SELECT u.id, u.email, u.auth_verifier, u.created_at
                 FROM sessions s
                 INNER JOIN users u ON u.id = s.user_id
                 WHERE s.token_hash = ?1 AND s.expires_at > ?2",
                params![token_hash, now],
                |row| {
                    Ok(UserRecord {
                        id: row.get(0)?,
                        email: row.get(1)?,
                        auth_verifier: row.get(2)?,
                        created_at: row.get(3)?,
                    })
                },
            )
            .optional()?;
        Ok(user)
    }

    pub fn delete_session(&self, token_hash: &str) -> Result<(), DbError> {
        let conn = self
            .conn
            .lock()
            .map_err(|_| DbError::Internal("DB mutex poisoned".into()))?;
        conn.execute(
            "DELETE FROM sessions WHERE token_hash = ?1",
            params![token_hash],
        )?;
        Ok(())
    }

    pub fn get_vault(&self, user_id: &str) -> Result<VaultRecord, DbError> {
        let conn = self
            .conn
            .lock()
            .map_err(|_| DbError::Internal("DB mutex poisoned".into()))?;
        let vault = conn
            .query_row(
                "SELECT version, iv, ciphertext, updated_at FROM vaults WHERE user_id = ?1",
                params![user_id],
                |row| {
                    Ok(VaultRecord {
                        version: row.get(0)?,
                        iv: row.get(1)?,
                        ciphertext: row.get(2)?,
                        updated_at: row.get(3)?,
                    })
                },
            )
            .optional()?;
        vault.ok_or(DbError::NotFound)
    }

    pub fn update_vault(
        &self,
        user_id: &str,
        expected_version: i64,
        iv: &str,
        ciphertext: &str,
    ) -> Result<VaultRecord, DbError> {
        let mut conn = self
            .conn
            .lock()
            .map_err(|_| DbError::Internal("DB mutex poisoned".into()))?;
        let tx = conn.transaction()?;

        let current: VaultRecord = tx
            .query_row(
                "SELECT version, iv, ciphertext, updated_at FROM vaults WHERE user_id = ?1",
                params![user_id],
                |row| {
                    Ok(VaultRecord {
                        version: row.get(0)?,
                        iv: row.get(1)?,
                        ciphertext: row.get(2)?,
                        updated_at: row.get(3)?,
                    })
                },
            )
            .optional()?
            .ok_or(DbError::NotFound)?;

        if current.version != expected_version {
            return Err(DbError::VersionConflict(current));
        }

        let new_version = current.version + 1;
        let now = Utc::now().to_rfc3339();
        tx.execute(
            "UPDATE vaults SET version = ?1, iv = ?2, ciphertext = ?3, updated_at = ?4 WHERE user_id = ?5",
            params![new_version, iv, ciphertext, now, user_id],
        )?;
        tx.commit()?;

        Ok(VaultRecord {
            version: new_version,
            iv: iv.to_string(),
            ciphertext: ciphertext.to_string(),
            updated_at: now,
        })
    }

    pub fn change_password_and_vault(
        &self,
        user_id: &str,
        new_auth_verifier: &str,
        expected_version: i64,
        iv: &str,
        ciphertext: &str,
        keep_session_hash: &str,
    ) -> Result<VaultRecord, DbError> {
        let mut conn = self
            .conn
            .lock()
            .map_err(|_| DbError::Internal("DB mutex poisoned".into()))?;
        let tx = conn.transaction()?;

        let current: VaultRecord = tx
            .query_row(
                "SELECT version, iv, ciphertext, updated_at FROM vaults WHERE user_id = ?1",
                params![user_id],
                |row| {
                    Ok(VaultRecord {
                        version: row.get(0)?,
                        iv: row.get(1)?,
                        ciphertext: row.get(2)?,
                        updated_at: row.get(3)?,
                    })
                },
            )
            .optional()?
            .ok_or(DbError::NotFound)?;

        if current.version != expected_version {
            return Err(DbError::VersionConflict(current));
        }

        let new_version = current.version + 1;
        let now = Utc::now().to_rfc3339();
        tx.execute(
            "UPDATE users SET auth_verifier = ?1 WHERE id = ?2",
            params![new_auth_verifier, user_id],
        )?;
        tx.execute(
            "UPDATE vaults SET version = ?1, iv = ?2, ciphertext = ?3, updated_at = ?4 WHERE user_id = ?5",
            params![new_version, iv, ciphertext, now, user_id],
        )?;
        tx.execute(
            "DELETE FROM sessions WHERE user_id = ?1 AND token_hash != ?2",
            params![user_id, keep_session_hash],
        )?;
        tx.commit()?;

        Ok(VaultRecord {
            version: new_version,
            iv: iv.to_string(),
            ciphertext: ciphertext.to_string(),
            updated_at: now,
        })
    }
}
