//! 진단 로그: 조회가 실패했을 때 무슨 일이 있었는지 파일에 남긴다. 설치된 앱(릴리스 빌드)에서도 남는다.
//!
//! - 위치: `~/Library/Logs/io.github.jinho-waah.ai-usage/refresh.log`
//! - 512KB 를 넘으면 `refresh.log.1` 로 옮기고 새로 쓴다 (파일은 최대 두 개).
//! - 실패와 복구만 남긴다. 이메일·조직 이름 같은 개인정보와 응답 본문은 넣지 않는다.

use std::io::Write;
use std::path::PathBuf;
use std::sync::{Mutex, OnceLock};

const MAX_BYTES: u64 = 512 * 1024;

static PATH: OnceLock<PathBuf> = OnceLock::new();
/// 여러 작업이 동시에 써도 줄이 섞이지 않게
static WRITING: Mutex<()> = Mutex::new(());

/// 앱을 켤 때 한 번 부른다. 폴더가 없으면 만든다.
pub fn init(dir: PathBuf) {
    let _ = std::fs::create_dir_all(&dir);
    let _ = PATH.set(dir.join("refresh.log"));
}

/// 한 줄을 남긴다. 개발 빌드에서는 터미널에도 찍는다.
pub fn log(message: &str) {
    if cfg!(debug_assertions) {
        eprintln!("[ai-usage] {message}");
    }
    let Some(path) = PATH.get() else {
        return;
    };
    let _guard = WRITING
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    if std::fs::metadata(path).is_ok_and(|meta| meta.len() > MAX_BYTES) {
        let _ = std::fs::rename(path, path.with_extension("log.1"));
    }
    if let Ok(mut file) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)
    {
        let _ = writeln!(
            file,
            "{} {message}",
            chrono::Local::now().format("%Y-%m-%d %H:%M:%S")
        );
    }
}
