//! M1 단계용 가짜 데이터.
//!
//! 실제 데이터 수집(claude.ai, Codex, Admin API, 로컬 로그)은 M2~M5 에서 붙인다.
//! 그 전까지 메뉴바와 팝오버가 어떻게 보이는지 확인하려고 그럴듯한 값을 만든다.
//! 리셋 시각은 앱을 켠 시각(`started_at`) 기준으로 정해 두어서,
//! 시간이 흐르면 메뉴바의 시간 눈금이 실제로 조금씩 움직인다.

use chrono::{DateTime, Duration, Timelike, Utc};

use crate::history::Sample;
use crate::model::{
    AccountLabel, AccountStatus, AccountUsage, BrandTokens, ExtraUsage, LabelKind, ModelUsage,
    Provider, ServiceState, ServiceStatus, Snapshot, Summary, TrendPoint, UsageWindow,
};

const WEEK_SECONDS: i64 = 7 * 24 * 60 * 60;
const FIVE_HOURS_SECONDS: i64 = 5 * 60 * 60;

pub fn snapshot(started_at: DateTime<Utc>, now: DateTime<Utc>) -> Snapshot {
    // 개인: 페이스와 비슷하게 쓰는 중 (단색). 지금 20분에 1%p 씩 쓰고 있어서 소진 예측이 회색으로 뜬다
    let personal_weekly = UsageWindow::new(
        58.0,
        Some(started_at + Duration::days(3) + Duration::hours(2)),
        WEEK_SECONDS,
        now,
        &steady_changes(58.0, 20, 5, now),
    );
    // 회사: 주 초반인데 많이 씀 → 시간 눈금보다 5%p 이상 앞서서 빨강, 소진 예측도 빨강
    let work_weekly = UsageWindow::new(
        41.0,
        Some(started_at + Duration::days(5) + Duration::hours(9)),
        WEEK_SECONDS,
        now,
        &steady_changes(41.0, 8, 2, now),
    );
    // 5시간 창은 이 속도로도 리셋 전에 다 쓰지 않는다 → 예측 없음
    let work_session = UsageWindow::new(
        12.0,
        Some(started_at + Duration::hours(2) + Duration::minutes(40)),
        FIVE_HOURS_SECONDS,
        now,
        &steady_changes(12.0, 4, 3, now),
    );
    // Codex: 주 후반, 여유 있음. 3시간째 쉬는 중이라 예측 없음
    let codex_weekly = UsageWindow::new(
        55.0,
        Some(started_at + Duration::days(1) + Duration::hours(4)),
        WEEK_SECONDS,
        now,
        &steady_changes(55.0, 20, 180, now),
    );

    let accounts = vec![
        AccountUsage {
            id: "mock-personal".into(),
            provider: Provider::Claude,
            name: "개인".into(),
            email: Some("me@example.com".into()),
            label: AccountLabel {
                kind: LabelKind::Name,
                text: String::new(),
            },
            color: "#D97757".into(),
            plan: Some("Ultra".into()),
            trend: recent_trend(&personal_weekly, now, 72.0),
            trend_start: Some(now - Duration::days(7)),
            trend_end: Some(now),
            weekly: Some(personal_weekly),
            session: None,
            models: vec![
                ModelUsage {
                    name: "Opus".into(),
                    used_percent: 12.0,
                },
                ModelUsage {
                    name: "Sonnet".into(),
                    used_percent: 31.0,
                },
            ],
            extra: Some(ExtraUsage {
                used: 4.2,
                limit: Some(50.0),
                currency: "USD".into(),
            }),
            api_cost: Some(crate::api_cost::MonthCost {
                usd: 3.1,
                refreshed_at: Some(now - Duration::hours(3)),
            }),
            status: AccountStatus::Ok,
            updated_at: Some(now),
        },
        AccountUsage {
            id: "mock-work".into(),
            provider: Provider::Claude,
            name: "회사".into(),
            email: Some("me@company.example".into()),
            label: AccountLabel {
                kind: LabelKind::Emoji,
                text: "💼".into(),
            },
            color: "#6A9BCC".into(),
            plan: Some("Pro".into()),
            trend: recent_trend(&work_weekly, now, 64.0),
            trend_start: Some(now - Duration::days(7)),
            trend_end: Some(now),
            weekly: Some(work_weekly),
            session: Some(work_session),
            models: vec![],
            extra: None,
            api_cost: None,
            status: AccountStatus::Ok,
            updated_at: Some(now),
        },
        AccountUsage {
            id: "mock-codex".into(),
            provider: Provider::Codex,
            name: "Codex".into(),
            email: Some("me@example.com".into()),
            label: AccountLabel {
                kind: LabelKind::Dot,
                text: String::new(),
            },
            color: "#10A37F".into(),
            plan: Some("Pro".into()),
            trend: recent_trend(&codex_weekly, now, 80.0),
            trend_start: Some(now - Duration::days(7)),
            trend_end: Some(now),
            weekly: Some(codex_weekly),
            session: None,
            models: vec![],
            extra: None,
            api_cost: None,
            status: AccountStatus::Ok,
            updated_at: Some(now),
        },
    ];

    Snapshot {
        accounts,
        summary: Summary {
            tokens: vec![
                BrandTokens {
                    provider: Provider::Claude,
                    total: 2_481_300_000,
                    input: 3_100_000,
                    output: 21_400_000,
                    cache_write: 96_800_000,
                    cache_read: 2_360_000_000,
                    reasoning: 0,
                    today: 61_200_000,
                    since: Some("2026-10-21".into()),
                    api_cost_total_usd: Some(1_284.0),
                    api_cost_month_usd: Some(912.5),
                    unpriced_tokens: 0,
                },
                BrandTokens {
                    provider: Provider::Codex,
                    total: 412_700_000,
                    input: 58_300_000,
                    output: 4_100_000,
                    cache_write: 0,
                    cache_read: 350_300_000,
                    reasoning: 1_900_000,
                    today: 9_800_000,
                    since: Some("2026-11-10".into()),
                    api_cost_total_usd: Some(96.4),
                    api_cost_month_usd: Some(96.4),
                    unpriced_tokens: 0,
                },
            ],
            tokens_scanning: false,
            synced_devices: Vec::new(),
            services: vec![
                ServiceStatus {
                    name: "Claude".into(),
                    state: ServiceState::Operational,
                },
                ServiceStatus {
                    name: "OpenAI".into(),
                    state: ServiceState::Operational,
                },
            ],
        },
        updated_at: now,
    }
}

/// 가짜 사용률 기록: `minutes` 분마다 1%p 씩 써서 `used` % 가 됐고, 마지막으로 오른 지 `idle` 분 지났다.
/// 소진 예측이 쉬는 시간을 가리는 데 쓴다.
fn steady_changes(used: f64, minutes: i64, idle: i64, now: DateTime<Utc>) -> Vec<Sample> {
    let steps = used as i64;
    (1..=steps)
        .map(|k| Sample {
            at: now - Duration::minutes(idle + minutes * (steps - k)),
            used_percent: k as f64,
            resets_at: None,
        })
        .collect()
}

/// 최근 7일 동안 한 시간 간격의 쓴 양을 만든다.
/// 지난 주기는 `previous_end` % 까지 쌓이고, 리셋 때 0% 로 떨어진 뒤 지금 사용률까지 다시 쌓인다.
fn recent_trend(window: &UsageWindow, now: DateTime<Utc>, previous_end: f64) -> Vec<TrendPoint> {
    let cycle_start = window.resets_at.unwrap_or(now) - Duration::seconds(window.window_seconds);
    let week_ago = now - Duration::days(7);

    // 시간대별 활동량: 한국 시간 새벽에는 적게, 저녁에는 많이 쓴다고 가정
    let activity = |t: &DateTime<Utc>| {
        let korean_hour = (t.hour() + 9) % 24;
        if korean_hour < 9 {
            0.1
        } else if korean_hour >= 19 {
            1.6
        } else {
            1.0
        }
    };
    let hours: Vec<DateTime<Utc>> = (0..=168).map(|i| week_ago + Duration::hours(i)).collect();
    let previous: Vec<&DateTime<Utc>> = hours.iter().filter(|t| **t < cycle_start).collect();
    let current: Vec<&DateTime<Utc>> = hours.iter().filter(|t| **t >= cycle_start).collect();
    let previous_total: f64 = previous.iter().map(|t| activity(t)).sum();
    let current_total: f64 = current.iter().map(|t| activity(t)).sum();

    let mut points = Vec::with_capacity(hours.len() + 2);
    // 지난 주기: 7일 창 안에서는 끝값의 절반쯤에서 시작해 끝값까지 쌓인다
    let mut sum = 0.0;
    for t in previous {
        sum += activity(t);
        let percent = previous_end * (0.5 + 0.5 * sum / previous_total.max(f64::EPSILON));
        points.push(TrendPoint { at: *t, percent });
    }
    if cycle_start > week_ago {
        points.push(TrendPoint {
            at: cycle_start,
            percent: 0.0,
        });
    }
    sum = 0.0;
    for t in current {
        sum += activity(t);
        points.push(TrendPoint {
            at: *t,
            percent: window.used_percent * sum / current_total.max(f64::EPSILON),
        });
    }
    points.push(TrendPoint {
        at: now,
        percent: window.used_percent,
    });
    points
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mock_shows_one_red_account_at_start() {
        let now = Utc::now();
        let snap = snapshot(now, now);
        let red: Vec<&str> = snap
            .accounts
            .iter()
            .filter(|a| a.primary_window().is_some_and(|w| w.ahead_of_pace))
            .map(|a| a.name.as_str())
            .collect();
        assert_eq!(red, vec!["회사"]);
    }

    #[test]
    fn mock_shows_a_gray_and_a_red_forecast() {
        let now = Utc::now();
        let snap = snapshot(now, now);
        let forecasts: Vec<(&str, bool)> = snap
            .accounts
            .iter()
            .filter_map(|a| {
                let weekly = a.weekly.as_ref()?;
                weekly.runs_out_at?;
                Some((a.name.as_str(), weekly.ahead_of_pace))
            })
            .collect();
        assert_eq!(forecasts, vec![("개인", false), ("회사", true)]);
        assert!(
            snap.accounts[1]
                .session
                .as_ref()
                .unwrap()
                .runs_out_at
                .is_none()
        );
    }

    #[test]
    fn trend_ends_at_current_usage() {
        let now = Utc::now();
        let snap = snapshot(now, now);
        let personal = &snap.accounts[0];
        let last = personal.trend.last().unwrap().percent;
        assert!((last - 58.0).abs() < 0.01);
    }
}
