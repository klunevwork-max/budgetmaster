use serde::Serialize;
use std::time::Duration;
use tauri::{Emitter, State};

use crate::{dates, rates, AppState};

fn parse_iso(s: &str) -> Result<chrono::NaiveDate, String> {
    chrono::NaiveDate::parse_from_str(s, "%Y-%m-%d").map_err(|_| "Некорректная дата".to_string())
}

#[derive(Serialize)]
pub struct RefreshReport {
    pub requested: usize,
    pub fetched: usize,
    pub failed: Vec<String>,
    pub offline: bool,
    pub skipped: bool,
}

/// Дозагружает курсы НБРК на указанные даты (только если нужны и не закэшированы).
/// Ошибка по одной дате не ломает остальные.
#[tauri::command]
pub async fn refresh_rates(state: State<'_, AppState>, dates: Vec<String>) -> Result<RefreshReport, String> {
    ensure_rates(&state, dates).await
}

pub async fn ensure_rates(state: &State<'_, AppState>, dates: Vec<String>) -> Result<RefreshReport, String> {
    let mut uniq = dates;
    uniq.sort();
    uniq.dedup();
    if uniq.len() > 400 {
        return Err("Слишком много дат".into());
    }
    for d in &uniq {
        dates::validate_date(d).map_err(|e| e.to_string())?;
    }

    let (todo, needed) = {
        let g = state.session.lock().unwrap();
        let s = g.as_ref().ok_or_else(|| "Не выполнен вход".to_string())?;
        let needed = rates::foreign_currency_in_use(&s.conn).map_err(|e| e.to_string())?;
        let todo = if needed { rates::dates_to_fetch(&s.conn, &uniq).map_err(|e| e.to_string())? } else { vec![] };
        (todo, needed)
    };

    if todo.is_empty() {
        return Ok(RefreshReport { requested: uniq.len(), fetched: 0, failed: vec![], offline: false, skipped: !needed });
    }
    let (fetched, failed) = fetch_and_store(state, todo, None, 0).await;
    let offline = fetched == 0 && !failed.is_empty();
    Ok(RefreshReport { requested: uniq.len(), fetched, failed, offline, skipped: false })
}

#[derive(Serialize, Clone)]
struct RatesProgress {
    done: usize,
    total: usize,
    fetched: usize,
    failed: usize,
}

/// Явная загрузка курсов НБРК за период [from; to] включительно (до 400 дней).
/// В отличие от ensure_rates, качает даже когда иностранных валют в базе нет —
/// пользователь нажал кнопку осознанно. Уже закэшированные даты пропускаются.
#[tauri::command]
pub async fn fetch_rates_range(
    app: tauri::AppHandle,
    state: State<'_, AppState>,
    date_from: String,
    date_to: String,
) -> Result<RefreshReport, String> {
    dates::validate_date(&date_from).map_err(|e| e.to_string())?;
    dates::validate_date(&date_to).map_err(|e| e.to_string())?;
    let from = parse_iso(&date_from)?;
    let mut to = parse_iso(&date_to)?;
    if to < from {
        return Err("Конец периода раньше начала".into());
    }
    let today = parse_iso(&rates::today())?;
    if to > today {
        to = today; // будущие курсы не качаем
    }
    let days = (to - from).num_days() + 1;
    if days > 400 {
        return Err("Период длиннее 400 дней — разбейте загрузку".into());
    }
    let all: Vec<String> = (0..days)
        .map(|k| (from + chrono::Duration::days(k)).format("%Y-%m-%d").to_string())
        .collect();
    let todo = {
        let g = state.session.lock().unwrap();
        let s = g.as_ref().ok_or_else(|| "Не выполнен вход".to_string())?;
        rates::dates_to_fetch(&s.conn, &all).map_err(|e| e.to_string())?
    };
    let total = todo.len();
    let (fetched, failed) = fetch_and_store(&state, todo, Some(&app), total).await;
    let offline = fetched == 0 && !failed.is_empty();
    Ok(RefreshReport { requested: all.len(), fetched, failed, offline, skipped: false })
}

/// Скачивает список дат и пишет в кэш; ошибки по одной дате не ломают остальные.
/// При наличии `app` шлёт в UI события `rates-progress` (done/total по датам, подлежащим загрузке).
async fn fetch_and_store(
    state: &State<'_, AppState>,
    todo: Vec<String>,
    app: Option<&tauri::AppHandle>,
    total: usize,
) -> (usize, Vec<String>) {
    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(10))
        .user_agent("BudgetMaster/0.1")
        .build()
        .map_err(|e| e.to_string())
        .expect("клиент HTTP");
    let today = rates::today();

    let mut fetched = 0usize;
    let mut failed: Vec<String> = Vec::new();
    for d in todo {
        match rates::fetch_for_date(&client, &d).await {
            Ok(day) => {
                let g = state.session.lock().unwrap();
                if let Some(s) = g.as_ref() {
                    if rates::store_day(&s.conn, &d, &day, &today).is_ok() {
                        fetched += 1;
                    } else {
                        failed.push(d);
                    }
                }
            }
            Err(_) => failed.push(d),
        }
        if let Some(app) = app {
            let _ = app.emit("rates-progress", RatesProgress { done: fetched + failed.len(), total, fetched, failed: failed.len() });
        }
    }
    (fetched, failed)
}
