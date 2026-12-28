//! 앱 전체에서 쓰는 데이터 구조를 모아 둔 파일.
//!
//! Rust 메모
//! - `struct` 는 여러 값을 묶은 자료형, `enum` 은 "여러 경우 중 하나"를 나타내는 자료형이다.
//! - `#[derive(Serialize)]` 를 붙이면 그 자료형을 JSON 으로 바꿀 수 있다.
//!   Tauri 는 Rust 함수의 반환값을 JSON 으로 바꿔서 React 화면으로 보내므로,
//!   화면에 보낼 자료형에는 모두 `Serialize` 가 붙어 있다.
//! - `#[serde(rename_all = "camelCase")]` 는 Rust 식 이름(`used_percent`)을
//!   TypeScript 식 이름(`usedPercent`)으로 바꿔서 내보내라는 뜻이다.

use chrono::{DateTime, Duration, Utc};
use serde::{Deserialize, Serialize};

use crate::history::Sample;

/// 사용량이 시간 진행보다 이만큼(%p) 이상 앞서면 "빨리 쓰는 중"으로 보고 빨강으로 표시한다.
pub const PACE_MARGIN_PERCENT: f64 = 5.0;

/// 사용량을 어디서 가져오는지.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum Provider {
    Claude,
    Codex,
}

/// 메뉴바에서 계정을 구분하는 표시 종류.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum LabelKind {
    /// 계정 이름을 그대로 메뉴바에 보여 준다 (예: "W1"). 예전 설정 파일의 "alias" 도 이것으로 읽는다.
    #[serde(alias = "alias")]
    Name,
    /// 직접 넣은 짧은 글자나 이모지, 4글자까지 (예: "C", "💼"). 메뉴바에는 이름과 같은 글꼴로 그린다.
    Emoji,
    /// 계정 색으로 칠한 작은 점
    Dot,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct AccountLabel {
    pub kind: LabelKind,
    /// 이모지 글자. `Name`·`Dot` 이면 쓰지 않는다.
    #[serde(default)]
    pub text: String,
}

/// 하나의 사용량 창(주간 또는 5시간 세션).
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UsageWindow {
    /// 사용한 비율 (0~100)
    pub used_percent: f64,
    /// 이 창이 리셋되는 시각 (UTC). 아직 이번 창을 한 번도 안 썼으면 서버가 알려 주지 않는다(`None`).
    pub resets_at: Option<DateTime<Utc>>,
    /// 창의 길이(초). 주간 = 604800, 5시간 = 18000
    pub window_seconds: i64,
    /// (계산값) 창이 시작된 뒤 시간이 얼마나 지났는지 (0~100). 메뉴바 막대의 시간 눈금 위치.
    /// 리셋 시각을 모르면 `None` 이고, 이때는 눈금을 그리지 않는다.
    pub elapsed_percent: Option<f64>,
    /// (계산값) 사용량이 시간 진행보다 `PACE_MARGIN_PERCENT` 이상 앞서는지. true 면 빨강.
    pub ahead_of_pace: bool,
    /// (계산값) 쉰 시간을 뺀 이 주기의 쓰던 속도로 계속 쓰면 한도를 다 쓰는 시각.
    /// 지금 쓰는 중이고(사용량이 30분 안에 올랐고) 리셋 전에 바닥날 때만 있다.
    pub runs_out_at: Option<DateTime<Utc>>,
}

/// 사용량이 이 시간(초) 넘게 그대로면 쉬는 중으로 본다.
/// 1%p 오르는 데 이보다 오래 걸린 구간도, 넘는 시간은 쉰 것으로 보고 소진 예측에서 뺀다.
/// (실제 기록으로 10~45분을 견줘 봤을 때 20~30분이 가장 잘 맞았다)
const IDLE_AFTER_SECONDS: f64 = 30.0 * 60.0;
/// 이 주기에 이만큼(%) 쓰기 전에는 소진 시각을 예측하지 않는다. 몇 번 오른 것만 보고는 속도가 크게 튄다.
const MIN_USED_FOR_FORECAST: f64 = 3.0;
/// 리셋 직전(창 길이의 이 비율 안)에 바닥나는 정도면 "리셋 전에 다 쓴다"고 하지 않는다. 주간이면 약 3.4시간.
const RUN_OUT_MARGIN: f64 = 0.02;
/// 기록의 리셋 시각이 지금 창의 리셋 시각과 이만큼(초) 넘게 다르면 다른 주기의 기록이다. (Codex 는 몇 분씩 흔들린다)
const SAME_CYCLE_TOLERANCE_SECONDS: i64 = 60 * 60;

impl UsageWindow {
    /// 원본 값으로 만들고, 시간 진행·페이스·소진 예측은 `now` 기준으로 계산해 둔다.
    /// `changes` 는 기록 DB 에 남은 이 창의 사용률 변화(시간순)이고, 소진 예측에서 쉰 시간을 가리는 데 쓴다.
    /// 다른 주기의 기록이 섞여 있어도 이 주기 것만 골라 쓴다.
    pub fn new(
        used_percent: f64,
        resets_at: Option<DateTime<Utc>>,
        window_seconds: i64,
        now: DateTime<Utc>,
        changes: &[Sample],
    ) -> Self {
        let used_percent = used_percent.clamp(0.0, 100.0);
        // `map`: 리셋 시각이 있을 때만 계산하고, 없으면 None 그대로 둔다.
        let elapsed_percent = resets_at.map(|resets_at| {
            let started_at = resets_at - Duration::seconds(window_seconds);
            let elapsed_seconds = (now - started_at).num_seconds() as f64;
            (elapsed_seconds / window_seconds as f64 * 100.0).clamp(0.0, 100.0)
        });
        // `and_then`: 리셋 시각이 있고, 그 안에서도 예측할 수 있을 때만 값이 생긴다.
        let runs_out_at = resets_at.and_then(|resets_at| {
            forecast_run_out(used_percent, resets_at, window_seconds, now, changes)
        });
        UsageWindow {
            used_percent,
            resets_at,
            window_seconds,
            elapsed_percent,
            ahead_of_pace: elapsed_percent
                .is_some_and(|elapsed| used_percent >= elapsed + PACE_MARGIN_PERCENT),
            runs_out_at,
        }
    }
}

/// 소진 예측: 이 주기에 실제로 쓰던 시간만으로 속도를 재고, 그 속도로 지금부터 계속 쓰면 언제 100% 에 닿는지.
///
/// - 쓴 시간: 기록 사이마다 "오른 %p × 30분"까지만 센다. 그보다 오래 걸렸으면 넘는 시간은 쉰 것이다.
///   (주기 시작부터 첫 기록까지, 앱이 꺼져 있다가 한꺼번에 오른 구간도 같은 규칙이다)
/// - 속도 = 지금 사용률 ÷ 쓴 시간, 남은 시간 = 쓴 시간 × (100 − 사용률) ÷ 사용률.
///   예전에는 쓴 시간 대신 주기가 시작된 뒤 지난 시간을 그대로 써서, 쉬는 시간까지 평균에 섞였다.
/// - 지금 쉬는 중이면(30분 넘게 그대로) 예측하지 않는다. 지금 쓰는 속도가 없다.
/// - 리셋보다 앞서 바닥날 때만 시각을 돌려준다.
fn forecast_run_out(
    used_percent: f64,
    resets_at: DateTime<Utc>,
    window_seconds: i64,
    now: DateTime<Utc>,
    changes: &[Sample],
) -> Option<DateTime<Utc>> {
    if !(MIN_USED_FOR_FORECAST..100.0).contains(&used_percent) {
        return None;
    }
    let started_at = resets_at - Duration::seconds(window_seconds);
    let this_cycle: Vec<(DateTime<Utc>, f64)> = changes
        .iter()
        .filter(|sample| {
            sample.at >= started_at
                && sample.at <= now
                && sample.resets_at.is_none_or(|reset| {
                    (reset - resets_at).num_seconds().abs() <= SAME_CYCLE_TOLERANCE_SECONDS
                })
        })
        .map(|sample| (sample.at, sample.used_percent))
        .collect();
    // 이 주기 기록이 없으면 언제 썼는지 모르니 예측하지 않는다.
    let (last_change, _) = *this_cycle.last()?;
    if (now - last_change).num_seconds() as f64 > IDLE_AFTER_SECONDS {
        return None;
    }

    let mut active_seconds = 0.0;
    let (mut previous_at, mut previous_percent) = (started_at, 0.0);
    // 마지막 기록부터 지금까지도 한 구간으로 센다 (다음 1%p 를 쓰는 중이다)
    for (at, percent) in this_cycle.into_iter().chain([(now, used_percent)]) {
        let gap = (at - previous_at).num_seconds().max(0) as f64;
        let rise = (percent - previous_percent).max(1.0);
        active_seconds += gap.min(rise * IDLE_AFTER_SECONDS);
        (previous_at, previous_percent) = (at, percent);
    }

    let seconds_to_full = active_seconds * (100.0 - used_percent) / used_percent;
    let runs_out_at = now + Duration::seconds(seconds_to_full as i64);
    let margin = Duration::seconds((window_seconds as f64 * RUN_OUT_MARGIN) as i64);
    (runs_out_at < resets_at - margin).then_some(runs_out_at)
}

/// 서비스가 알려 준 사용량 창 하나의 원래 값 (시간 진행은 아직 계산하지 않은 상태)
#[derive(Debug, Clone, PartialEq)]
pub struct RawWindow {
    pub percent: f64,
    pub resets_at: Option<DateTime<Utc>>,
}

/// 서비스(Claude, Codex)에서 한 번 받아 온 사용량
#[derive(Debug, Clone, PartialEq, Default)]
pub struct UsageReading {
    pub weekly: Option<RawWindow>,
    /// 5시간 세션. 이 한도가 없는 플랜이면 `None`.
    pub session: Option<RawWindow>,
    /// 모델별 주간 한도 (예: Fable 2%)
    pub models: Vec<ModelUsage>,
}

/// 계정 상태. 팝오버 카드에 안내 문구와 버튼을 띄울 때 쓴다.
/// JSON 으로는 `{"kind":"ok"}`, `{"kind":"error","message":"..."}` 처럼 나간다.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum AccountStatus {
    /// 정상
    Ok,
    /// 첫 데이터를 기다리는 중
    Loading,
    /// 로그인이 필요함 (아직 로그인하지 않았거나 세션이 만료됨)
    NeedsLogin,
    /// claude.ai 의 봇 확인(Cloudflare)을 통과해야 함
    Challenge,
    /// 그 밖의 오류
    Error { message: String },
}

/// 모델별 주간 한도 (예: Opus 12%)
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct ModelUsage {
    pub name: String,
    pub used_percent: f64,
}

/// 한도를 넘긴 뒤 추가로 쓴 사용량(Extra usage)과 크레딧.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct ExtraUsage {
    /// 이번 달에 쓴 금액
    pub used: f64,
    /// 월 한도. 없으면 `None` (JSON 에서는 null)
    pub limit: Option<f64>,
    /// 통화 (예: "USD")
    pub currency: String,
}

/// 미니 추세 차트의 점 하나.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TrendPoint {
    pub at: DateTime<Utc>,
    pub percent: f64,
}

/// 계정 하나의 사용량.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AccountUsage {
    pub id: String,
    pub provider: Provider,
    /// 사용자가 붙인 이름 (예: "개인")
    pub name: String,
    /// 로그인한 계정 이메일. 카드에서 이름 옆에 흐리게 보여 준다. 모르면 `None`.
    pub email: Option<String>,
    pub label: AccountLabel,
    /// 계정 색 ("#RRGGBB"). 색 점 라벨과 차트에 쓴다.
    pub color: String,
    /// 플랜 이름 (예: "Ultra", "Max", "Pro")
    pub plan: Option<String>,
    pub weekly: Option<UsageWindow>,
    /// 5시간 세션 한도. 이 한도가 없는 플랜이면 `None`.
    pub session: Option<UsageWindow>,
    pub models: Vec<ModelUsage>,
    pub extra: Option<ExtraUsage>,
    /// 이번 달 Claude API 비용 (이 계정에 Admin API 키가 있을 때만)
    pub api_cost: Option<crate::api_cost::MonthCost>,
    /// 미니 그래프: 최근 7일 동안 쓴 양(누적). 리셋 때 0% 로 떨어진다.
    pub trend: Vec<TrendPoint>,
    /// 미니 그래프 가로축: 최근 7일의 시작과 끝(지금). 모든 계정이 같은 시간축이다.
    pub trend_start: Option<DateTime<Utc>>,
    pub trend_end: Option<DateTime<Utc>>,
    pub status: AccountStatus,
    /// 마지막으로 사용량을 받아 온 시각. 아직 못 받았으면 `None`.
    pub updated_at: Option<DateTime<Utc>>,
}

impl AccountUsage {
    /// 메뉴바에 보여 줄 대표 창. 주간이 있으면 주간, 없으면 세션.
    pub fn primary_window(&self) -> Option<&UsageWindow> {
        self.weekly.as_ref().or(self.session.as_ref())
    }
}

/// 서비스 상태 (status.claude.com 등)
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum ServiceState {
    Operational,
    Degraded,
    Outage,
    Unknown,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ServiceStatus {
    pub name: String,
    pub state: ServiceState,
}

/// 브랜드(Claude 전체, Codex 전체)별 누적 토큰. 이 Mac 의 Claude Code·Codex 로그 기준.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct BrandTokens {
    pub provider: Provider,
    /// 캐시를 포함한 합계
    pub total: u64,
    /// 캐시를 뺀 입력
    pub input: u64,
    pub output: u64,
    pub cache_write: u64,
    pub cache_read: u64,
    /// 추론 토큰 (Codex, 출력에 포함된 값)
    pub reasoning: u64,
    /// 오늘(로컬 날짜) 합계
    pub today: u64,
    /// 기록이 시작된 날 ("YYYY-MM-DD")
    pub since: Option<String>,
    /// API 가격으로 냈다면 들었을 금액 (추정, 달러): 누적과 이번 달. 가격을 아는 모델이 하나도 없으면 `None`.
    pub api_cost_total_usd: Option<f64>,
    pub api_cost_month_usd: Option<f64>,
    /// 가격표에 없는 모델이라 금액에서 뺀 토큰 수
    pub unpriced_tokens: u64,
}

/// 팝오버 아래쪽 요약.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Summary {
    /// 브랜드별 누적 토큰 (Claude, Codex 순)
    pub tokens: Vec<BrandTokens>,
    /// 로그를 집계하는 중이면 true
    pub tokens_scanning: bool,
    /// iCloud Drive 로 합쳐진 다른 Mac 들의 이름. 비어 있으면 이 Mac 의 기록만이다.
    pub synced_devices: Vec<String>,
    pub services: Vec<ServiceStatus>,
}

/// 한 번 갱신했을 때의 전체 상태. 메뉴바와 팝오버는 모두 이것을 그린다.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Snapshot {
    pub accounts: Vec<AccountUsage>,
    pub summary: Summary,
    pub updated_at: DateTime<Utc>,
}

#[cfg(test)]
mod tests {
    use super::*;

    const WEEK: i64 = 604_800;

    /// 기록 한 줄: `minutes_ago` 분 전에 `percent` %
    fn change(now: DateTime<Utc>, minutes_ago: i64, percent: f64) -> Sample {
        Sample {
            at: now - Duration::minutes(minutes_ago),
            used_percent: percent,
            resets_at: None,
        }
    }

    /// 1%p 를 `minutes` 분마다 써서 지금 `used` % 가 된 기록 (마지막으로 오른 때가 지금)
    fn steady(now: DateTime<Utc>, used: i64, minutes: i64) -> Vec<Sample> {
        (1..=used)
            .map(|k| change(now, minutes * (used - k), k as f64))
            .collect()
    }

    #[test]
    fn forecast_leaves_out_idle_time() {
        let now = Utc::now();
        // 7일 창이 3.5일 지났다. 3일 넘게 안 쓰다가, 마지막 5시간 동안 6분에 1%p 씩 50% 를 썼다.
        let resets_at = Some(now + Duration::seconds(WEEK / 2));
        let mut changes = vec![Sample {
            at: now - Duration::seconds(WEEK / 2 - 60),
            used_percent: 0.0,
            resets_at,
        }];
        changes.extend((1..=50).map(|k| change(now, 300 - 6 * k, k as f64)));
        let window = UsageWindow::new(50.0, resets_at, WEEK, now, &changes);
        // 쓴 시간 = 리셋 뒤 0% 기록까지 1분 + 첫 1%p 까지 30분(넘는 3일은 쉰 시간) + 6분 × 49 = 5시간 25분.
        // 같은 속도로 남은 50% 를 쓰면 5시간 25분 뒤에 바닥난다.
        // (지난 시간을 다 넣어 평균을 내던 예전 계산으로는 리셋 때 딱 100% 라서 예측이 없었다)
        let runs_out = window.runs_out_at.expect("리셋 전에 바닥남");
        assert_eq!((runs_out - now).num_minutes(), 325);
    }

    #[test]
    fn no_forecast_while_resting() {
        let now = Utc::now();
        let resets_at = Some(now + Duration::days(3));
        // 6분에 1%p 씩 40% 까지 쓰고, 마지막으로 오른 지 29분 → 아직 쓰는 중
        let changes: Vec<Sample> = steady(now, 40, 6)
            .into_iter()
            .map(|sample| Sample {
                at: sample.at - Duration::minutes(29),
                ..sample
            })
            .collect();
        let working = UsageWindow::new(40.0, resets_at, WEEK, now, &changes);
        assert!(working.runs_out_at.is_some());
        // 2분 더 지나 31분째 그대로 → 쉬는 중이라 예측하지 않는다
        let later = now + Duration::minutes(2);
        let resting = UsageWindow::new(40.0, resets_at, WEEK, later, &changes);
        assert_eq!(resting.runs_out_at, None);
    }

    #[test]
    fn forecast_counts_unseen_jumps_and_skips_other_cycles() {
        let now = Utc::now();
        let resets_at = Some(now + Duration::seconds(WEEK / 2));
        let started_at = now - Duration::seconds(WEEK / 2);
        let changes = vec![
            // 리셋 직후인데 서버가 아직 지난 주기 값을 준 기록 (리셋 시각이 7일 다르다) → 빼고 본다
            Sample {
                at: started_at + Duration::seconds(30),
                used_percent: 100.0,
                resets_at: Some(started_at),
            },
            // 앱이 꺼져 있는 동안 40% 까지 올랐고, 10분 뒤 41% 가 됐다
            change(now, 10, 40.0),
            change(now, 0, 41.0),
        ];
        let window = UsageWindow::new(41.0, resets_at, WEEK, now, &changes);
        // 한꺼번에 오른 40%p 는 1%p 에 30분씩(20시간)까지만 쓴 시간으로 센다. 쓴 시간 = 20시간 10분
        let active = (20 * 3600 + 10 * 60) as f64;
        let runs_out = window.runs_out_at.expect("리셋 전에 바닥남");
        assert_eq!(
            (runs_out - now).num_seconds(),
            (active * 59.0 / 41.0) as i64
        );
    }

    #[test]
    fn forecast_only_when_it_comes_well_before_the_reset() {
        let now = Utc::now();
        // 10분에 1%p 씩 40% → 쓴 시간 7시간(첫 1%p 30분 + 10분 × 39), 남은 60% 는 10.5시간 뒤에 바닥난다
        let changes = steady(now, 40, 10);
        let resets_in = |hours: i64| Some(now + Duration::hours(hours));
        let early = UsageWindow::new(40.0, resets_in(14), WEEK, now, &changes);
        assert_eq!(
            early.runs_out_at.map(|at| (at - now).num_minutes()),
            Some(630)
        );
        // 리셋 직전(주간이면 3.4시간 안)에나 바닥날 정도면 알리지 않는다
        let barely = UsageWindow::new(40.0, resets_in(12), WEEK, now, &changes);
        assert_eq!(barely.runs_out_at, None);
        // 리셋 뒤에 바닥나면 알리지 않는다
        let after = UsageWindow::new(40.0, resets_in(10), WEEK, now, &changes);
        assert_eq!(after.runs_out_at, None);

        // 3% 도 안 썼으면 속도가 튀어서 예측하지 않는다
        let little = UsageWindow::new(2.0, resets_in(48), WEEK, now, &steady(now, 2, 1));
        assert_eq!(little.runs_out_at, None);
        // 이미 다 썼으면 예측할 것이 없다
        let full = UsageWindow::new(100.0, resets_in(48), WEEK, now, &steady(now, 100, 1));
        assert_eq!(full.runs_out_at, None);
        // 이 주기 기록이 없으면 언제 썼는지 몰라서 예측하지 않는다
        let unknown = UsageWindow::new(40.0, resets_in(48), WEEK, now, &[]);
        assert_eq!(unknown.runs_out_at, None);
    }

    #[test]
    fn elapsed_and_pace_are_computed_from_reset_time() {
        let now = Utc::now();
        // 7일짜리 창이 3.5일 뒤에 리셋 → 정확히 절반(50%) 지남
        let resets_at = Some(now + Duration::seconds(302_400));
        let calm = UsageWindow::new(52.0, resets_at, 604_800, now, &[]);
        assert!((calm.elapsed_percent.unwrap() - 50.0).abs() < 0.01);
        assert!(!calm.ahead_of_pace, "52% < 50% + 5%p 이므로 빨강이 아님");

        let fast = UsageWindow::new(56.0, resets_at, 604_800, now, &[]);
        assert!(fast.ahead_of_pace, "56% >= 50% + 5%p 이므로 빨강");
    }

    #[test]
    fn unknown_reset_time_means_no_marker_and_no_red() {
        let window = UsageWindow::new(90.0, None, 604_800, Utc::now(), &[]);
        assert_eq!(window.elapsed_percent, None);
        assert!(!window.ahead_of_pace);
    }

    #[test]
    fn account_status_serializes_with_kind_tag() {
        let json = serde_json::to_string(&AccountStatus::Error {
            message: "x".into(),
        })
        .unwrap();
        assert_eq!(json, r#"{"kind":"error","message":"x"}"#);
        let json = serde_json::to_string(&AccountStatus::NeedsLogin).unwrap();
        assert_eq!(json, r#"{"kind":"needsLogin"}"#);
    }
}
