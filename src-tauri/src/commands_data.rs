use rusqlite::Connection;
use tauri::State;

use crate::{data, money, AppState, Session};

fn with_conn<T>(
    state: &State<'_, AppState>,
    f: impl FnOnce(&Connection) -> anyhow::Result<T>,
) -> Result<T, String> {
    let g = state.session.lock().unwrap();
    let s = g.as_ref().ok_or_else(|| "Не выполнен вход".to_string())?;
    f(&s.conn).map_err(|e| e.to_string())
}

fn opt(s: Option<String>) -> Option<String> {
    s.filter(|x| !x.trim().is_empty())
}

// ---- владельцы
#[tauri::command]
pub async fn list_owners(state: State<'_, AppState>) -> Result<Vec<data::Owner>, String> {
    with_conn(&state, |c| data::list_owners(c))
}

/// Регионы, встречающиеся в строках баланса, — наполнять список фильтра, а не хардкод
#[tauri::command]
pub async fn list_regions(state: State<'_, AppState>) -> Result<Vec<data::Region>, String> {
    with_conn(&state, |c| data::list_regions(c))
}

#[tauri::command]
pub async fn add_owner(state: State<'_, AppState>, name: String) -> Result<i64, String> {
    with_conn(&state, |c| data::add_owner(c, &name))
}

#[tauri::command]
pub async fn rename_owner(state: State<'_, AppState>, id: i64, name: String) -> Result<(), String> {
    with_conn(&state, |c| data::rename_owner(c, id, &name))
}

#[tauri::command]
pub async fn delete_owner(state: State<'_, AppState>, id: i64) -> Result<(), String> {
    with_conn(&state, |c| data::delete_owner(c, id))
}

// ---- банки
#[tauri::command]
pub async fn list_banks(state: State<'_, AppState>) -> Result<Vec<data::Bank>, String> {
    with_conn(&state, |c| data::list_banks(c))
}

#[tauri::command]
pub async fn add_bank(state: State<'_, AppState>, name: String) -> Result<i64, String> {
    with_conn(&state, |c| data::add_bank(c, &name))
}

#[tauri::command]
pub async fn rename_bank(state: State<'_, AppState>, id: i64, name: String) -> Result<(), String> {
    with_conn(&state, |c| data::rename_bank(c, id, &name))
}

#[tauri::command]
pub async fn delete_bank(state: State<'_, AppState>, id: i64) -> Result<(), String> {
    with_conn(&state, |c| data::delete_bank(c, id))
}

// ---- счета
#[tauri::command]
pub async fn list_lines(state: State<'_, AppState>) -> Result<Vec<data::Line>, String> {
    with_conn(&state, |c| data::list_lines(c))
}

#[tauri::command]
pub async fn add_line(
    state: State<'_, AppState>,
    ownerId: i64,
    region: String,
    kind: String,
    bankId: Option<i64>,
    name: Option<String>,
    currency: String,
    isDeposit: Option<bool>,
    interestRateBps: Option<i64>,
    isTax: Option<bool>,
    depositStartDate: Option<String>,
    depositEndDate: Option<String>,
    depositPayoutMode: Option<String>,
) -> Result<i64, String> {
    let name_val = name.unwrap_or_default();
    let is_dep = isDeposit.unwrap_or(false);
    let rate = interestRateBps.unwrap_or(0);
    let tax = isTax.unwrap_or(false);
    let start_d = opt(depositStartDate);
    let end_d = opt(depositEndDate);
    let payout = depositPayoutMode.unwrap_or_else(|| "monthly".to_string());
    
    with_conn(&state, |c| data::add_line(
        c, ownerId, &region, &kind, bankId, &name_val, &currency, is_dep, rate, tax,
        start_d.as_deref(), end_d.as_deref(), &payout
    ))
}

#[tauri::command]
pub async fn update_line(
    state: State<'_, AppState>,
    id: i64,
    ownerId: i64,
    region: String,
    bankId: Option<i64>,
    name: Option<String>,
    isDeposit: Option<bool>,
    interestRateBps: Option<i64>,
    isTax: Option<bool>,
    depositStartDate: Option<String>,
    depositEndDate: Option<String>,
    depositPayoutMode: Option<String>,
) -> Result<(), String> {
    let name_val = name.unwrap_or_default();
    let is_dep = isDeposit.unwrap_or(false);
    let rate = interestRateBps.unwrap_or(0);
    let tax = isTax.unwrap_or(false);
    let start_d = opt(depositStartDate);
    let end_d = opt(depositEndDate);
    let payout = depositPayoutMode.unwrap_or_else(|| "monthly".to_string());

    with_conn(&state, |c| data::update_line(
        c, id, ownerId, &region, bankId, &name_val, is_dep, rate, tax,
        start_d.as_deref(), end_d.as_deref(), &payout
    ))
}

#[tauri::command]
pub async fn delete_line(state: State<'_, AppState>, id: i64) -> Result<(), String> {
    with_conn(&state, |c| data::delete_line(c, id))
}

// ---- позиции баланса и актуальные остатки
#[tauri::command]
pub async fn list_snapshots(state: State<'_, AppState>) -> Result<Vec<data::Snapshot>, String> {
    with_conn(&state, |c| data::list_snapshots(c))
}

#[tauri::command]
pub async fn add_snapshot(state: State<'_, AppState>, line_id: i64, date: String, amount: String) -> Result<i64, String> {
    with_conn(&state, |c| data::add_snapshot(c, line_id, &date, money::parse_amount(&amount)?))
}

#[tauri::command]
pub async fn update_snapshot(state: State<'_, AppState>, id: i64, line_id: i64, date: String, amount: String) -> Result<(), String> {
    with_conn(&state, |c| data::update_snapshot(c, id, line_id, &date, money::parse_amount(&amount)?))
}

#[tauri::command]
pub async fn delete_snapshot(state: State<'_, AppState>, id: i64) -> Result<(), String> {
    with_conn(&state, |c| data::delete_snapshot(c, id))
}

#[tauri::command]
pub async fn current_balances(
    state: State<'_, AppState>,
    as_of: String,
    owner_id: Option<i64>,
    region: Option<String>,
    hide_zero: bool,
    group: String,
) -> Result<data::Balances, String> {
    let region = opt(region);
    with_conn(&state, |c| data::current_balances(c, &as_of, owner_id, region.as_deref(), hide_zero, &group))
}

// ---- категории
#[tauri::command]
pub async fn list_categories(state: State<'_, AppState>) -> Result<Vec<data::Category>, String> {
    with_conn(&state, |c| data::list_categories(c))
}

#[tauri::command]
pub async fn add_category(state: State<'_, AppState>, name: String, cat_type: String, is_interest: bool, is_tax: bool) -> Result<i64, String> {
    with_conn(&state, |c| data::add_category(c, &name, &cat_type, is_interest, is_tax))
}

#[tauri::command]
pub async fn update_category(state: State<'_, AppState>, id: i64, name: String, cat_type: String, is_interest: bool, is_tax: bool) -> Result<(), String> {
    with_conn(&state, |c| data::update_category(c, id, &name, &cat_type, is_interest, is_tax))
}

#[tauri::command]
pub async fn delete_category(state: State<'_, AppState>, id: i64) -> Result<(), String> {
    with_conn(&state, |c| data::delete_category(c, id))
}

// ---- операции
#[tauri::command]
pub async fn list_operations(
    state: State<'_, AppState>,
    date_from: Option<String>,
    date_to: Option<String>,
    op_type: Option<String>,
    category_id: Option<i64>,
) -> Result<Vec<data::Operation>, String> {
    let (from, to, kind) = (opt(date_from), opt(date_to), opt(op_type));
    with_conn(&state, |c| data::list_operations(c, from.as_deref(), to.as_deref(), kind.as_deref(), category_id))
}

#[tauri::command]
pub async fn add_operation(
    state: State<'_, AppState>,
    date: String,
    op_type: String,
    currency: String,
    amount: String,
    category_id: Option<i64>,
    comment: Option<String>,
    to_currency: Option<String>,
    rate: Option<String>,
) -> Result<i64, String> {
    with_conn(&state, |c| {
        data::add_operation_converted(
            c, &date, &op_type, &currency, money::parse_amount(&amount)?, category_id, comment.as_deref(),
            to_currency.as_deref(), rate.as_deref(),
        )
    })
}

#[tauri::command]
pub async fn update_operation(
    state: State<'_, AppState>,
    id: i64,
    date: String,
    op_type: String,
    currency: String,
    amount: String,
    category_id: Option<i64>,
    comment: Option<String>,
) -> Result<(), String> {
    with_conn(&state, |c| {
        data::update_operation(c, id, &date, &op_type, &currency, money::parse_amount(&amount)?, category_id, comment.as_deref())
    })
}

#[tauri::command]
pub async fn delete_operation(state: State<'_, AppState>, id: i64) -> Result<(), String> {
    with_conn(&state, |c| data::delete_operation(c, id))
}

/// Создать расписание регулярных операций; возвращает id правила и число уже созданных проводок.
#[tauri::command]
pub async fn add_rule(
    state: State<'_, AppState>,
    date: String,
    op_type: String,
    currency: String,
    amount: String,
    category_id: Option<i64>,
    comment: Option<String>,
    recurrence: String,
    recurrence_count: Option<i64>,
    recurrence_end: Option<String>,
    to_currency: Option<String>,
    rate: Option<String>,
) -> Result<(i64, usize), String> {
    let today = crate::rates::today();
    with_conn(&state, |c| {
        data::create_rule(c, &date, &op_type, &currency, money::parse_amount(&amount)?, category_id, comment.as_deref(),
            &recurrence, recurrence_count, recurrence_end.as_deref(), to_currency.as_deref(), rate.as_deref(), &today)
    })
}

#[tauri::command]
pub async fn list_rules(state: State<'_, AppState>) -> Result<Vec<data::OpRule>, String> {
    with_conn(&state, |c| data::list_rules(c))
}

/// Правка расписания; возвращает число проводок, созданных после правки (догон за прошедшие даты).
#[tauri::command]
pub async fn update_rule(
    state: State<'_, AppState>,
    id: i64,
    currency: String,
    amount: String,
    category_id: Option<i64>,
    comment: Option<String>,
    recurrence: String,
    recurrence_count: Option<i64>,
    recurrence_end: Option<String>,
    to_currency: Option<String>,
    rate: Option<String>,
) -> Result<usize, String> {
    let today = crate::rates::today();
    with_conn(&state, |c| {
        data::edit_rule(c, id, &currency, money::parse_amount(&amount)?, category_id, comment.as_deref(),
            &recurrence, recurrence_count, recurrence_end.as_deref(), to_currency.as_deref(), rate.as_deref(), &today)
    })
}

#[tauri::command]
pub async fn delete_rule(state: State<'_, AppState>, id: i64) -> Result<(), String> {
    with_conn(&state, |c| data::remove_rule(c, id))
}

/// При старте приложения: дозаполнить проводки по всем расписаниям, у которых прошла дата.
#[tauri::command]
pub async fn generate_due_operations(state: State<'_, AppState>) -> Result<usize, String> {
    let today = crate::rates::today();
    // курс нужен на даты проводок — дозагрузим его до генерации (best effort)
    let dates = {
        let g = state.session.lock().unwrap();
        let s: &Session = match g.as_ref() {
            Some(s) => s,
            None => return Err("Не выполнен вход".into()),
        };
        data::pending_rule_dates(&s.conn, &today).unwrap_or_default()
    };
    if !dates.is_empty() {
        let _ = crate::commands_rates::ensure_rates(&state, dates).await;
    }
    with_conn(&state, |c| data::refresh_rules(c, &today))
}

// ---- перенос остатков (черновики)
#[tauri::command]
pub async fn copy_balances(state: State<'_, AppState>, date: String) -> Result<data::CopyResult, String> {
    with_conn(&state, |c| data::copy_balances_to_date(c, &date))
}

#[tauri::command]
pub async fn confirm_snapshot(state: State<'_, AppState>, id: i64) -> Result<(), String> {
    with_conn(&state, |c| data::confirm_snapshot(c, id))
}

#[tauri::command]
pub async fn confirm_drafts(state: State<'_, AppState>, date: String) -> Result<usize, String> {
    with_conn(&state, |c| data::confirm_drafts(c, &date))
}

#[tauri::command]
pub async fn discard_drafts(state: State<'_, AppState>, date: String) -> Result<usize, String> {
    with_conn(&state, |c| data::discard_drafts(c, &date))
}

#[tauri::command]
pub async fn list_exchange_rates(state: State<'_, AppState>) -> Result<Vec<data::RateRow>, String> {
    with_conn(&state, |c| data::list_exchange_rates(c))
}

