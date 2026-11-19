use tauri::State;

use crate::{commands_rates, report, AppState};
use crate::report::ReportOpts;

/// Дата отчёта по умолчанию: последняя дата с заводкой (не черновики). Пустая база — null.
#[tauri::command]
pub async fn default_report_date(state: State<'_, AppState>) -> Result<Option<String>, String> {
    let g = state.session.lock().unwrap();
    let s = g.as_ref().ok_or_else(|| "Не выполнен вход".to_string())?;
    report::latest_activity(&s.conn).map_err(|e| e.to_string())
}

/// Строит отчёт: сначала дозагружает нужные курсы НБРК (если есть сеть), затем считает.
/// Параметры: валюта итогов и флаги «исключить налоги / валютные резервы».
#[tauri::command]
pub async fn build_report(
    state: State<'_, AppState>,
    end: String,
    start: Option<String>,
    currency: Option<String>,
    exclude_taxes: Option<bool>,
    exclude_reserves: Option<bool>,
) -> Result<report::Report, String> {
    let start = start.filter(|s| !s.trim().is_empty());
    let rc = currency.unwrap_or_else(|| "KZT".into()).to_uppercase();
    if !crate::data::CURRENCIES.contains(&rc.as_str()) {
        return Err("Недопустимая валюта отчёта".into());
    }
    let opts = ReportOpts { rc, no_taxes: exclude_taxes.unwrap_or(false), no_reserves: exclude_reserves.unwrap_or(false) };
    let (period, dates) = {
        let g = state.session.lock().unwrap();
        let s = g.as_ref().ok_or_else(|| "Не выполнен вход".to_string())?;
        let p = report::resolve_period(&s.conn, &end, start.as_deref()).map_err(|e| e.to_string())?;
        let d = report::needed_dates(&s.conn, &p, &opts).map_err(|e| e.to_string())?;
        (p, d)
    };

    let refresh = commands_rates::ensure_rates(&state, dates).await?;

    let mut rep = {
        let g = state.session.lock().unwrap();
        let s = g.as_ref().ok_or_else(|| "Не выполнен вход".to_string())?;
        report::build(&s.conn, &period, &opts).map_err(|e| e.to_string())?
    };
    if refresh.offline {
        rep.warnings.push("Нет связи с НБРК: используются курсы из кэша, если они есть".to_string());
    } else if !refresh.failed.is_empty() {
        rep.warnings.push(format!("Не удалось загрузить курсы за: {}", refresh.failed.join(", ")));
    }
    Ok(rep)
}
