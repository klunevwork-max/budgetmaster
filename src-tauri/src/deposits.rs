//! Вклады (депозиты): хранение в БД учёток, CRUD, пополнения и расчёт
//! графика начислений на дату. Проценты простые по фактическим дням
//! (ставка годовых, база 365), раз в accrual_months: капитализацией
//! (в тело) или выплатой (на руки). Пополнения дают проценты со своей даты
//! до конца периода; удаление пополнения откатывает пересчёт.

use anyhow::{bail, Result};
use chrono::NaiveDate;
use rusqlite::{params, Connection};
use serde::Serialize;
use tauri::State;

use crate::data::CURRENCIES;
use crate::dates::validate_date;
use crate::loans::add_months;
use crate::money::{div_round_half_even, format_grouped, parse_amount, MAX_MINOR};
use crate::{AppState, Session};

#[derive(Serialize)]
pub struct Deposit {
    pub id: i64,
    pub name: String,
    pub currency: String,
    pub principal_minor: i64,
    pub principal: String,
    pub rate_bp: i64,
    pub start_date: String,
    pub term_months: i64,
    pub accrual_months: i64,
    pub capitalize: bool,
    pub end_date: String,
}

#[derive(Serialize)]
pub struct DepositState {
    pub deposit_id: i64,
    /// текущая сумма на вкладе (с капитализированными процентами)
    pub balance_minor: i64,
    pub balance: String,
    /// проценты, начисленные по состоянию на дату (по завершённым периодам)
    pub accrued_minor: i64,
    pub accrued: String,
    /// проценты, которые даст график до конца срока (полный ожидаемый доход)
    pub expected_interest_minor: i64,
    pub expected_interest: String,
    /// сумма пополнений, принятых на дату
    pub topped_up_minor: i64,
    pub topped_up: String,
    pub next_accrual_date: String,
    pub end_date: String,
    pub closed: bool,
}

#[derive(Serialize)]
pub struct Topup {
    pub id: i64,
    pub deposit_id: i64,
    pub date: String,
    pub amount_minor: i64,
    pub amount: String,
}

#[derive(Serialize)]
pub struct AccrualRow {
    pub no: i64,
    pub date: String,
    pub days: i64,
    pub topup_minor: i64,
    pub topup: String,
    pub interest_minor: i64,
    pub interest: String,
    /// зачислено в тело (при капитализации), иначе 0
    pub credited_minor: i64,
    pub credited: String,
    /// выплачено на руки (при выплате), в финальном ряду — возврат вклада
    pub payout_minor: i64,
    pub payout: String,
    pub balance_after_minor: i64,
    pub balance_after: String,
    /// "paid" — период закрыт на дату отчёта включительно, "plan" — предстоящий
    pub status: String,
}

fn clean_name(name: &str) -> Result<String> {
    let t = name.trim();
    if t.is_empty() || t.chars().count() > 64 {
        bail!("Название вклада: от 1 до 64 символов");
    }
    Ok(t.to_string())
}

fn check_accrual(accrual_months: i64) -> Result<()> {
    if matches!(accrual_months, 1 | 3 | 6 | 12) {
        Ok(())
    } else {
        bail!("Период начисления: 1, 3, 6 или 12 месяцев")
    }
}

fn end_date_of(start: NaiveDate, term_months: i64) -> NaiveDate {
    add_months(start, term_months)
}

pub fn all_deposits(conn: &Connection) -> Result<Vec<Deposit>> {
    let mut st = conn.prepare(
        "SELECT id, name, currency, principal_minor, rate_bp, start_date, term_months, accrual_months, capitalize
         FROM deposits ORDER BY id",
    )?;
    let rows = st.query_map([], |r| {
        let p: i64 = r.get(3)?;
        let start: String = r.get(5)?;
        let term: i64 = r.get(6)?;
        let end = NaiveDate::parse_from_str(&start, "%Y-%m-%d")
            .map(|d| end_date_of(d, term).format("%Y-%m-%d").to_string())
            .unwrap_or_default();
        Ok(Deposit {
            id: r.get(0)?,
            name: r.get(1)?,
            currency: r.get(2)?,
            principal_minor: p,
            principal: format_grouped(p),
            rate_bp: r.get(4)?,
            start_date: start,
            term_months: term,
            accrual_months: r.get(7)?,
            capitalize: r.get::<_, i64>(8)? != 0,
            end_date: end,
        })
    })?;
    Ok(rows.collect::<std::result::Result<Vec<_>, _>>()?)
}

#[allow(clippy::too_many_arguments)]
pub fn create_deposit(
    conn: &Connection,
    name: &str,
    currency: &str,
    principal_minor: i64,
    rate_bp: i64,
    start_date: &str,
    term_months: i64,
    accrual_months: i64,
    capitalize: bool,
) -> Result<i64> {
    let name = clean_name(name)?;
    check_deposit_fields(currency, principal_minor, rate_bp, start_date, term_months, accrual_months)?;
    conn.execute(
        "INSERT INTO deposits(name, currency, principal_minor, rate_bp, start_date, term_months, accrual_months, capitalize)
         VALUES (?1,?2,?3,?4,?5,?6,?7,?8)",
        params![name, currency, principal_minor, rate_bp, start_date, term_months, accrual_months, capitalize as i64],
    )?;
    Ok(conn.last_insert_rowid())
}

fn check_deposit_fields(currency: &str, principal_minor: i64, rate_bp: i64, start_date: &str, term_months: i64, accrual_months: i64) -> Result<()> {
    if !CURRENCIES.contains(&currency) { bail!("Недопустимая валюта") }
    if principal_minor <= 0 { bail!("Сумма вклада должна быть больше нуля") }
    if principal_minor > MAX_MINOR { bail!("Слишком большая сумма") }
    if !(0..=100_000).contains(&rate_bp) { bail!("Ставка: от 0 до 1000%") }
    validate_date(start_date)?;
    if !(1..=600).contains(&term_months) { bail!("Срок: от 1 до 600 месяцев") }
    check_accrual(accrual_months)?;
    Ok(())
}

/// Изменение параметров вклада. Запрещено, если были пополнения:
/// пересчёт графика начислений перестанет соответствовать внесённым суммам.
#[allow(clippy::too_many_arguments)]
pub fn edit_deposit(
    conn: &Connection,
    id: i64,
    name: &str,
    currency: &str,
    principal_minor: i64,
    rate_bp: i64,
    start_date: &str,
    term_months: i64,
    accrual_months: i64,
    capitalize: bool,
) -> Result<()> {
    let name = clean_name(name)?;
    check_deposit_fields(currency, principal_minor, rate_bp, start_date, term_months, accrual_months)?;
    let t: i64 = conn.query_row("SELECT COUNT(*) FROM deposit_topups WHERE deposit_id = ?1", params![id], |r| r.get(0))?;
    if t > 0 { bail!("Есть пополнения — сначала удалите их, тогда можно менять параметры") }
    let n = conn.execute(
        "UPDATE deposits SET name=?1, currency=?2, principal_minor=?3, rate_bp=?4, start_date=?5, term_months=?6, accrual_months=?7, capitalize=?8 WHERE id=?9",
        params![name, currency, principal_minor, rate_bp, start_date, term_months, accrual_months, capitalize as i64, id],
    )?;
    if n == 0 { bail!("Вклад не найден") }
    Ok(())
}

pub fn remove_deposit(conn: &Connection, id: i64) -> Result<()> {
    let n = conn.execute("DELETE FROM deposits WHERE id = ?1", params![id])?;
    if n == 0 { bail!("Вклад не найден") }
    Ok(())
}

fn load_topups(conn: &Connection, deposit_id: i64) -> Result<Vec<(NaiveDate, i128)>> {
    let mut st = conn.prepare(
        "SELECT date, amount_minor FROM deposit_topups WHERE deposit_id = ?1 ORDER BY date, id",
    )?;
    let rows = st.query_map(params![deposit_id], |r| {
        Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?))
    })?;
    let mut out = Vec::new();
    for r in rows {
        let (d, a) = r?;
        out.push((NaiveDate::parse_from_str(&d, "%Y-%m-%d")?, a as i128));
    }
    Ok(out)
}

pub fn topups_for(conn: &Connection, deposit_id: i64) -> Result<Vec<Topup>> {
    let mut st = conn.prepare(
        "SELECT id, deposit_id, date, amount_minor FROM deposit_topups WHERE deposit_id = ?1 ORDER BY date, id",
    )?;
    let rows = st.query_map(params![deposit_id], |r| {
        let a: i64 = r.get(3)?;
        Ok(Topup { id: r.get(0)?, deposit_id: r.get(1)?, date: r.get(2)?, amount_minor: a, amount: format_grouped(a) })
    })?;
    Ok(rows.collect::<std::result::Result<Vec<_>, _>>()?)
}

/// Пополнение вклада: дата — в пределах срока (от даты открытия, до даты окончания).
pub fn record_topup(conn: &Connection, id: i64, date: &str, amount_minor: i64) -> Result<()> {
    validate_date(date)?;
    if amount_minor <= 0 { bail!("Сумма пополнения должна быть больше нуля") }
    if amount_minor > MAX_MINOR { bail!("Слишком большая сумма") }
    let dep = all_deposits(conn)?
        .into_iter()
        .find(|d| d.id == id)
        .ok_or_else(|| anyhow::anyhow!("Вклад не найден"))?;
    let d = NaiveDate::parse_from_str(date, "%Y-%m-%d")?;
    let start = NaiveDate::parse_from_str(&dep.start_date, "%Y-%m-%d")?;
    let end = end_date_of(start, dep.term_months);
    if d < start { bail!("Пополнение раньше даты открытия вклада") }
    if d >= end { bail!("Вклад закрыт: дата окончания — {}", dep.end_date) }
    if amount_minor > MAX_MINOR - dep.principal_minor { bail!("Слишком большая сумма") }
    conn.execute(
        "INSERT INTO deposit_topups(deposit_id, date, amount_minor) VALUES (?1,?2,?3)",
        params![id, date, amount_minor],
    )?;
    Ok(())
}

/// Отмена пополнения: график и проценты пересчитываются без него.
pub fn remove_topup(conn: &Connection, id: i64) -> Result<()> {
    let n = conn.execute("DELETE FROM deposit_topups WHERE id = ?1", params![id])?;
    if n == 0 { bail!("Пополнение не найдено (возможно, уже удалено)") }
    Ok(())
}

// ---------------------------------------------------------------- расчёт

/// Проценты за `days` фактических дней на сумму `amount` при ставке `rate_bp` годовых.
fn interest_for(amount: i128, rate_bp: i64, days: i64) -> i128 {
    if amount <= 0 || days <= 0 || rate_bp == 0 {
        return 0;
    }
    div_round_half_even(amount * rate_bp as i128 * days as i128, 10_000 * 365)
}

/// Симуляция графика начислений от открытия до возврата вклада.
pub fn simulate(conn: &Connection, dep: &Deposit, as_of: &str) -> Result<Vec<AccrualRow>> {
    let as_of = NaiveDate::parse_from_str(as_of, "%Y-%m-%d")?;
    let start = NaiveDate::parse_from_str(&dep.start_date, "%Y-%m-%d")?;
    let end = end_date_of(start, dep.term_months);
    let topups = load_topups(conn, dep.id)?;

    let mut balance = dep.principal_minor as i128;
    let mut period_start = start;
    let mut no: i64 = 0;
    let mut ti = 0usize;
    let mut rows: Vec<AccrualRow> = Vec::new();

    while period_start < end {
        let mut p_end = add_months(period_start, dep.accrual_months);
        if p_end > end {
            p_end = end;
        }
        let days = (p_end - period_start).num_days();

        // базовые проценты на остаток начала периода + проценты пополнений со своих дат
        let mut interest = interest_for(balance, dep.rate_bp, days);
        let mut applied: i128 = 0;
        while ti < topups.len() && topups[ti].0 < p_end {
            let (td, ta) = topups[ti];
            if td >= period_start {
                interest += interest_for(ta, dep.rate_bp, (p_end - td).num_days());
            }
            balance += ta;
            applied += ta;
            ti += 1;
        }
        no += 1;
        let (credited, payout) = if dep.capitalize {
            balance += interest;
            (interest, 0)
        } else {
            (0, interest)
        };
        rows.push(make_row(no, p_end, days, applied, interest, credited, payout, balance, &as_of));
        period_start = p_end;
        if no > 600 {
            break; // страховка
        }
    }

    // пополнение ровно на дату окончания не начисляется — принимаем как есть до возврата
    while ti < topups.len() {
        balance += topups[ti].1;
        ti += 1;
    }

    // финальный ряд: возврат вклада в конце срока
    no += 1;
    rows.push(make_row(no, end, 0, 0, 0, 0, balance, 0, &as_of));
    Ok(rows)
}

fn make_row(no: i64, date: NaiveDate, days: i64, topup: i128, interest: i128, credited: i128, payout: i128, balance_after: i128, as_of: &NaiveDate) -> AccrualRow {
    let (topup, interest, credited, payout, balance_after) =
        (topup as i64, interest as i64, credited as i64, payout as i64, balance_after.max(0) as i64);
    AccrualRow {
        no,
        date: date.format("%Y-%m-%d").to_string(),
        days,
        topup: format_grouped(topup),
        topup_minor: topup,
        interest: format_grouped(interest),
        interest_minor: interest,
        credited: format_grouped(credited),
        credited_minor: credited,
        payout: format_grouped(payout),
        payout_minor: payout,
        balance_after: format_grouped(balance_after),
        balance_after_minor: balance_after,
        status: if date <= *as_of { "paid".to_string() } else { "plan".to_string() },
    }
}

/// Состояние вклада на дату — производное от графика.
pub fn state_at(conn: &Connection, dep: &Deposit, as_of: &str) -> Result<DepositState> {
    let rows = simulate(conn, dep, as_of)?;
    let as_of = NaiveDate::parse_from_str(as_of, "%Y-%m-%d")?;
    let start = NaiveDate::parse_from_str(&dep.start_date, "%Y-%m-%d")?;
    let end = end_date_of(start, dep.term_months);
    let closed = as_of >= end;

    // баланс на дату: balance_after последнего закрытого ряда
    // (финальный ряд возврата при незакрытом вкладе всегда в статусе plan)
    let balance = if closed {
        0
    } else {
        rows.iter().rev().find(|r| r.status == "paid")
            .map(|r| r.balance_after_minor)
            .unwrap_or(dep.principal_minor)
    };
    let accrued: i64 = rows.iter().filter(|r| r.status == "paid").map(|r| r.interest_minor).sum();
    let expected: i64 = rows.iter().map(|r| r.interest_minor).sum();
    let topped_up: i64 = conn.query_row(
        "SELECT COALESCE(sum(amount_minor), 0) FROM deposit_topups WHERE deposit_id = ?1 AND date <= ?2",
        params![dep.id, as_of.format("%Y-%m-%d").to_string()],
        |r| r.get(0),
    ).unwrap_or(0);
    // следующий ряд начисления — первый плановый, не считая финального ряда возврата
    let next = rows[..rows.len() - 1].iter().find(|r| r.status == "plan").map(|r| r.date.clone()).unwrap_or_default();

    Ok(DepositState {
        deposit_id: dep.id,
        balance_minor: balance,
        balance: format_grouped(balance),
        accrued_minor: accrued,
        accrued: format_grouped(accrued),
        expected_interest_minor: expected,
        expected_interest: format_grouped(expected),
        topped_up_minor: topped_up,
        topped_up: format_grouped(topped_up),
        next_accrual_date: next,
        end_date: dep.end_date.clone(),
        closed,
    })
}

pub fn schedule_for(conn: &Connection, id: i64, as_of: &str) -> Result<Vec<AccrualRow>> {
    validate_date(as_of)?;
    let dep = all_deposits(conn)?
        .into_iter()
        .find(|d| d.id == id)
        .ok_or_else(|| anyhow::anyhow!("Вклад не найден"))?;
    simulate(conn, &dep, as_of)
}

pub fn states_on(conn: &Connection, as_of: &str) -> Result<Vec<DepositState>> {
    validate_date(as_of)?;
    let mut out = Vec::new();
    for dep in all_deposits(conn)? {
        out.push(state_at(conn, &dep, as_of)?);
    }
    Ok(out)
}

// ---------------------------------------------------------------- команды Tauri

fn with_conn<T>(
    state: &State<'_, AppState>,
    f: impl FnOnce(&Connection) -> Result<T>,
) -> Result<T, String> {
    let g = state.session.lock().unwrap();
    let s: &Session = g.as_ref().ok_or_else(|| "Не выполнен вход".to_string())?;
    f(&s.conn).map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn list_deposits(state: State<'_, AppState>) -> Result<Vec<Deposit>, String> {
    with_conn(&state, |c| all_deposits(c))
}

#[tauri::command]
#[allow(clippy::too_many_arguments)]
pub async fn add_deposit(
    state: State<'_, AppState>,
    name: String,
    currency: String,
    amount: String,
    rate_bps: i64,
    start_date: String,
    term_months: i64,
    accrual_months: i64,
    capitalize: bool,
) -> Result<i64, String> {
    with_conn(&state, |c| create_deposit(c, &name, &currency, parse_amount(&amount)?, rate_bps, &start_date, term_months, accrual_months, capitalize))
}

#[tauri::command]
pub async fn delete_deposit(state: State<'_, AppState>, id: i64) -> Result<(), String> {
    with_conn(&state, |c| remove_deposit(c, id))
}

#[tauri::command]
#[allow(clippy::too_many_arguments)]
pub async fn update_deposit(
    state: State<'_, AppState>,
    id: i64,
    name: String,
    currency: String,
    amount: String,
    rate_bps: i64,
    start_date: String,
    term_months: i64,
    accrual_months: i64,
    capitalize: bool,
) -> Result<(), String> {
    with_conn(&state, |c| edit_deposit(c, id, &name, &currency, parse_amount(&amount)?, rate_bps, &start_date, term_months, accrual_months, capitalize))
}

#[tauri::command]
pub async fn list_topups(state: State<'_, AppState>, id: i64) -> Result<Vec<Topup>, String> {
    with_conn(&state, |c| topups_for(c, id))
}

#[tauri::command]
pub async fn add_topup(state: State<'_, AppState>, id: i64, date: String, amount: String) -> Result<(), String> {
    with_conn(&state, |c| record_topup(c, id, &date, parse_amount(&amount)?))
}

#[tauri::command]
pub async fn delete_topup(state: State<'_, AppState>, id: i64) -> Result<(), String> {
    with_conn(&state, |c| remove_topup(c, id))
}

#[tauri::command]
pub async fn deposit_states(state: State<'_, AppState>, as_of: String) -> Result<Vec<DepositState>, String> {
    with_conn(&state, |c| states_on(c, &as_of))
}

#[tauri::command]
pub async fn deposit_schedule(state: State<'_, AppState>, id: i64, as_of: String) -> Result<Vec<AccrualRow>, String> {
    with_conn(&state, |c| schedule_for(c, id, &as_of))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::migrate;

    fn conn() -> Connection {
        let c = Connection::open_in_memory().unwrap();
        c.execute_batch("PRAGMA foreign_keys = ON;").unwrap();
        migrate(&c).unwrap();
        c
    }

    fn dep(c: &Connection) -> Deposit {
        let id = create_deposit(c, "Вклад", "KZT", 36_500_000, 1200, "2026-01-15", 3, 1, true).unwrap();
        all_deposits(c).unwrap().into_iter().find(|d| d.id == id).unwrap()
    }

    #[test]
    fn crud_and_validation() {
        let c = conn();
        let id = create_deposit(&c, "Вклад", "KZT", 36_500_000, 1200, "2026-01-15", 3, 1, true).unwrap();
        assert_eq!(all_deposits(&c).unwrap().len(), 1);
        assert!(create_deposit(&c, "", "KZT", 100, 0, "2026-01-15", 3, 1, true).is_err()); // имя
        assert!(create_deposit(&c, "X", "GBP", 100, 0, "2026-01-15", 3, 1, true).is_err()); // валюта
        assert!(create_deposit(&c, "X", "KZT", 0, 0, "2026-01-15", 3, 1, true).is_err()); // сумма
        assert!(create_deposit(&c, "X", "KZT", 100, 0, "2026-01-15", 3, 2, true).is_err()); // период начисления
        assert!(create_deposit(&c, "X", "KZT", 100, 0, "2026-13-15", 3, 1, true).is_err()); // дата
        assert!(create_deposit(&c, "X", "KZT", 100, 0, "2026-01-15", 0, 1, true).is_err()); // срок
        let d = all_deposits(&c).unwrap().into_iter().find(|x| x.id == id).unwrap();
        assert_eq!(d.end_date, "2026-04-15");
        remove_deposit(&c, id).unwrap();
        assert!(remove_deposit(&c, id).is_err());
    }

    #[test]
    fn edit_deposit_allowed_only_without_topups() {
        let c = conn();
        let id = create_deposit(&c, "Вклад", "KZT", 36_500_000, 1200, "2026-01-15", 3, 1, true).unwrap();
        edit_deposit(&c, id, "Long", "USD", 73_000_000, 900, "2026-02-15", 6, 3, false).unwrap();
        let d = all_deposits(&c).unwrap().into_iter().find(|x| x.id == id).unwrap();
        assert_eq!((d.name.as_str(), d.currency.as_str(), d.principal_minor, d.rate_bp, d.accrual_months, d.capitalize, d.end_date.as_str()),
            ("Long", "USD", 73_000_000, 900, 3, false, "2026-08-15"));

        record_topup(&c, id, "2026-03-01", 10_000_000).unwrap();
        let err = edit_deposit(&c, id, "X", "KZT", 100, 0, "2026-01-15", 3, 1, true).unwrap_err().to_string();
        assert!(err.contains("пополнения"), "{err}");
        remove_topup(&c, topups_for(&c, id).unwrap()[0].id).unwrap();
        edit_deposit(&c, id, "Можно", "KZT", 100, 0, "2026-01-15", 3, 1, true).unwrap();
        assert!(edit_deposit(&c, 999, "X", "KZT", 100, 0, "2026-01-15", 3, 1, true).is_err());
        assert!(edit_deposit(&c, id, "X", "KZT", 100, 0, "2026-01-15", 3, 5, true).is_err()); // период начисления
    }

    #[test]
    fn capitalize_interest_exact() {
        let c = conn();
        let d = dep(&c); // 365 000 тенге, 12% годовых, помесячно, капитализация
        let rows = schedule_for(&c, d.id, "2026-01-20").unwrap();
        assert_eq!(rows.len(), 4); // 3 периода + возврат
        // 2026-01-15..2026-02-15 = 31 день: 365 000 * 12% * 31/365 = 3 720.00
        assert_eq!(rows[0].days, 31);
        assert_eq!(rows[0].interest_minor, 372_000);
        assert_eq!(rows[0].credited_minor, 372_000);
        assert_eq!(rows[0].balance_after_minor, 36_500_000 + 372_000);
        // второй период на увеличенный остаток: 36 872 000 * 12% * 28/365 = 339 424 (28 дней)
        assert_eq!(rows[1].days, 28);
        assert!((rows[1].interest_minor - 339_424).abs() <= 1, "{:?}", rows[1].interest_minor);
        // возврат в конце срока
        assert_eq!(rows[3].date, "2026-04-15");
        assert_eq!(rows[3].payout_minor, rows[2].balance_after_minor);
        assert_eq!(rows[3].balance_after_minor, 0);
        assert!(rows.iter().all(|r| r.status == "plan"));
    }

    #[test]
    fn payout_mode_balance_unchanged() {
        let c = conn();
        let id = create_deposit(&c, "С выплатой", "KZT", 30_000_000, 1200, "2026-01-01", 12, 12, false).unwrap();
        let rows = schedule_for(&c, id, "2026-06-01").unwrap();
        assert_eq!(rows.len(), 2);
        // 365 дней на 300к, 12% = ровно 36 000.00
        assert_eq!(rows[0].interest_minor, 3_600_000);
        assert_eq!(rows[0].credited_minor, 0);
        assert_eq!(rows[0].payout_minor, 3_600_000);
        assert_eq!(rows[0].balance_after_minor, 30_000_000); // тело не растёт
        assert_eq!(rows[1].payout_minor, 30_000_000);
    }

    #[test]
    fn topup_earns_from_its_date_and_can_be_undone() {
        let c = conn();
        let d = dep(&c);
        let before = state_at(&c, &d, "2026-03-20").unwrap();

        // пополнение 36 500 2026-01-30: до 2026-02-15 осталось 16 дней → + 36 500 000*12%*16/365 = 19 200
        record_topup(&c, d.id, "2026-01-30", 3_650_000).unwrap();
        let rows = schedule_for(&c, d.id, "2026-03-20").unwrap();
        assert_eq!(rows[0].topup_minor, 3_650_000);
        assert_eq!(rows[0].interest_minor, 372_000 + 19_200);
        let after = state_at(&c, &d, "2026-03-20").unwrap();
        assert!(after.balance_minor > before.balance_minor);
        assert!(after.topped_up_minor == 3_650_000);

        let ts = topups_for(&c, d.id).unwrap();
        assert_eq!(ts.len(), 1);
        remove_topup(&c, ts[0].id).unwrap();
        let restored = state_at(&c, &d, "2026-03-20").unwrap();
        assert_eq!(restored.balance_minor, before.balance_minor);
        assert_eq!(restored.accrued_minor, before.accrued_minor);
        assert!(remove_topup(&c, ts[0].id).is_err());

        // границы дат
        assert!(record_topup(&c, d.id, "2026-01-14", 100).is_err()); // до открытия
        assert!(record_topup(&c, d.id, "2026-04-15", 100).is_err()); // в день закрытия
        assert!(record_topup(&c, d.id, "2026-04-16", 100).is_err()); // после закрытия
        assert!(record_topup(&c, 999, "2026-02-01", 100).is_err()); // чужой вклад
        assert!(record_topup(&c, d.id, "2026-02-01", 0).is_err()); // ноль
    }

    #[test]
    fn state_history_and_closed() {
        let c = conn();
        let d = dep(&c);
        let s = state_at(&c, &d, "2026-01-20").unwrap(); // до первого начисления
        assert_eq!(s.balance_minor, d.principal_minor);
        assert_eq!(s.accrued_minor, 0);
        assert_eq!(s.next_accrual_date, "2026-02-15");
        assert!(!s.closed);

        let s = state_at(&c, &d, "2026-03-20").unwrap(); // два закрытых периода
        assert!(s.accrued_minor > 372_000 && s.accrued_minor < 800_000);
        assert_eq!(s.next_accrual_date, "2026-04-15");
        assert!(!s.closed);

        let s = state_at(&c, &d, "2026-04-15").unwrap(); // срок наступил
        assert!(s.closed);
        assert_eq!(s.balance_minor, 0);
        assert_eq!(s.next_accrual_date, "");
        // полный ожидаемый доход совпадает с суммой начислений
        let rows = schedule_for(&c, d.id, "2026-05-01").unwrap();
        assert_eq!(s.accrued_minor, rows.iter().map(|r| r.interest_minor).sum::<i64>());
    }

    #[test]
    fn zero_rate_gives_no_interest() {
        let c = conn();
        let id = create_deposit(&c, "Без процентов", "KZT", 100_000_00, 0, "2026-01-01", 6, 1, true).unwrap();
        let rows = schedule_for(&c, id, "2026-07-01").unwrap();
        assert!(rows.iter().all(|r| r.interest_minor == 0));
        assert_eq!(rows.last().unwrap().payout_minor, 100_000_00);
    }
}
