//! Кредиты: хранение в БД учёток, CRUD и расчёт графика на дату.
//! Частичное погашение применяется к телу долга: в режиме «платёж» пересчитывается
//! аннуитет на остаток срока, в режиме «срок» платёж сохраняется, срок сокращается.

use anyhow::{bail, Result};
use chrono::{Datelike, NaiveDate};
use rusqlite::{params, Connection};
use serde::Serialize;
use tauri::State;

use crate::data::CURRENCIES;
use crate::dates::validate_date;
use crate::money::{div_round_half_even, format_grouped, parse_amount, MAX_MINOR};
use crate::{AppState, Session};

const KINDS: [&str; 2] = ["annuity", "differentiated"];

#[derive(Serialize)]
pub struct Loan {
    pub id: i64,
    pub name: String,
    pub currency: String,
    pub principal_minor: i64,
    pub principal: String,
    pub rate_bp: i64,
    pub start_date: String,
    pub term_months: i64,
    pub kind: String,
}

#[derive(Serialize)]
pub struct LoanState {
    pub loan_id: i64,
    pub monthly_payment_minor: i64,
    pub monthly_payment: String,
    pub remaining_principal_minor: i64,
    pub remaining_principal: String,
    pub interest_portion_minor: i64,
    pub interest_portion: String,
    pub principal_portion_minor: i64,
    pub principal_portion: String,
    pub paid_months: i64,
    pub closed: bool,
}

fn clean_name(name: &str) -> Result<String> {
    let t = name.trim();
    if t.is_empty() || t.chars().count() > 64 {
        bail!("Название кредита: от 1 до 64 символов");
    }
    Ok(t.to_string())
}

fn check_kind(kind: &str) -> Result<()> {
    if KINDS.contains(&kind) { Ok(()) } else { bail!("Тип кредита: annuity или differentiated") }
}

pub fn all_loans(conn: &Connection) -> Result<Vec<Loan>> {
    let mut st = conn.prepare(
        "SELECT id, name, currency, principal_minor, rate_bp, start_date, term_months, kind
         FROM loans ORDER BY id",
    )?;
    let rows = st.query_map([], |r| {
        let p: i64 = r.get(3)?;
        Ok(Loan {
            id: r.get(0)?,
            name: r.get(1)?,
            currency: r.get(2)?,
            principal_minor: p,
            principal: format_grouped(p),
            rate_bp: r.get(4)?,
            start_date: r.get(5)?,
            term_months: r.get(6)?,
            kind: r.get(7)?,
        })
    })?;
    Ok(rows.collect::<std::result::Result<Vec<_>, _>>()?)
}

#[allow(clippy::too_many_arguments)]
pub fn create_loan(
    conn: &Connection,
    name: &str,
    currency: &str,
    principal_minor: i64,
    rate_bp: i64,
    start_date: &str,
    term_months: i64,
    kind: &str,
) -> Result<i64> {
    let name = clean_name(name)?;
    check_loan_fields(currency, principal_minor, rate_bp, start_date, term_months, kind)?;
    conn.execute(
        "INSERT INTO loans(name, currency, principal_minor, rate_bp, start_date, term_months, kind)
         VALUES (?1,?2,?3,?4,?5,?6,?7)",
        params![name, currency, principal_minor, rate_bp, start_date, term_months, kind],
    )?;
    Ok(conn.last_insert_rowid())
}

fn check_loan_fields(currency: &str, principal_minor: i64, rate_bp: i64, start_date: &str, term_months: i64, kind: &str) -> Result<()> {
    if !CURRENCIES.contains(&currency) { bail!("Недопустимая валюта") }
    if principal_minor <= 0 { bail!("Сумма кредита должна быть больше нуля") }
    if principal_minor > MAX_MINOR { bail!("Слишком большая сумма") }
    if !(0..=100_000).contains(&rate_bp) { bail!("Ставка: от 0 до 1000%") }
    validate_date(start_date)?;
    if !(1..=600).contains(&term_months) { bail!("Срок: от 1 до 600 месяцев") }
    check_kind(kind)?;
    Ok(())
}

/// Изменение параметров кредита. Запрещено, если уже есть частичные погашения:
/// иначе пересчитанная история графика перестанет соответствовать проведённым платежам.
#[allow(clippy::too_many_arguments)]
pub fn edit_loan(
    conn: &Connection,
    id: i64,
    name: &str,
    currency: &str,
    principal_minor: i64,
    rate_bp: i64,
    start_date: &str,
    term_months: i64,
    kind: &str,
) -> Result<()> {
    let name = clean_name(name)?;
    check_loan_fields(currency, principal_minor, rate_bp, start_date, term_months, kind)?;
    let paid: i64 = conn.query_row("SELECT COUNT(*) FROM loan_payments WHERE loan_id = ?1", params![id], |r| r.get(0))?;
    if paid > 0 { bail!("Есть частичные погашения — сначала удалите их, тогда можно менять параметры") }
    let n = conn.execute(
        "UPDATE loans SET name=?1, currency=?2, principal_minor=?3, rate_bp=?4, start_date=?5, term_months=?6, kind=?7 WHERE id=?8",
        params![name, currency, principal_minor, rate_bp, start_date, term_months, kind, id],
    )?;
    if n == 0 { bail!("Кредит не найден") }
    Ok(())
}

pub fn remove_loan(conn: &Connection, id: i64) -> Result<()> {
    let n = conn.execute("DELETE FROM loans WHERE id = ?1", params![id])?;
    if n == 0 { bail!("Кредит не найден") }
    Ok(())
}

#[derive(Serialize, Clone)]
pub struct Repayment {
    pub id: i64,
    pub loan_id: i64,
    pub date: String,
    pub amount_minor: i64,
    pub amount: String,
    pub mode: String,
}

pub fn repayments_for(conn: &Connection, loan_id: i64) -> Result<Vec<Repayment>> {
    let mut st = conn.prepare(
        "SELECT id, loan_id, date, amount_minor, mode FROM loan_payments WHERE loan_id = ?1 ORDER BY date, id",
    )?;
    let rows = st.query_map(params![loan_id], |r| {
        let a: i64 = r.get(3)?;
        Ok(Repayment { id: r.get(0)?, loan_id: r.get(1)?, date: r.get(2)?, amount_minor: a, amount: format_grouped(a), mode: r.get(4)? })
    })?;
    Ok(rows.collect::<std::result::Result<Vec<_>, _>>()?)
}

/// Отмена частичного погашения (возврат корректировки назад): график пересчитывается.
pub fn remove_repayment(conn: &Connection, id: i64) -> Result<()> {
    let n = conn.execute("DELETE FROM loan_payments WHERE id = ?1", params![id])?;
    if n == 0 { bail!("Погашение не найдено (возможно, уже удалено)") }
    Ok(())
}

/// Частичное погашение: mode = "payment" (уменьшать платёж) | "term" (уменьшать срок).
pub fn record_repayment(conn: &Connection, id: i64, date: &str, amount_minor: i64, mode: &str) -> Result<()> {
    validate_date(date)?;
    if amount_minor <= 0 { bail!("Сумма погашения должна быть больше нуля") }
    if amount_minor > MAX_MINOR { bail!("Слишком большая сумма") }
    if !matches!(mode, "payment" | "term") { bail!("Режим погашения: payment или term") }
    let exists: bool = conn
        .query_row("SELECT 1 FROM loans WHERE id = ?1", params![id], |_| Ok(true))
        .unwrap_or(false);
    if !exists {
        bail!("Кредит не найден");
    }
    conn.execute(
        "INSERT INTO loan_payments(loan_id, date, amount_minor, mode) VALUES (?1,?2,?3,?4)",
        params![id, date, amount_minor, mode],
    )?;
    Ok(())
}

// ---------------------------------------------------------------- расчёт

pub(crate) fn add_months(d: NaiveDate, m: i64) -> NaiveDate {
    let total = (d.year() as i64) * 12 + (d.month() as i64 - 1) + m;
    let (y, mo) = (total.div_euclid(12), total.rem_euclid(12) as u32 + 1);
    let last = match mo {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        _ => {
            if y % 4 == 0 && (y % 100 != 0 || y % 400 == 0) { 29 } else { 28 }
        }
    };
    NaiveDate::from_ymd_opt(y as i32, mo, d.day().min(last)).expect("дата в допустимом диапазоне")
}

fn monthly_rate(rate_bp: i64) -> f64 {
    rate_bp as f64 / 120_000.0
}

/// Аннуитетный платёж от остатка на остаток срока. i128 в минорных единицах.
fn annuity_payment(balance: i128, rate_bp: i64, months: i64) -> i128 {
    if balance <= 0 || months <= 0 {
        return 0;
    }
    if rate_bp == 0 {
        return div_round_half_even(balance, months as i128).max(1);
    }
    let i = monthly_rate(rate_bp);
    let k = (1.0 + i).powi(months as i32);
    let p = balance as f64 * (i * k) / (k - 1.0);
    (p.round() as i128).clamp(1, balance.saturating_mul(4))
}

/// Срок (месяцев), за который платёж закрывает остаток (для режима «срок»).
fn months_for_payment(balance: i128, rate_bp: i64, payment: i128) -> i64 {
    if balance <= 0 {
        return 0;
    }
    let i = monthly_rate(rate_bp);
    let interest = balance as f64 * i;
    if i == 0.0 {
        return div_round_half_even(balance as i128, payment.max(1) as i128) as i64;
    }
    if (payment as f64) <= interest {
        return 600; // платёж не покрывает проценты — считаем максимальным
    }
    let n = -(1.0 - interest / payment as f64).ln() / (1.0 + i).ln();
    (n.ceil() as i64).clamp(1, 600)
}

fn interest_of(balance: i128, rate_bp: i64) -> i128 {
    div_round_half_even(balance * rate_bp as i128, 120_000)
}

struct Pay {
    date: NaiveDate,
    amount: i128,
    mode_term: bool,
}

fn load_payments(conn: &Connection, loan_id: i64) -> Result<Vec<Pay>> {
    let mut st = conn.prepare(
        "SELECT date, amount_minor, mode FROM loan_payments WHERE loan_id = ?1 ORDER BY date, id",
    )?;
    let rows = st.query_map(params![loan_id], |r| {
        Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?, r.get::<_, String>(2)?))
    })?;
    let mut out = Vec::new();
    for r in rows {
        let (d, a, m) = r?;
        let date = NaiveDate::parse_from_str(&d, "%Y-%m-%d")?;
        out.push(Pay { date, amount: a as i128, mode_term: m == "term" });
    }
    Ok(out)
}

#[derive(Serialize)]
pub struct ScheduleRow {
    pub no: i64,
    pub date: String,
    pub payment_minor: i64,
    pub payment: String,
    pub interest_minor: i64,
    pub interest: String,
    pub body_minor: i64,
    pub body: String,
    pub balance_after_minor: i64,
    pub balance_after: String,
    /// применённое в этом периоде частичное погашение (в тело долга)
    pub repayment_minor: i64,
    pub repayment: String,
    /// "paid" — платёж до даты отчёта включительно, "plan" — предстоящий
    pub status: String,
}

/// Помесячная симуляция графика от выдачи до полного погашения.
/// Погашения применяются на датах (к ближайшему платежу после них) и
/// пересчитывают план: режим payment — платёж, режим term — остаток срока.
pub fn simulate(conn: &Connection, loan: &Loan, as_of: &str) -> Result<Vec<ScheduleRow>> {
    let as_of = NaiveDate::parse_from_str(as_of, "%Y-%m-%d")?;
    let start = NaiveDate::parse_from_str(&loan.start_date, "%Y-%m-%d")?;
    let payments = load_payments(conn, loan.id)?;

    let annuity = loan.kind == "annuity";
    let mut balance = loan.principal_minor as i128;
    let mut months_left = loan.term_months;
    let mut payment = if annuity { annuity_payment(balance, loan.rate_bp, months_left) } else { 0 };
    let mut due = add_months(start, 1);
    let mut no: i64 = 0;
    let mut pi = 0usize;
    let mut rows: Vec<ScheduleRow> = Vec::new();

    while balance > 0 {
        if months_left <= 0 {
            // срок истёк, долг остался: финальный платёж всем остатком
            let interest = interest_of(balance, loan.rate_bp);
            let pay = balance + interest;
            balance = 0;
            no += 1;
            rows.push(make_row(no, due, pay, interest, pay - interest, 0, balance, &as_of));
            break;
        }
        let interest = interest_of(balance, loan.rate_bp);
        let (pay, body) = if annuity {
            let p = payment.min(balance + interest);
            (p, p - interest)
        } else {
            let b = div_round_half_even(balance, months_left as i128);
            (b + interest, b)
        };
        balance = (balance - body.min(balance)).max(0);
        months_left -= 1;
        no += 1;

        // погашения, наступившие к этому платежу
        let mut rep_applied: i128 = 0;
        while pi < payments.len() && payments[pi].date <= due {
            let p = &payments[pi];
            let applied = p.amount.min(balance);
            balance -= applied;
            rep_applied += applied;
            if balance > 0 && annuity {
                if p.mode_term {
                    months_left = months_for_payment(balance, loan.rate_bp, payment);
                } else {
                    payment = annuity_payment(balance, loan.rate_bp, months_left);
                }
            }
            pi += 1;
        }
        rows.push(make_row(no, due, pay, interest, body, rep_applied, balance, &as_of));
        if balance <= 0 {
            break;
        }
        due = add_months(due, 1);
        if no > 1200 {
            break; // страховка от бесконечного цикла при странных параметрах
        }
    }

    // погашения, не умествшиеся в график (после полного погашения) — показываем справочно
    while pi < payments.len() {
        let p = &payments[pi];
        no += 1;
        rows.push(make_row(no, p.date, 0, 0, 0, p.amount, 0, &as_of));
        pi += 1;
    }

    Ok(rows)
}

fn make_row(no: i64, date: NaiveDate, pay: i128, interest: i128, body: i128, rep: i128, balance_after: i128, as_of: &NaiveDate) -> ScheduleRow {
    let (pay, interest, body, rep, balance_after) = (
        pay as i64, interest as i64, body as i64, rep as i64, balance_after.max(0) as i64,
    );
    ScheduleRow {
        no,
        date: date.format("%Y-%m-%d").to_string(),
        payment: format_grouped(pay),
        payment_minor: pay,
        interest: format_grouped(interest),
        interest_minor: interest,
        body: format_grouped(body),
        body_minor: body,
        balance_after: format_grouped(balance_after),
        balance_after_minor: balance_after,
        repayment: format_grouped(rep),
        repayment_minor: rep,
        status: if date <= *as_of { "paid".to_string() } else { "plan".to_string() },
    }
}

/// Состояние кредита на дату — производное от симуляции (последний оплаченный
/// ряд даёт остаток, первый плановый — следующий платёж и его разбивку).
pub fn state_at(conn: &Connection, loan: &Loan, as_of: &str) -> Result<LoanState> {
    let rows = simulate(conn, loan, as_of)?;
    let paid = rows.iter().filter(|r| r.status == "paid").count() as i64;
    // остаток на дату = balance_after последнего оплаченного ряда, до первого платежа — вся сумма
    let remaining = rows.iter().rev().find(|r| r.status == "paid")
        .map(|r| r.balance_after_minor)
        .unwrap_or(loan.principal_minor);
    let next = rows.iter().find(|r| r.status == "plan");
    let closed = remaining <= 0;
    let (payment_next, interest_next, body_next) = match next {
        Some(r) => (r.payment_minor, r.interest_minor, r.body_minor),
        None => (0, 0, 0),
    };

    Ok(LoanState {
        loan_id: loan.id,
        monthly_payment_minor: payment_next,
        monthly_payment: format_grouped(payment_next),
        remaining_principal_minor: remaining.max(0),
        remaining_principal: format_grouped(remaining.max(0)),
        interest_portion_minor: interest_next,
        interest_portion: format_grouped(interest_next),
        principal_portion_minor: body_next,
        principal_portion: format_grouped(body_next),
        paid_months: paid,
        closed,
    })
}

pub fn schedule_for(conn: &Connection, id: i64, as_of: &str) -> Result<Vec<ScheduleRow>> {
    validate_date(as_of)?;
    let loan = all_loans(conn)?
        .into_iter()
        .find(|l| l.id == id)
        .ok_or_else(|| anyhow::anyhow!("Кредит не найден"))?;
    simulate(conn, &loan, as_of)
}

pub fn states_on(conn: &Connection, as_of: &str) -> Result<Vec<LoanState>> {
    validate_date(as_of)?;
    let mut out = Vec::new();
    for loan in all_loans(conn)? {
        out.push(state_at(conn, &loan, as_of)?);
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
pub async fn list_loans(state: State<'_, AppState>) -> Result<Vec<Loan>, String> {
    with_conn(&state, |c| all_loans(c))
}

#[tauri::command]
pub async fn add_loan(
    state: State<'_, AppState>,
    name: String,
    currency: String,
    amount: String,
    rate_bps: i64,
    start_date: String,
    term_months: i64,
    kind: String,
) -> Result<i64, String> {
    with_conn(&state, |c| create_loan(c, &name, &currency, parse_amount(&amount)?, rate_bps, &start_date, term_months, &kind))
}

#[tauri::command]
pub async fn delete_loan(state: State<'_, AppState>, id: i64) -> Result<(), String> {
    with_conn(&state, |c| remove_loan(c, id))
}

#[tauri::command]
#[allow(clippy::too_many_arguments)]
pub async fn update_loan(
    state: State<'_, AppState>,
    id: i64,
    name: String,
    currency: String,
    amount: String,
    rate_bps: i64,
    start_date: String,
    term_months: i64,
    kind: String,
) -> Result<(), String> {
    with_conn(&state, |c| edit_loan(c, id, &name, &currency, parse_amount(&amount)?, rate_bps, &start_date, term_months, &kind))
}

#[tauri::command]
pub async fn list_repayments(state: State<'_, AppState>, id: i64) -> Result<Vec<Repayment>, String> {
    with_conn(&state, |c| repayments_for(c, id))
}

#[tauri::command]
pub async fn delete_repayment(state: State<'_, AppState>, id: i64) -> Result<(), String> {
    with_conn(&state, |c| remove_repayment(c, id))
}

#[tauri::command]
pub async fn repay_loan(state: State<'_, AppState>, id: i64, date: String, amount: String, mode: String) -> Result<(), String> {
    with_conn(&state, |c| record_repayment(c, id, &date, parse_amount(&amount)?, &mode))
}

#[tauri::command]
pub async fn loan_states(state: State<'_, AppState>, as_of: String) -> Result<Vec<LoanState>, String> {
    with_conn(&state, |c| states_on(c, &as_of))
}

#[tauri::command]
pub async fn loan_schedule(state: State<'_, AppState>, id: i64, as_of: String) -> Result<Vec<ScheduleRow>, String> {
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

    fn loan(c: &Connection) -> Loan {
        let id = create_loan(c, "Ипотека", "KZT", 3_500_000_00, 1450, "2025-01-15", 240, "annuity").unwrap();
        all_loans(c).unwrap().into_iter().find(|l| l.id == id).unwrap()
    }

    #[test]
    fn crud_and_validation() {
        let c = conn();
        let id = create_loan(&c, "Ипотека", "KZT", 3_500_000_00, 1450, "2025-01-15", 240, "annuity").unwrap();
        assert_eq!(all_loans(&c).unwrap().len(), 1);
        assert!(create_loan(&c, "", "KZT", 100, 0, "2025-01-15", 12, "annuity").is_err()); // пустое имя
        assert!(create_loan(&c, "X", "GBP", 100, 0, "2025-01-15", 12, "annuity").is_err()); // валюта
        assert!(create_loan(&c, "X", "KZT", 0, 0, "2025-01-15", 12, "annuity").is_err()); // сумма
        assert!(create_loan(&c, "X", "KZT", 100, 200_000, "2025-01-15", 12, "annuity").is_err()); // ставка
        assert!(create_loan(&c, "X", "KZT", 100, 0, "2025-13-15", 12, "annuity").is_err()); // дата
        assert!(create_loan(&c, "X", "KZT", 100, 0, "2025-01-15", 0, "annuity").is_err()); // срок
        assert!(create_loan(&c, "X", "KZT", 100, 0, "2025-01-15", 12, "balloon").is_err()); // тип
        remove_loan(&c, id).unwrap();
        assert!(all_loans(&c).unwrap().is_empty());
        assert!(remove_loan(&c, id).is_err());
    }

    #[test]
    fn edit_loan_allowed_only_without_repayments() {
        let c = conn();
        let id = create_loan(&c, "Авто", "KZT", 2_000_000_00, 1400, "2026-01-15", 48, "annuity").unwrap();
        edit_loan(&c, id, "Авто кредит", "USD", 2_500_000_00, 950, "2026-02-01", 60, "differentiated").unwrap();
        let l = all_loans(&c).unwrap().into_iter().find(|x| x.id == id).unwrap();
        assert_eq!((l.name.as_str(), l.currency.as_str(), l.principal_minor, l.rate_bp, l.start_date.as_str(), l.term_months, l.kind.as_str()),
            ("Авто кредит", "USD", 2_500_000_00, 950, "2026-02-01", 60, "differentiated"));
        // валидация при редактировании та же
        assert!(edit_loan(&c, id, "", "KZT", 100, 0, "2026-01-15", 12, "annuity").is_err());

        record_repayment(&c, id, "2026-06-01", 10_000_00, "payment").unwrap();
        let err = edit_loan(&c, id, "X", "KZT", 100, 0, "2026-01-15", 12, "annuity").unwrap_err().to_string();
        assert!(err.contains("погашения"), "{err}");
        remove_repayment(&c, repayments_for(&c, id).unwrap()[0].id).unwrap(); // после отмены — снова можно
        edit_loan(&c, id, "Обратно", "KZT", 100, 0, "2026-01-15", 12, "annuity").unwrap();
        assert!(edit_loan(&c, 999, "X", "KZT", 100, 0, "2026-01-15", 12, "annuity").is_err());
    }

    #[test]
    fn annuity_state_and_repayment() {
        let c = conn();
        let l = loan(&c); // 3.5 млн, 14.5%, 240 мес, старт 2025-01-15
        let s = state_at(&c, &l, "2025-01-20").unwrap();
        assert!(!s.closed);
        assert_eq!(s.paid_months, 0);
        // первый платёж ≈ 44 800 тенге (3.5 млн, 14.5%, 20 лет)
        assert!((s.monthly_payment_minor - 4_480_000).abs() < 100_000, "{:?}", s.monthly_payment_minor);
        // проценты первого месяца ≈ 3.5 млн * 14.5%/12 = 42 291.67 тенге
        assert!((s.interest_portion_minor - 4_229_167).abs() < 50_000, "{:?}", s.interest_portion_minor);

        let s = state_at(&c, &l, "2026-01-20").unwrap();
        assert_eq!(s.paid_months, 12);
        let after_12 = s.remaining_principal_minor;
        assert!(after_12 < l.principal_minor);

        // частичное погашение 500к: режим «платёж» — остаток тела минус платёж, платёж пересчитан
        record_repayment(&c, l.id, "2026-02-01", 50_000_000, "payment").unwrap();
        let s = state_at(&c, &l, "2026-03-01").unwrap();
        assert!(s.remaining_principal_minor <= after_12 - 50_000_000 - 100_000); // тело за месяц + погашение
        assert!(s.monthly_payment_minor < {
            let before = state_at(&c, &l, "2026-01-20").unwrap().monthly_payment_minor;
            before
        });

        // режим «срок»: платёж не меняется, платёжеспособный срок сокращается
        let c2 = conn();
        let l2 = loan(&c2);
        let s0 = state_at(&c2, &l2, "2026-01-20").unwrap();
        record_repayment(&c2, l2.id, "2026-02-01", 50_000_000, "term").unwrap();
        let s1 = state_at(&c2, &l2, "2026-03-01").unwrap();
        assert_eq!(s1.monthly_payment_minor, s0.monthly_payment_minor);

        // полное погашение закрывает кредит
        record_repayment(&c2, l2.id, "2026-04-01", s1.remaining_principal_minor, "payment").unwrap();
        let s2 = state_at(&c2, &l2, "2026-05-01").unwrap();
        assert!(s2.closed);
        assert_eq!(s2.remaining_principal_minor, 0);
        assert_eq!(s2.monthly_payment_minor, 0);

        assert!(record_repayment(&c2, l2.id, "2026-06-01", 100, "bogus").is_err());
        assert!(record_repayment(&c2, l2.id, "2026-06-01", 0, "payment").is_err());
        assert!(record_repayment(&c2, 999, "2026-06-01", 100, "payment").is_err());

        // отмена погашения возвращает график к исходному виду
        let c3 = conn();
        let l3 = loan(&c3);
        let before = state_at(&c3, &l3, "2026-05-01").unwrap();
        record_repayment(&c3, l3.id, "2026-04-01", 50_000_000, "payment").unwrap();
        let reps = repayments_for(&c3, l3.id).unwrap();
        assert_eq!(reps.len(), 1);
        let after = state_at(&c3, &l3, "2026-05-01").unwrap();
        assert!(after.remaining_principal_minor < before.remaining_principal_minor);
        remove_repayment(&c3, reps[0].id).unwrap();
        let restored = state_at(&c3, &l3, "2026-05-01").unwrap();
        assert_eq!(restored.remaining_principal_minor, before.remaining_principal_minor);
        assert_eq!(restored.monthly_payment_minor, before.monthly_payment_minor);
        assert!(repayments_for(&c3, l3.id).unwrap().is_empty());
        assert!(remove_repayment(&c3, reps[0].id).is_err()); // повторное удаление — ошибка
    }

    #[test]
    fn zero_rate_and_differentiated() {
        let c = conn();
        let id = create_loan(&c, "Рассрочка", "KZT", 120_000_00, 0, "2026-01-31", 12, "annuity").unwrap();
        let l = all_loans(&c).unwrap().into_iter().find(|x| x.id == id).unwrap();
        let s = state_at(&c, &l, "2026-02-01").unwrap();
        assert_eq!(s.monthly_payment_minor, 10_000_00); // 120к / 12 без процентов
        assert_eq!(s.interest_portion_minor, 0);
        let s = state_at(&c, &l, "2027-03-01").unwrap(); // срок истёк
        assert_eq!(s.paid_months, 12);
        assert!(s.closed);

        let id = create_loan(&c, "Дифференцированный", "KZT", 120_000_00, 1200, "2026-01-01", 12, "differentiated").unwrap();
        let l = all_loans(&c).unwrap().into_iter().find(|x| x.id == id).unwrap();
        let s = state_at(&c, &l, "2026-01-15").unwrap();
        assert_eq!(s.principal_portion_minor, 10_000_00); // тело равными долями
        assert!((s.interest_portion_minor - 120_000).abs() < 10_000); // 120к тенге * 12%/12 = 1 200 тенге
    }

    #[test]
    fn schedule_rows_and_repayment_visible() {
        let c = conn();
        // рассрочка 120к без процентов: 12 рядов, до первого платежа все plan
        let id = create_loan(&c, "Рассрочка", "KZT", 120_000_00, 0, "2026-01-15", 12, "annuity").unwrap();
        let rows = schedule_for(&c, id, "2026-01-20").unwrap();
        assert_eq!(rows.len(), 12);
        assert!(rows.iter().all(|r| r.status == "plan"));
        assert_eq!(rows[0].date, "2026-02-15");
        assert_eq!(rows[0].payment_minor, 10_000_00);
        assert_eq!(rows[0].balance_after_minor, 110_000_00);
        assert_eq!(rows[11].balance_after_minor, 0);

        // часть периода оплачена
        let rows = schedule_for(&c, id, "2026-04-20").unwrap();
        assert_eq!(rows.iter().filter(|r| r.status == "paid").count(), 3);
        assert_eq!(rows[3].status, "plan");

        // частичное погашение 30к видно в графике, остаток и последующие ряды пересчитаны
        record_repayment(&c, id, "2026-04-01", 3_000_000, "payment").unwrap();
        let rows = schedule_for(&c, id, "2026-04-20").unwrap();
        let r3 = &rows[2]; // платёж 2026-04-15
        assert_eq!(r3.repayment_minor, 3_000_000);
        assert_eq!(r3.balance_after_minor, 120_000_00 - 3 * 10_000_00 - 3_000_000);
        // платёж пересчитан на остаток срока (9 месяцев): 6 000 00 / 9
        assert_eq!(rows[3].payment_minor, 666_667);
        assert_eq!(schedule_for(&c, 999, "2026-04-20").err().unwrap().to_string(), "Кредит не найден");
    }

    #[test]
    fn month_end_clamping_and_leap() {
        assert_eq!(add_months(NaiveDate::from_ymd_opt(2026, 1, 31).unwrap(), 1), NaiveDate::from_ymd_opt(2026, 2, 28).unwrap());
        assert_eq!(add_months(NaiveDate::from_ymd_opt(2024, 1, 31).unwrap(), 1), NaiveDate::from_ymd_opt(2024, 2, 29).unwrap());
        assert_eq!(add_months(NaiveDate::from_ymd_opt(2026, 12, 15).unwrap(), 13), NaiveDate::from_ymd_opt(2028, 1, 15).unwrap());
    }
}
