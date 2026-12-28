//! 여러 Mac 의 기록을 iCloud Drive 로 합친다 (설정에서 켰을 때만).
//!
//! - 각 Mac 은 `iCloud Drive/AI Usage/devices/<기기 ID>.json` 에 **자기 것만** 쓴다.
//!   DB 파일 하나를 함께 쓰면 iCloud 가 동시에 고친 파일을 깨뜨릴 수 있어서 나눈다.
//! - 파일에 담는 것: 이 Mac 의 토큰 합계(날짜·시간·모델·작업 폴더·세션별)와 이 Mac 이 기록한 사용률.
//!   대화 내용, 로그인 정보, 이메일은 담지 않는다. 계정은 조직 ID + 이메일을 해시한 값으로 맞춘다.
//! - 다른 Mac 의 파일을 읽으면
//!   - 토큰 합계는 `remote_token_usage` 표에서 그 Mac 몫을 통째로 바꾼다 (몇 번 읽어도 같다).
//!   - 사용률은 같은 계정(해시가 같은 계정)의 기록에 덧붙인다. 출처는 `sync:<기기 ID>` 로 남겨서
//!     다시 내보낼 때 빼고, 같은 시각 기록은 무시한다.
//!
//! 파일 읽기·쓰기라 별도 스레드에서 부를 것.

use std::fs;
use std::path::{Path, PathBuf};

use chrono::{DateTime, Utc};
use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::accounts::Account;
use crate::history::ensure_schema;
use crate::model::Provider;

/// 파일 형식 버전. 읽는 쪽보다 새 형식이면 건너뛴다.
const FORMAT: u32 = 1;
/// 다른 Mac 에서 합쳐 온 사용률 기록의 출처 앞부분
const SYNC_SOURCE_PREFIX: &str = "sync:";

/// iCloud Drive 안의 이 앱 폴더. iCloud Drive 를 쓰지 않는 Mac 이면 `None`.
/// 시험할 때는 `AI_USAGE_SYNC_DIR` 로 다른 폴더를 쓸 수 있다.
pub fn default_dir() -> Option<PathBuf> {
    if let Some(dir) = std::env::var_os("AI_USAGE_SYNC_DIR") {
        return Some(PathBuf::from(dir));
    }
    let home = PathBuf::from(std::env::var("HOME").ok()?);
    let icloud = home.join("Library/Mobile Documents/com~apple~CloudDocs");
    icloud.is_dir().then(|| icloud.join("AI Usage"))
}

/// 두 Mac 에서 같은 계정을 알아보는 값. 이메일이 그대로 iCloud 에 올라가지 않게 해시한다.
/// Claude 는 조직 ID 와 이메일, Codex 는 이메일이 모두 있어야 만든다 (모르면 합치지 않는다).
pub fn account_key(account: &Account, email: Option<&str>) -> Option<String> {
    let email = email?.trim().to_lowercase();
    if email.is_empty() {
        return None;
    }
    let raw = match account.provider {
        Provider::Claude => format!("claude:{}:{email}", account.org_id.as_deref()?),
        Provider::Codex => format!("codex:{email}"),
    };
    let digest = Sha256::digest(raw.as_bytes());
    Some(
        digest
            .iter()
            .take(16)
            .map(|byte| format!("{byte:02x}"))
            .collect(),
    )
}

/// iCloud Drive 에 올리는 파일 하나 (Mac 한 대 몫)
#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct DeviceFile {
    format: u32,
    device_id: String,
    device_name: String,
    updated_at: DateTime<Utc>,
    tokens: Vec<TokenRow>,
    samples: Vec<SampleRow>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct TokenRow {
    provider: String,
    day: String,
    hour: i64,
    model: String,
    project: String,
    session: String,
    input: i64,
    output: i64,
    cache_write: i64,
    cache_read: i64,
    reasoning: i64,
    total: i64,
    cache_write_1h: Option<i64>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct SampleRow {
    /// `account_key` 값
    account: String,
    /// "weekly" | "session"
    window: String,
    /// 유닉스 시각(초)
    at: i64,
    used_percent: f64,
    resets_at: Option<i64>,
}

/// 합친 결과
#[derive(Debug, Clone, Default, PartialEq)]
pub struct SyncReport {
    /// 합쳐진 다른 Mac 들의 이름
    pub devices: Vec<String>,
    /// 이번에 새로 들여온 사용률 기록 수
    pub imported_samples: usize,
    /// 이번에 iCloud Drive 로 파일을 새로 썼으면 true (바뀐 게 없으면 쓰지 않는다)
    pub exported: bool,
}

/// 내보내고, 다른 Mac 들의 파일을 들여온다.
/// `accounts` 는 (이 Mac 의 계정 ID, `account_key`) 목록.
pub fn sync(
    connection: &mut Connection,
    dir: &Path,
    device_name: &str,
    accounts: &[(String, String)],
) -> Result<SyncReport, String> {
    ensure_schema(connection)?;
    let devices_dir = dir.join("devices");
    fs::create_dir_all(&devices_dir).map_err(|error| error.to_string())?;
    let device_id = device_id(connection)?;

    let exported = export(connection, &devices_dir, &device_id, device_name, accounts)?;
    let imported_samples = import_all(connection, &devices_dir, &device_id, accounts)?;

    let devices = {
        let mut statement = connection
            .prepare("SELECT name FROM sync_devices ORDER BY name")
            .map_err(|error| error.to_string())?;
        let names = statement
            .query_map([], |row| row.get::<_, String>(0))
            .map_err(|error| error.to_string())?;
        names
            .collect::<Result<Vec<_>, _>>()
            .map_err(|error| error.to_string())?
    };
    Ok(SyncReport {
        devices,
        imported_samples,
        exported,
    })
}

/// 이 Mac 의 기기 ID. 처음 한 번 만들어 DB 에 남긴다.
fn device_id(connection: &Connection) -> Result<String, String> {
    let stored: Option<String> = connection
        .query_row(
            "SELECT value FROM meta WHERE key = 'sync-device-id'",
            [],
            |row| row.get(0),
        )
        .optional()
        .map_err(|error| error.to_string())?;
    if let Some(id) = stored {
        return Ok(id);
    }
    let id = uuid::Uuid::new_v4().to_string();
    connection
        .execute(
            "INSERT INTO meta (key, value) VALUES ('sync-device-id', ?1)",
            params![id],
        )
        .map_err(|error| error.to_string())?;
    Ok(id)
}

/// 이 Mac 의 기록을 파일로 쓴다. 지난번에 쓴 뒤로 바뀐 게 없으면 쓰지 않는다
/// (iCloud 가 같은 파일을 몇 분마다 다시 올리지 않게).
fn export(
    connection: &Connection,
    devices_dir: &Path,
    device_id: &str,
    device_name: &str,
    accounts: &[(String, String)],
) -> Result<bool, String> {
    let path = devices_dir.join(format!("{device_id}.json"));
    let tokens: (i64, i64) = connection
        .query_row(
            "SELECT COUNT(*), COALESCE(SUM(total), 0) FROM token_usage",
            [],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .map_err(|error| error.to_string())?;
    let samples: (i64, i64) = connection
        .query_row(
            "SELECT COUNT(*), COALESCE(MAX(at), 0) FROM usage_samples WHERE source NOT LIKE 'sync:%'",
            [],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .map_err(|error| error.to_string())?;
    let keys: Vec<&str> = accounts.iter().map(|(_, key)| key.as_str()).collect();
    let fingerprint = format!(
        "{FORMAT}|{device_name}|{tokens:?}|{samples:?}|{}",
        keys.join(",")
    );
    let previous: Option<String> = connection
        .query_row(
            "SELECT value FROM meta WHERE key = 'sync-exported'",
            [],
            |row| row.get(0),
        )
        .optional()
        .map_err(|error| error.to_string())?;
    if previous.as_deref() == Some(fingerprint.as_str()) && path.exists() {
        return Ok(false);
    }

    let file = DeviceFile {
        format: FORMAT,
        device_id: device_id.to_string(),
        device_name: device_name.to_string(),
        updated_at: Utc::now(),
        tokens: local_tokens(connection)?,
        samples: local_samples(connection, accounts)?,
    };
    let text = serde_json::to_vec(&file).map_err(|error| error.to_string())?;
    // 다른 Mac 이 반쯤 쓴 파일을 읽지 않게: 임시 파일에 다 쓴 뒤 이름을 바꾼다
    let temporary = devices_dir.join(format!(".{device_id}.json.tmp"));
    fs::write(&temporary, text).map_err(|error| error.to_string())?;
    fs::rename(&temporary, &path).map_err(|error| error.to_string())?;
    connection
        .execute(
            "INSERT OR REPLACE INTO meta (key, value) VALUES ('sync-exported', ?1)",
            params![fingerprint],
        )
        .map_err(|error| error.to_string())?;
    Ok(true)
}

fn local_tokens(connection: &Connection) -> Result<Vec<TokenRow>, String> {
    let mut statement = connection
        .prepare(
            "SELECT provider, day, hour, model, project, session, input, output, cache_write,
                    cache_read, reasoning, total, cache_write_1h
             FROM token_usage ORDER BY day, hour",
        )
        .map_err(|error| error.to_string())?;
    let rows = statement
        .query_map([], |row| {
            Ok(TokenRow {
                provider: row.get(0)?,
                day: row.get(1)?,
                hour: row.get(2)?,
                model: row.get(3)?,
                project: row.get(4)?,
                session: row.get(5)?,
                input: row.get(6)?,
                output: row.get(7)?,
                cache_write: row.get(8)?,
                cache_read: row.get(9)?,
                reasoning: row.get(10)?,
                total: row.get(11)?,
                cache_write_1h: row.get(12)?,
            })
        })
        .map_err(|error| error.to_string())?;
    rows.collect::<Result<Vec<_>, _>>()
        .map_err(|error| error.to_string())
}

/// 이 Mac 이 직접 기록한 사용률 (다른 Mac 에서 들여온 것은 뺀다). 계정 ID 는 `account_key` 로 바꾼다.
fn local_samples(
    connection: &Connection,
    accounts: &[(String, String)],
) -> Result<Vec<SampleRow>, String> {
    let mut statement = connection
        .prepare(
            "SELECT window, at, used_percent, resets_at FROM usage_samples
             WHERE account_id = ?1 AND source NOT LIKE 'sync:%' ORDER BY at",
        )
        .map_err(|error| error.to_string())?;
    let mut samples = Vec::new();
    for (account_id, key) in accounts {
        let rows = statement
            .query_map(params![account_id], |row| {
                Ok(SampleRow {
                    account: key.clone(),
                    window: row.get(0)?,
                    at: row.get(1)?,
                    used_percent: row.get(2)?,
                    resets_at: row.get(3)?,
                })
            })
            .map_err(|error| error.to_string())?;
        for row in rows {
            samples.push(row.map_err(|error| error.to_string())?);
        }
    }
    Ok(samples)
}

/// 폴더 안의 다른 Mac 파일을 모두 들여온다. 새로 들여온 사용률 기록 수를 돌려준다.
fn import_all(
    connection: &mut Connection,
    devices_dir: &Path,
    own_id: &str,
    accounts: &[(String, String)],
) -> Result<usize, String> {
    let entries = fs::read_dir(devices_dir).map_err(|error| error.to_string())?;
    let mut imported = 0;
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().to_string();
        // 아직 내려받지 않은 iCloud 파일은 ".<이름>.icloud" 로 보인다 → 내려받기를 부탁하고 다음 번에 읽는다
        if name.starts_with('.') && name.ends_with(".json.icloud") {
            let _ = std::process::Command::new("/usr/bin/brctl")
                .arg("download")
                .arg(entry.path())
                .output();
            continue;
        }
        let Some(file_id) = name.strip_suffix(".json") else {
            continue;
        };
        if file_id == own_id || name.starts_with('.') {
            continue;
        }
        match import_file(connection, &entry.path(), own_id, accounts) {
            Ok(count) => imported += count,
            Err(error) => crate::diag::log(&format!("sync: {name} 를 읽지 못함: {error}")),
        }
    }
    Ok(imported)
}

/// 다른 Mac 파일 하나를 들여온다. 지난번에 읽은 뒤로 바뀌지 않았으면 건너뛴다.
fn import_file(
    connection: &mut Connection,
    path: &Path,
    own_id: &str,
    accounts: &[(String, String)],
) -> Result<usize, String> {
    // 바뀌었는지는 내용의 해시로 본다 (수정 시각·크기는 같은데 내용만 바뀔 수 있다)
    let text = fs::read(path).map_err(|error| error.to_string())?;
    let digest: String = Sha256::digest(&text)
        .iter()
        .take(16)
        .map(|byte| format!("{byte:02x}"))
        .collect();
    // 계정 목록이 바뀌면(새 계정에 로그인 등) 같은 파일이라도 다시 맞춰 봐야 한다
    let keys: Vec<&str> = accounts.iter().map(|(_, key)| key.as_str()).collect();
    let stamp = format!("{digest}|{}", keys.join(","));
    let seen_key = format!(
        "sync-seen:{}",
        path.file_name().unwrap_or_default().to_string_lossy()
    );
    let seen: Option<String> = connection
        .query_row(
            "SELECT value FROM meta WHERE key = ?1",
            params![seen_key],
            |row| row.get(0),
        )
        .optional()
        .map_err(|error| error.to_string())?;
    if seen.as_deref() == Some(stamp.as_str()) {
        return Ok(0);
    }

    let file: DeviceFile = serde_json::from_slice(&text).map_err(|error| error.to_string())?;
    if file.format > FORMAT || file.device_id == own_id {
        return Ok(0);
    }

    let transaction = connection
        .transaction()
        .map_err(|error| error.to_string())?;
    transaction
        .execute(
            "DELETE FROM remote_token_usage WHERE device = ?1",
            params![file.device_id],
        )
        .map_err(|error| error.to_string())?;
    {
        let mut insert = transaction
            .prepare(
                "INSERT OR REPLACE INTO remote_token_usage
                     (device, provider, day, hour, model, project, session, input, output,
                      cache_write, cache_read, reasoning, total, cache_write_1h)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14)",
            )
            .map_err(|error| error.to_string())?;
        for row in &file.tokens {
            insert
                .execute(params![
                    file.device_id,
                    row.provider,
                    row.day,
                    row.hour,
                    row.model,
                    row.project,
                    row.session,
                    row.input,
                    row.output,
                    row.cache_write,
                    row.cache_read,
                    row.reasoning,
                    row.total,
                    row.cache_write_1h
                ])
                .map_err(|error| error.to_string())?;
        }
    }

    let mut imported = 0;
    {
        let source = format!("{SYNC_SOURCE_PREFIX}{}", file.device_id);
        let mut insert = transaction
            .prepare(
                "INSERT OR IGNORE INTO usage_samples (account_id, window, at, used_percent, source, resets_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            )
            .map_err(|error| error.to_string())?;
        for sample in &file.samples {
            if sample.window != "weekly" && sample.window != "session" {
                continue;
            }
            for (account_id, _) in accounts.iter().filter(|(_, key)| *key == sample.account) {
                imported += insert
                    .execute(params![
                        account_id,
                        sample.window,
                        sample.at,
                        sample.used_percent,
                        source,
                        sample.resets_at
                    ])
                    .map_err(|error| error.to_string())?;
            }
        }
    }

    transaction
        .execute(
            "INSERT OR REPLACE INTO sync_devices (device_id, name, updated_at) VALUES (?1, ?2, ?3)",
            params![
                file.device_id,
                file.device_name,
                file.updated_at.to_rfc3339()
            ],
        )
        .map_err(|error| error.to_string())?;
    transaction
        .execute(
            "INSERT OR REPLACE INTO meta (key, value) VALUES (?1, ?2)",
            params![seen_key, stamp],
        )
        .map_err(|error| error.to_string())?;
    transaction.commit().map_err(|error| error.to_string())?;
    Ok(imported)
}

/// 합치기를 끄면 다른 Mac 에서 들여온 것을 모두 지운다 (이 Mac 의 기록과 iCloud 의 파일은 그대로).
pub fn forget_remote(connection: &Connection) -> Result<(), String> {
    ensure_schema(connection)?;
    let has_remote: bool = connection
        .query_row(
            "SELECT EXISTS (SELECT 1 FROM sync_devices) OR EXISTS (SELECT 1 FROM remote_token_usage)",
            [],
            |row| row.get(0),
        )
        .map_err(|error| error.to_string())?;
    if !has_remote {
        return Ok(());
    }
    connection
        .execute_batch(
            "DELETE FROM remote_token_usage;
             DELETE FROM sync_devices;
             DELETE FROM usage_samples WHERE source LIKE 'sync:%';
             DELETE FROM meta WHERE key LIKE 'sync-seen:%' OR key = 'sync-exported';",
        )
        .map_err(|error| error.to_string())
}

/// 화면에 보일 이 Mac 의 이름 (시스템 설정 > 일반 > 정보의 이름)
pub fn device_name() -> String {
    std::process::Command::new("/usr/sbin/scutil")
        .args(["--get", "ComputerName"])
        .output()
        .ok()
        .filter(|output| output.status.success())
        .map(|output| String::from_utf8_lossy(&output.stdout).trim().to_string())
        .filter(|name| !name.is_empty())
        .unwrap_or_else(|| "Mac".to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir(name: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("ai-usage-sync-{name}-{}", uuid::Uuid::new_v4()));
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    /// 토큰 한 줄과 사용률 한 줄이 있는 Mac 하나
    fn mac(account_id: &str, total: i64, sample_at: i64, percent: f64) -> Connection {
        let connection = Connection::open_in_memory().unwrap();
        ensure_schema(&connection).unwrap();
        connection
            .execute(
                "INSERT INTO token_usage (provider, day, hour, model, project, session, input, output, cache_write, cache_read, reasoning, total, cache_write_1h)
                 VALUES ('claude', '2026-12-20', 10, 'claude-opus-5-5', '/w', ?1, 0, ?2, 0, 0, 0, ?2, 0)",
                params![format!("s-{account_id}"), total],
            )
            .unwrap();
        connection
            .execute(
                "INSERT INTO usage_samples (account_id, window, at, used_percent, source, resets_at)
                 VALUES (?1, 'weekly', ?2, ?3, 'live', 2000000000)",
                params![account_id, sample_at, percent],
            )
            .unwrap();
        connection
    }

    fn claude_total(connection: &Connection) -> i64 {
        connection
            .query_row(
                "SELECT SUM(total) FROM (SELECT total FROM token_usage UNION ALL SELECT total FROM remote_token_usage)",
                [],
                |row| row.get(0),
            )
            .unwrap()
    }

    #[test]
    fn two_macs_end_up_with_the_same_totals_and_history() {
        let dir = temp_dir("two");
        // 같은 계정(키 "k1")이 두 Mac 에서 서로 다른 계정 ID 로 등록돼 있다
        let mut book = mac("book-id", 100, 1_000, 10.0);
        let mut mini = mac("mini-id", 40, 2_000, 15.0);
        let book_accounts = [("book-id".to_string(), "k1".to_string())];
        let mini_accounts = [("mini-id".to_string(), "k1".to_string())];

        sync(&mut book, &dir, "MacBook", &book_accounts).unwrap();
        let report = sync(&mut mini, &dir, "Mac mini", &mini_accounts).unwrap();
        assert_eq!(report.devices, vec!["MacBook".to_string()]);
        assert_eq!(report.imported_samples, 1);
        let report = sync(&mut book, &dir, "MacBook", &book_accounts).unwrap();
        assert_eq!(report.devices, vec!["Mac mini".to_string()]);

        assert_eq!(claude_total(&book), 140);
        assert_eq!(claude_total(&mini), 140);
        let samples = |connection: &Connection, id: &str| -> Vec<(i64, f64)> {
            let mut statement = connection
                .prepare(
                    "SELECT at, used_percent FROM usage_samples WHERE account_id = ?1 ORDER BY at",
                )
                .unwrap();
            statement
                .query_map(params![id], |row| Ok((row.get(0)?, row.get(1)?)))
                .unwrap()
                .map(Result::unwrap)
                .collect()
        };
        assert_eq!(
            samples(&book, "book-id"),
            vec![(1_000, 10.0), (2_000, 15.0)]
        );
        assert_eq!(
            samples(&mini, "mini-id"),
            vec![(1_000, 10.0), (2_000, 15.0)]
        );

        // 다시 합쳐도 두 번 세지 않고, 들여온 기록을 되돌려 보내지도 않는다
        sync(&mut mini, &dir, "Mac mini", &mini_accounts).unwrap();
        sync(&mut book, &dir, "MacBook", &book_accounts).unwrap();
        assert_eq!(claude_total(&book), 140);
        assert_eq!(samples(&book, "book-id").len(), 2);
    }

    #[test]
    fn remote_totals_are_replaced_not_added_when_the_other_mac_grows() {
        let dir = temp_dir("grow");
        let mut book = mac("b", 100, 1_000, 10.0);
        let mut mini = mac("m", 40, 2_000, 15.0);
        sync(&mut mini, &dir, "Mac mini", &[]).unwrap();
        sync(&mut book, &dir, "MacBook", &[]).unwrap();
        assert_eq!(claude_total(&book), 140);

        // 맥미니에서 같은 세션에 20 토큰을 더 썼다
        mini.execute("UPDATE token_usage SET total = 60, output = 60", [])
            .unwrap();
        sync(&mut mini, &dir, "Mac mini", &[]).unwrap();
        sync(&mut book, &dir, "MacBook", &[]).unwrap();
        assert_eq!(claude_total(&book), 160);
    }

    #[test]
    fn unchanged_data_is_not_written_again() {
        let dir = temp_dir("same");
        let mut book = mac("b", 100, 1_000, 10.0);
        assert!(sync(&mut book, &dir, "MacBook", &[]).unwrap().exported);
        assert!(!sync(&mut book, &dir, "MacBook", &[]).unwrap().exported);
    }

    #[test]
    fn forgetting_removes_only_what_came_from_other_macs() {
        let dir = temp_dir("forget");
        let accounts = [("b".to_string(), "k".to_string())];
        let mut book = mac("b", 100, 1_000, 10.0);
        let mut mini = mac("m", 40, 2_000, 15.0);
        sync(
            &mut mini,
            &dir,
            "Mac mini",
            &[("m".to_string(), "k".to_string())],
        )
        .unwrap();
        sync(&mut book, &dir, "MacBook", &accounts).unwrap();
        forget_remote(&book).unwrap();
        assert_eq!(claude_total(&book), 100);
        let count: i64 = book
            .query_row("SELECT COUNT(*) FROM usage_samples", [], |row| row.get(0))
            .unwrap();
        assert_eq!(count, 1);
    }

    /// iCloud 접근 허용 창이 떠 있으면 macOS 는 그 폴더 읽기를 답할 때까지 붙잡아 둔다.
    /// 읽으면 멈추는 FIFO 로 그 상황을 흉내 내서, 합치기가 멈춰 있는 동안에도
    /// 같은 DB 에 토큰 집계를 쓸 수 있는지(합치기가 DB 를 잠그고 있지 않은지) 본다.
    #[test]
    fn a_stuck_sync_does_not_hold_up_token_counting() {
        use std::io::Write;
        let root = temp_dir("stuck");
        let db_path = root.join("usage.db");
        let sync_dir = root.join("icloud");
        fs::create_dir_all(sync_dir.join("devices")).unwrap();
        let fifo = sync_dir.join("devices/other-mac.json");
        assert!(
            std::process::Command::new("/usr/bin/mkfifo")
                .arg(&fifo)
                .status()
                .unwrap()
                .success()
        );

        let stuck = {
            let (db_path, sync_dir) = (db_path.clone(), sync_dir.clone());
            std::thread::spawn(move || {
                let mut connection = Connection::open(&db_path).unwrap();
                sync(&mut connection, &sync_dir, "MacBook", &[])
            })
        };
        // 합치기가 내보내기를 마치고 FIFO 읽기에서 멈출 때까지 기다린다
        let own_file = |dir: &Path| {
            fs::read_dir(dir.join("devices"))
                .unwrap()
                .flatten()
                .any(|entry| entry.file_name() != "other-mac.json")
        };
        for _ in 0..100 {
            if own_file(&sync_dir) {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        assert!(own_file(&sync_dir), "내보내기는 먼저 끝난다");
        std::thread::sleep(std::time::Duration::from_millis(200));
        assert!(
            !stuck.is_finished(),
            "합치기는 FIFO 를 읽다가 멈춰 있어야 한다"
        );

        // 멈춰 있는 동안 토큰 집계가 같은 DB 에 쓰고 합계를 읽을 수 있다
        let logs = root.join("logs");
        fs::create_dir_all(&logs).unwrap();
        let line = serde_json::json!({
            "type": "assistant", "timestamp": "2026-12-28T10:00:00Z", "cwd": "/w",
            "sessionId": "s1", "requestId": "r1",
            "message": { "id": "m1", "model": "claude-opus-5-5",
                "usage": { "input_tokens": 7, "output_tokens": 5,
                           "cache_creation_input_tokens": 0, "cache_read_input_tokens": 0 } }
        });
        fs::write(logs.join("session.jsonl"), format!("{line}\n")).unwrap();
        let started = std::time::Instant::now();
        crate::tokens::scan(
            &db_path,
            &crate::tokens::LogDirs {
                claude: vec![logs],
                codex: vec![],
            },
        )
        .unwrap();
        assert!(started.elapsed() < std::time::Duration::from_secs(3));
        let history = crate::history::History::open(&db_path).unwrap();
        assert_eq!(history.token_totals("2026-12-28").unwrap()[0].total, 12);
        assert!(!stuck.is_finished());

        // 허용을 누른 것처럼 풀어 주면 합치기도 끝난다 (깨진 파일이라 건너뛴다)
        fs::OpenOptions::new()
            .write(true)
            .open(&fifo)
            .unwrap()
            .write_all(b"not json")
            .unwrap();
        assert!(stuck.join().unwrap().is_ok());
    }

    #[test]
    fn account_key_needs_org_and_email_and_hides_the_email() {
        let mut claude = Account::new_claude(&[]);
        claude.org_id = Some("org-1".into());
        let key = account_key(&claude, Some(" Me@Example.com ")).unwrap();
        assert_eq!(key, account_key(&claude, Some("me@example.com")).unwrap());
        assert!(!key.contains("example"));
        assert_eq!(account_key(&claude, None), None);
        claude.org_id = None;
        assert_eq!(account_key(&claude, Some("me@example.com")), None);
    }
}
