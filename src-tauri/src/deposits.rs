//! Вклады (депозиты): хранение в БД учёток, CRUD, пополнения и расчёт
//! графика начислений на дату. Проценты простые по фактическим дням
//! (ставка годовых, база 365), раз в accrual_months (0 — одно начисление
//! в конце срока): капитализацией (в тело) или выплатой (на руки);
//! payout_first у ежемесячных вкладов режет периоды до 1-го числа.
//! Пополнения дают проценты со своей даты до конца периода; удаление
//! пополнения откатывает пересчёт.

use anyhow::{bail, Result};
use chrono::{Datelike, NaiveDate};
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
    /// выплачивать проценты 1-го числа каждого месяца (для ежемесячного начисления)
    pub payout_first: bool,
    /// «KZ» или «RU»
    pub region: String,
    pub owner_id: Option<i64>,
    pub owner_name: Option<String>,
    pub bank_id: Option<i64>,
    pub bank_name: Option<String>,
    /// дата досрочного закрытия (полное снятие); раньше срока вклад больше не работает
    pub closed_on: Option<String>,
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
    /// сумма снятий на дату
    pub withdrawn_minor: i64,
    pub withdrawn: String,
    /// дата ближайшего начисления (пусто, если начислений больше не будет)
    pub next_accrual_date: String,
    /// сколько должно прийти на ближайшую дату начисления
    pub next_interest_minor: i64,
    pub next_interest: String,
    /// что вернёт вклад в конце срока (для истёкшего — сколько вернули)
    pub end_payout_minor: i64,
    pub end_payout: String,
    pub end_date: String,
    pub closed: bool,
}

#[derive(Serialize)]
pub struct Topup {
    pub id: i64,
    pub deposit_id: i64,
    pub date: String,
    /// со знаком: положительное — пополнение, отрицательное — частичное снятие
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
    if matches!(accrual_months, 0 | 1 | 3 | 6 | 12) {
        Ok(())
    } else {
        bail!("Период начисления: месяц, 3, 6, 12 месяцев или в конце срока")
    }
}

fn end_date_of(start: NaiveDate, term_months: i64) -> NaiveDate {
    add_months(start, term_months)
}

/// Фактическая дата окончания: срок вклада или более ранняя дата досрочного
/// закрытия (полное снятие), если она указана.
fn end_of(start: NaiveDate, term_months: i64, closed_on: Option<&str>) -> NaiveDate {
    let by_term = end_date_of(start, term_months);
    match closed_on.map(|s| NaiveDate::parse_from_str(s, "%Y-%m-%d").ok()).flatten() {
        Some(c) => c.min(by_term),
        None => by_term,
    }
}

fn check_ref(conn: &Connection, table: &str, id: Option<i64>, what: &str) -> Result<()> {
    let Some(i) = id else { return Ok(()) };
    let n: i64 = conn.query_row(&format!("SELECT count(*) FROM {table} WHERE id = ?1"), params![i], |r| r.get(0))?;
    if n == 0 {
        bail!("{what} не найден");
    }
    Ok(())
}

fn check_region(region: &str) -> Result<()> {
    if matches!(region, "KZ" | "RU") {
        Ok(())
    } else {
        bail!("Страна: KZ или RU")
    }
}

/// Ставка в процентах с дробным значением без лишних нулей: 1450 -> "14,5", 1200 -> "12".
pub fn rate_pct_label(rate_bp: i64) -> String {
    let rub = rate_bp / 100;
    let frac = rate_bp % 100;
    if frac == 0 {
        format!("{rub}")
    } else if frac % 10 == 0 {
        format!("{rub},{}", frac / 10)
    } else {
        format!("{rub},{frac:02}")
    }
}

/// Первое число месяца, следующего за `d`.
fn first_of_next_month(d: NaiveDate) -> Option<NaiveDate> {
    let (y, m) = if d.month() == 12 {
        (d.year() + 1, 1u32)
    } else {
        (d.year(), d.month() + 1)
    };
    NaiveDate::from_ymd_opt(y, m, 1)
}

pub fn all_deposits(conn: &Connection) -> Result<Vec<Deposit>> {
    let mut st = conn.prepare(
        "SELECT d.id, d.name, d.currency, d.principal_minor, d.rate_bp, d.start_date, d.term_months,
                d.accrual_months, d.capitalize, d.payout_first, d.region, d.closed_on, d.owner_id, o.name, d.bank_id, b.name
         FROM deposits d
         LEFT JOIN owners o ON o.id = d.owner_id
         LEFT JOIN banks b ON b.id = d.bank_id
         ORDER BY d.id",
    )?;
    let rows = st.query_map([], |r| {
        let p: i64 = r.get(3)?;
        let start: String = r.get(5)?;
        let term: i64 = r.get(6)?;
        let closed_on: Option<String> = r.get(11)?;
        let end = NaiveDate::parse_from_str(&start, "%Y-%m-%d")
            .map(|d| end_of(d, term, closed_on.as_deref()).format("%Y-%m-%d").to_string())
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
            payout_first: r.get::<_, i64>(9)? != 0,
            region: r.get(10)?,
            owner_id: r.get(12)?,
            owner_name: r.get(13)?,
            bank_id: r.get(14)?,
            bank_name: r.get(15)?,
            closed_on,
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
    payout_first: bool,
    owner_id: Option<i64>,
    bank_id: Option<i64>,
    region: &str,
) -> Result<i64> {
    let name = clean_name(name)?;
    check_deposit_fields(currency, principal_minor, rate_bp, start_date, term_months, accrual_months)?;
    check_region(region)?;
    check_ref(conn, "owners", owner_id, "Владелец")?;
    check_ref(conn, "banks", bank_id, "Банк")?;
    conn.execute(
        "INSERT INTO deposits(name, currency, principal_minor, rate_bp, start_date, term_months, accrual_months, capitalize, payout_first, owner_id, bank_id, region)
         VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12)",
        params![name, currency, principal_minor, rate_bp, start_date, term_months, accrual_months, capitalize as i64, payout_first as i64, owner_id, bank_id, region],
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
    payout_first: bool,
    owner_id: Option<i64>,
    bank_id: Option<i64>,
    region: &str,
) -> Result<()> {
    let name = clean_name(name)?;
    check_deposit_fields(currency, principal_minor, rate_bp, start_date, term_months, accrual_months)?;
    check_region(region)?;
    check_ref(conn, "owners", owner_id, "Владелец")?;
    check_ref(conn, "banks", bank_id, "Банк")?;
    let t: i64 = conn.query_row("SELECT COUNT(*) FROM deposit_topups WHERE deposit_id = ?1", params![id], |r| r.get(0))?;
    if t > 0 { bail!("Есть пополнения и снятия — сначала удалите их, тогда можно менять параметры") }
    let n = conn.execute(
        "UPDATE deposits SET name=?1, currency=?2, principal_minor=?3, rate_bp=?4, start_date=?5, term_months=?6, accrual_months=?7, capitalize=?8, payout_first=?9, owner_id=?10, bank_id=?11, region=?12 WHERE id=?13",
        params![name, currency, principal_minor, rate_bp, start_date, term_months, accrual_months, capitalize as i64, payout_first as i64, owner_id, bank_id, region, id],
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

/// Движение по вкладу: пополнение (сумма > 0) или частичное снятие (сумма < 0).
/// Дата — в пределах срока (от даты открытия до даты окончания). Снятие не может
/// превышать сумму на вкладе на эту дату; если после снятия на вкладе не остаётся
/// ничего, вклад закрывается досрочно — датой снятия.
pub fn record_topup(conn: &Connection, id: i64, date: &str, amount_minor: i64) -> Result<()> {
    validate_date(date)?;
    if amount_minor == 0 { bail!("Сумма движения не может быть нулевой") }
    if amount_minor.abs() > MAX_MINOR { bail!("Слишком большая сумма") }
    let dep = all_deposits(conn)?
        .into_iter()
        .find(|d| d.id == id)
        .ok_or_else(|| anyhow::anyhow!("Вклад не найден"))?;
    let d = NaiveDate::parse_from_str(date, "%Y-%m-%d")?;
    let start = NaiveDate::parse_from_str(&dep.start_date, "%Y-%m-%d")?;
    let end = end_of(start, dep.term_months, dep.closed_on.as_deref());
    if d < start { bail!("Дата раньше даты открытия вклада") }
    if d >= end { bail!("Вклад закрыт: дата окончания — {}", dep.end_date) }
    let take = -amount_minor;
    let available = if take > 0 {
        let a = state_at(conn, &dep, date)?.balance_minor;
        if take > a {
            bail!("Снятие больше суммы на вкладе на {date}: доступно {}", format_grouped(a));
        }
        a
    } else {
        if amount_minor > MAX_MINOR - dep.principal_minor { bail!("Слишком большая сумма") }
        0
    };
    conn.execute(
        "INSERT INTO deposit_topups(deposit_id, date, amount_minor) VALUES (?1,?2,?3)",
        params![id, date, amount_minor],
    )?;
    // сняли всё, что лежало, — вклад закрыт досрочно этой же датой
    if take == available && take > 0 {
        conn.execute("UPDATE deposits SET closed_on = ?1 WHERE id = ?2", params![date, id])?;
    }
    Ok(())
}

/// Отмена движения: график и проценты пересчитываются без него. Если вклад
/// закрыли досрочно полным снятием, а после отмены на ту дату остаётся хоть
/// что-то, вклад снова считается открытым до конца срока.
pub fn remove_topup(conn: &Connection, id: i64) -> Result<()> {
    let Ok(deposit_id) = conn.query_row("SELECT deposit_id FROM deposit_topups WHERE id = ?1", params![id], |r| r.get::<_, i64>(0)) else {
        bail!("Движение не найдено (возможно, уже удалено)")
    };
    let n = conn.execute("DELETE FROM deposit_topups WHERE id = ?1", params![id])?;
    if n == 0 { bail!("Движение не найдено (возможно, уже удалено)") }
    let closed_on: Option<String> = conn
        .query_row("SELECT closed_on FROM deposits WHERE id = ?1", params![deposit_id], |r| r.get(0))
        .unwrap_or(None);
    if let Some(c) = closed_on {
        let rest: i64 = conn.query_row(
            "SELECT COALESCE(sum(amount_minor), 0) FROM deposit_topups WHERE deposit_id = ?1 AND date <= ?2",
            params![deposit_id, c.clone()],
            |r| r.get(0),
        )?;
        let principal: i64 = conn.query_row("SELECT principal_minor FROM deposits WHERE id = ?1", params![deposit_id], |r| r.get(0))?;
        if principal + rest > 0 {
            conn.execute("UPDATE deposits SET closed_on = NULL WHERE id = ?1", params![deposit_id])?;
        }
    }
    Ok(())
}

// ---------------------------------------------------------------- расчёт

/// Проценты за `days` фактических дней на сумму `amount` при ставке `rate_bp` годовых.
fn interest_for(amount: i128, rate_bp: i64, days: i64) -> i128 {
    if amount == 0 || days <= 0 || rate_bp == 0 {
        return 0;
    }
    // снятые деньги перестают приносить процент с даты снятия — округление
    // симметрично, поэтому считаем от модуля и возвращаем знак
    let v = div_round_half_even(amount.abs() * rate_bp as i128 * days as i128, 10_000 * 365);
    if amount < 0 { -v } else { v }
}

/// Дней из периода `[a; b)`, попадающих в окно `[from; to)`.
fn overlap_days(a: NaiveDate, b: NaiveDate, from: NaiveDate, to: NaiveDate) -> i64 {
    (b.min(to) - a.max(from)).num_days().max(0)
}

/// Конец очередного периода начисления: 0 в accrual_months — «в конце срока»,
/// payout_first у ежемесячных вкладов — отсечь до 1-го числа следующего месяца.
fn period_end(dep: &Deposit, ps: NaiveDate, end: NaiveDate) -> NaiveDate {
    let mut p = if dep.accrual_months == 0 {
        end
    } else if dep.payout_first && dep.accrual_months == 1 {
        NaiveDate::from_ymd_opt(ps.year(), ps.month(), 1)
            .and_then(first_of_next_month)
            .unwrap_or_else(|| add_months(ps, 1))
    } else {
        add_months(ps, dep.accrual_months)
    };
    if p <= ps {
        p = add_months(ps, 1); // страховка: вклад с выплатой 1-го числа, открытый 1-го числа
    }
    p.min(end)
}

/// Проценты, накопленные вкладом за окно `[from; to)` — с пополнениями с их
/// дат и капитализацией. Нужно для «денежного потока»: за первый месяц вклада
/// окно начинается с даты открытия, за последний — заканчивается датой возврата.
pub fn accrued_between(conn: &Connection, dep: &Deposit, from: NaiveDate, to: NaiveDate) -> Result<i64> {
    if to <= from {
        return Ok(0);
    }
    let start = NaiveDate::parse_from_str(&dep.start_date, "%Y-%m-%d")?;
    let end = end_of(start, dep.term_months, dep.closed_on.as_deref());
    let topups = load_topups(conn, dep.id)?;

    let mut base = dep.principal_minor as i128;
    let mut ps = start;
    let mut ti = 0usize;
    let mut total: i128 = 0;
    let mut no: i64 = 0;

    while ps < end {
        let pe = period_end(dep, ps, end);
        let mut period_interest = interest_for(base, dep.rate_bp, (pe - ps).num_days());
        let mut in_window = interest_for(base, dep.rate_bp, overlap_days(ps, pe, from, to));
        while ti < topups.len() && topups[ti].0 <= pe {
            let (td, ta) = topups[ti];
            if td >= ps {
                // на дату самого начисления деньги уже не дают процентов (0 дней),
                // но тело меняется сразу — ряд с этой датой и есть точка движения
                period_interest += interest_for(ta, dep.rate_bp, (pe - td).num_days());
                in_window += interest_for(ta, dep.rate_bp, overlap_days(td, pe, from, to));
            }
            base += ta;
            ti += 1;
        }
        total += in_window;
        if dep.capitalize {
            base += period_interest;
        }
        ps = pe;
        no += 1;
        if no > 600 {
            break; // страховка
        }
    }
    Ok(i64::try_from(total).unwrap_or(i64::MAX))
}

/// Симуляция графика начислений от открытия до возврата вклада.
pub fn simulate(conn: &Connection, dep: &Deposit, as_of: &str) -> Result<Vec<AccrualRow>> {
    let as_of = NaiveDate::parse_from_str(as_of, "%Y-%m-%d")?;
    let start = NaiveDate::parse_from_str(&dep.start_date, "%Y-%m-%d")?;
    let end = end_of(start, dep.term_months, dep.closed_on.as_deref());
    let topups = load_topups(conn, dep.id)?;

    let mut balance = dep.principal_minor as i128;
    let mut period_start = start;
    let mut no: i64 = 0;
    let mut ti = 0usize;
    let mut rows: Vec<AccrualRow> = Vec::new();

    while period_start < end {
        let p_end = period_end(dep, period_start, end);
        let days = (p_end - period_start).num_days();

        // базовые проценты на остаток начала периода + проценты пополнений со своих дат
        let mut interest = interest_for(balance, dep.rate_bp, days);
        let mut applied: i128 = 0;
        while ti < topups.len() && topups[ti].0 <= p_end {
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

    // движения позже даты окончания (остались после досрочного закрытия) —
    // принимаем как есть, до возврата вклада, процентов они не дают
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
    let end = end_of(start, dep.term_months, dep.closed_on.as_deref());
    let closed = as_of >= end;

    // баланс на дату: balance_after последнего закрытого ряда
    // (финальный ряд возврата при незакрытом вкладе всегда в статусе plan)
    let last_paid = rows.iter().rev().find(|r| r.status == "paid");
    let balance = if closed {
        0
    } else {
        let base = last_paid.map(|r| r.balance_after_minor).unwrap_or(dep.principal_minor);
        // движения внутри текущего (ещё не закрытого) периода уже лежат на вкладе,
        // хотя в график попадут только в конце периода; строгое «>» — движения
        // ровно в дату закрытого ряда учтены самим рядом (balance_after)
        let pending: i64 = conn
            .query_row(
                "SELECT COALESCE(sum(amount_minor), 0) FROM deposit_topups
                 WHERE deposit_id = ?1 AND date > ?2 AND date <= ?3",
                params![
                    dep.id,
                    last_paid.map(|r| r.date.as_str()).unwrap_or(""),
                    as_of.format("%Y-%m-%d").to_string()
                ],
                |r| r.get(0),
            )
            .unwrap_or(0);
        base + pending
    };
    let accrued: i64 = rows.iter().filter(|r| r.status == "paid").map(|r| r.interest_minor).sum();
    let expected: i64 = rows.iter().map(|r| r.interest_minor).sum();
    let (topped_up, withdrawn): (i64, i64) = conn.query_row(
        "SELECT COALESCE(sum(CASE WHEN amount_minor > 0 THEN amount_minor ELSE 0 END), 0),
                COALESCE(-sum(CASE WHEN amount_minor < 0 THEN amount_minor ELSE 0 END), 0)
         FROM deposit_topups WHERE deposit_id = ?1 AND date <= ?2",
        params![dep.id, as_of.format("%Y-%m-%d").to_string()],
        |r| Ok((r.get(0)?, r.get(1)?)),
    ).unwrap_or((0, 0));
    // ближайший ряд начисления — первый плановый с ненулевым начислением
    // (последний ряд возврата начисления не имеет, и дату от него не показываем)
    let next = rows.iter().find(|r| r.status == "plan" && r.interest_minor > 0);
    let (next_date, next_interest) = match next {
        Some(r) => (r.date.clone(), r.interest_minor),
        None => (String::new(), 0),
    };
    // финальный ряд — возврат вклада в конце срока
    let end_payout = rows.last().map(|r| r.payout_minor).unwrap_or(0);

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
        withdrawn_minor: withdrawn,
        withdrawn: format_grouped(withdrawn),
        next_accrual_date: next_date,
        next_interest_minor: next_interest,
        next_interest: format_grouped(next_interest),
        end_payout_minor: end_payout,
        end_payout: format_grouped(end_payout),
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
    payout_first: bool,
    owner_id: Option<i64>,
    bank_id: Option<i64>,
    region: String,
) -> Result<i64, String> {
    with_conn(&state, |c| create_deposit(c, &name, &currency, parse_amount(&amount)?, rate_bps, &start_date, term_months, accrual_months, capitalize, payout_first, owner_id, bank_id, &region))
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
    payout_first: bool,
    owner_id: Option<i64>,
    bank_id: Option<i64>,
    region: String,
) -> Result<(), String> {
    with_conn(&state, |c| edit_deposit(c, id, &name, &currency, parse_amount(&amount)?, rate_bps, &start_date, term_months, accrual_months, capitalize, payout_first, owner_id, bank_id, &region))
}

#[tauri::command]
pub async fn list_topups(state: State<'_, AppState>, id: i64) -> Result<Vec<Topup>, String> {
    with_conn(&state, |c| topups_for(c, id))
}

#[tauri::command]
pub async fn add_topup(state: State<'_, AppState>, id: i64, date: String, amount: String) -> Result<(), String> {
    with_conn(&state, |c| record_topup(c, id, &date, parse_amount(&amount)?))
}

/// Частичное снятие с вклада; при полной сумме вклад закрывается досрочно.
#[tauri::command]
pub async fn add_withdrawal(state: State<'_, AppState>, id: i64, date: String, amount: String) -> Result<(), String> {
    with_conn(&state, |c| record_topup(c, id, &date, -parse_amount(&amount)?))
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
        let id = create_deposit(c, "Вклад", "KZT", 36_500_000, 1200, "2026-01-15", 3, 1, true, false, None, None, "KZ").unwrap();
        all_deposits(c).unwrap().into_iter().find(|d| d.id == id).unwrap()
    }

    #[test]
    fn crud_and_validation() {
        let c = conn();
        let id = create_deposit(&c, "Вклад", "KZT", 36_500_000, 1200, "2026-01-15", 3, 1, true, false, None, None, "KZ").unwrap();
        assert_eq!(all_deposits(&c).unwrap().len(), 1);
        assert!(create_deposit(&c, "", "KZT", 100, 0, "2026-01-15", 3, 1, true, false, None, None, "KZ").is_err()); // имя
        assert!(create_deposit(&c, "X", "GBP", 100, 0, "2026-01-15", 3, 1, true, false, None, None, "KZ").is_err()); // валюта
        assert!(create_deposit(&c, "X", "KZT", 0, 0, "2026-01-15", 3, 1, true, false, None, None, "KZ").is_err()); // сумма
        assert!(create_deposit(&c, "X", "KZT", 100, 0, "2026-01-15", 3, 2, true, false, None, None, "KZ").is_err()); // период начисления
        assert!(create_deposit(&c, "X", "KZT", 100, 0, "2026-13-15", 3, 1, true, false, None, None, "KZ").is_err()); // дата
        assert!(create_deposit(&c, "X", "KZT", 100, 0, "2026-01-15", 0, 1, true, false, None, None, "KZ").is_err()); // срок
        let d = all_deposits(&c).unwrap().into_iter().find(|x| x.id == id).unwrap();
        assert_eq!(d.end_date, "2026-04-15");
        remove_deposit(&c, id).unwrap();
        assert!(remove_deposit(&c, id).is_err());
    }

    #[test]
    fn edit_deposit_allowed_only_without_topups() {
        let c = conn();
        let id = create_deposit(&c, "Вклад", "KZT", 36_500_000, 1200, "2026-01-15", 3, 1, true, false, None, None, "KZ").unwrap();
        edit_deposit(&c, id, "Long", "USD", 73_000_000, 900, "2026-02-15", 6, 3, false, false, None, None, "KZ").unwrap();
        let d = all_deposits(&c).unwrap().into_iter().find(|x| x.id == id).unwrap();
        assert_eq!((d.name.as_str(), d.currency.as_str(), d.principal_minor, d.rate_bp, d.accrual_months, d.capitalize, d.end_date.as_str()),
            ("Long", "USD", 73_000_000, 900, 3, false, "2026-08-15"));

        record_topup(&c, id, "2026-03-01", 10_000_000).unwrap();
        let err = edit_deposit(&c, id, "X", "KZT", 100, 0, "2026-01-15", 3, 1, true, false, None, None, "KZ").unwrap_err().to_string();
        assert!(err.contains("пополнения"), "{err}");
        remove_topup(&c, topups_for(&c, id).unwrap()[0].id).unwrap();
        edit_deposit(&c, id, "Можно", "KZT", 100, 0, "2026-01-15", 3, 1, true, false, None, None, "KZ").unwrap();
        assert!(edit_deposit(&c, 999, "X", "KZT", 100, 0, "2026-01-15", 3, 1, true, false, None, None, "KZ").is_err());
        assert!(edit_deposit(&c, id, "X", "KZT", 100, 0, "2026-01-15", 3, 5, true, false, None, None, "KZ").is_err()); // период начисления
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
        let id = create_deposit(&c, "С выплатой", "KZT", 30_000_000, 1200, "2026-01-01", 12, 12, false, false, None, None, "KZ").unwrap();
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
        let id = create_deposit(&c, "Без процентов", "KZT", 100_000_00, 0, "2026-01-01", 6, 1, true, false, None, None, "KZ").unwrap();
        let rows = schedule_for(&c, id, "2026-07-01").unwrap();
        assert!(rows.iter().all(|r| r.interest_minor == 0));
        assert_eq!(rows.last().unwrap().payout_minor, 100_000_00);
    }

    #[test]
    fn rate_pct_label_keeps_fraction() {
        assert_eq!(rate_pct_label(1200), "12");
        assert_eq!(rate_pct_label(1450), "14,5");
        assert_eq!(rate_pct_label(1455), "14,55");
        assert_eq!(rate_pct_label(8), "0,08");
    }

    #[test]
    fn accrual_at_term_end_is_single_period() {
        let c = conn();
        // accrual_months = 0 — «в конце срока»: одно начисление на дату окончания
        let id = create_deposit(&c, "До конца срока", "KZT", 36_500_000, 1200, "2026-01-01", 12, 0, false, false, None, None, "KZ").unwrap();
        let d = all_deposits(&c).unwrap().into_iter().find(|x| x.id == id).unwrap();
        assert_eq!(d.accrual_months, 0);
        let rows = schedule_for(&c, id, "2026-06-01").unwrap();
        assert_eq!(rows.len(), 2); // начисление + возврат, оба на 2027-01-01
        assert_eq!(rows[0].date, "2027-01-01");
        assert_eq!(rows[0].days, 365);
        assert_eq!(rows[0].payout_minor, rows[0].interest_minor);
        assert_eq!(rows[1].payout_minor, 36_500_000);
        let s = state_at(&c, &d, "2026-06-01").unwrap();
        assert_eq!(s.next_accrual_date, "2027-01-01");
    }

    #[test]
    fn payout_first_aligns_periods_to_first_of_month() {
        let c = conn();
        // вклад открыт 15.01, выплата 1-го числа: первый период 15.01..01.02, далее по месяцам
        let id = create_deposit(&c, "Кошелёк", "KZT", 36_500_000, 1200, "2026-01-15", 3, 1, true, true, None, None, "KZ").unwrap();
        let rows = schedule_for(&c, id, "2026-01-20").unwrap();
        assert_eq!(rows.iter().map(|r| r.date.as_str()).collect::<Vec<_>>(),
            ["2026-02-01", "2026-03-01", "2026-04-01", "2026-04-15", "2026-04-15"]);
        // начисление 17 дней: 365 000 * 12% * 17/365 = 2 040.00
        assert_eq!(rows[0].days, 17);
        assert_eq!(rows[0].interest_minor, 204_000);
        // возврат вклада в конце срока — последний ряд
        assert_eq!(rows[4].payout_minor, rows[3].balance_after_minor);
        // вклад, открытый ровно 1-го числа: периоды с 1-го по 1-е
        let id2 = create_deposit(&c, "С 1-го числа", "KZT", 36_500_000, 1200, "2026-02-01", 2, 1, true, true, None, None, "KZ").unwrap();
        let rows2 = schedule_for(&c, id2, "2026-02-05").unwrap();
        assert_eq!(rows2.iter().map(|r| r.date.as_str()).collect::<Vec<_>>(),
            ["2026-03-01", "2026-04-01", "2026-04-01"]);
        assert_eq!(rows2[0].days, 28);
    }

    #[test]
    fn movements_inside_open_period_show_on_balance() {
        let c = conn();
        let d = dep(&c); // 365 000.00, 12%, помесячно, капитализация, старт 15.01.2026
        record_topup(&c, d.id, "2026-01-30", 36_500_000).unwrap();
        // первый период закроется только 15.02, а деньги на вкладе уже сегодня
        let s = state_at(&c, &d, "2026-02-01").unwrap();
        assert_eq!(s.balance_minor, 73_000_000);
        assert_eq!(s.topped_up_minor, 36_500_000);
        assert_eq!(s.accrued_minor, 0);

        // снятие уменьшает сумму на сегодня сразу же
        record_topup(&c, d.id, "2026-02-02", -3_650_000).unwrap();
        let s = state_at(&c, &d, "2026-02-05").unwrap();
        assert_eq!(s.balance_minor, 69_350_000);
        assert_eq!(s.topped_up_minor, 36_500_000);
        assert_eq!(s.withdrawn_minor, 3_650_000);
    }

    #[test]
    fn partial_withdrawal_stops_interest_from_its_date() {
        let c = conn();
        // один период начисления за весь срок: 01.01.2026..01.04.2026 = 90 дней
        let id = create_deposit(&c, "Вклад", "KZT", 36_500_000, 1200, "2026-01-01", 3, 12, true, false, None, None, "KZ").unwrap();
        // снятие половины 01.02: отнятые 182 500 не принесли 59 дней по 60.00 = 354 000
        record_topup(&c, id, "2026-02-01", -18_250_000).unwrap();
        let rows = schedule_for(&c, id, "2026-05-01").unwrap();
        assert_eq!(rows[0].topup_minor, -18_250_000);
        assert_eq!(rows[0].interest_minor, 90 * 12_000 - 59 * 6_000);
        assert_eq!(rows[0].balance_after_minor, 18_250_000 + rows[0].interest_minor);

        // больше, чем лежит на вкладе, снять нельзя
        assert!(record_topup(&c, id, "2026-02-05", -50_000_000).is_err());
        assert!(record_topup(&c, id, "2026-02-05", -15_000_000).is_ok());
    }

    #[test]
    fn full_withdrawal_closes_deposit_early() {
        let c = conn();
        let id = create_deposit(&c, "Вклад", "KZT", 36_500_000, 1200, "2026-01-01", 3, 1, true, false, None, None, "KZ").unwrap();
        let d = all_deposits(&c).unwrap().into_iter().find(|x| x.id == id).unwrap();
        // на 10.02 лежат 365 000 + проценты за январь (31 день по 120.00)
        let s = state_at(&c, &d, "2026-02-10").unwrap();
        assert_eq!(s.balance_minor, 36_500_000 + 31 * 12_000);
        record_topup(&c, id, "2026-02-10", -s.balance_minor).unwrap();

        let d = all_deposits(&c).unwrap().into_iter().find(|x| x.id == id).unwrap();
        assert_eq!(d.closed_on.as_deref(), Some("2026-02-10"));
        assert_eq!(d.end_date, "2026-02-10"); // вклад закрыт раньше срока
        let s = state_at(&c, &d, "2026-02-11").unwrap();
        assert!(s.closed && s.balance_minor == 0);
        assert_eq!(s.withdrawn_minor, 36_872_000);
        // график оборвался на дате закрытия: рядов за март нет
        let rows = schedule_for(&c, id, "2026-01-05").unwrap();
        assert_eq!(rows.iter().map(|r| r.date.as_str()).collect::<Vec<_>>(), vec!["2026-02-01", "2026-02-10", "2026-02-10"]);

        // отменили снятие — вклад снова открыт до конца срока
        remove_topup(&c, topups_for(&c, id).unwrap()[0].id).unwrap();
        let d = all_deposits(&c).unwrap().into_iter().find(|x| x.id == id).unwrap();
        assert_eq!(d.closed_on, None);
        assert_eq!(d.end_date, "2026-04-01");
    }

    #[test]
    fn movement_on_accrual_date_shows_immediately() {
        let c = conn();
        // вклад 30 000 000.00, 12%, ежемесячно с капитализацией, открыт 01.10.2026:
        // ряды начисления выходят 1-го числа, пополнение датировано ровно 01.12
        let id = create_deposit(&c, "Вклад", "KZT", 3_000_000_000, 1200, "2026-10-01", 6, 1, true, false, None, None, "KZ").unwrap();
        let d = all_deposits(&c).unwrap().into_iter().find(|x| x.id == id).unwrap();
        record_topup(&c, id, "2026-12-01", 3_000_000_000).unwrap();

        let rows = schedule_for(&c, id, "2026-12-17").unwrap();
        let on_date = rows.iter().find(|r| r.date == "2026-12-01").unwrap();
        assert_eq!(on_date.status, "paid");
        assert_eq!(on_date.topup_minor, 3_000_000_000); // пополнение попало в ряд своей даты

        // сумма на сегодня включает его сразу, а не после 01.01.2027
        let s = state_at(&c, &d, "2026-12-17").unwrap();
        assert_eq!(s.balance_minor, on_date.balance_after_minor);
        assert!(s.balance_minor >= 6_000_000_000, "тело 60 000 000 + проценты: {}", s.balance_minor);
        assert_eq!(s.topped_up_minor, 3_000_000_000);
        // и на саму дату пополнения уже видно
        assert_eq!(state_at(&c, &d, "2026-12-01").unwrap().balance_minor, s.balance_minor);
        // процент за декабрь считается по выросшей базе: ряд 01.01.2027 больше декабрьского
        let jan = rows.iter().find(|r| r.date == "2027-01-01").unwrap();
        assert!(jan.interest_minor > on_date.interest_minor, "{} > {}", jan.interest_minor, on_date.interest_minor);
    }

    #[test]
    fn expected_amounts_are_shown_by_date() {
        let c = conn();
        let d = dep(&c); // 365 000.00, 12%, ежемесячно, капитализация, старт 15.01.2026
        let s = state_at(&c, &d, "2026-01-20").unwrap();
        assert_eq!((s.next_accrual_date.as_str(), s.next_interest_minor), ("2026-02-15", 372_000));
        // в конце срока вернётся тело со всеми капитализированными процентами
        assert_eq!(s.end_payout_minor, d.principal_minor + s.expected_interest_minor);

        // без капитализации в конце срока возвращается только тело
        let id2 = create_deposit(&c, "С выплатой", "KZT", 30_000_000, 1200, "2026-01-01", 12, 12, false, false, None, None, "KZ").unwrap();
        let d2 = all_deposits(&c).unwrap().into_iter().find(|x| x.id == id2).unwrap();
        let s2 = state_at(&c, &d2, "2026-06-01").unwrap();
        assert_eq!(s2.end_payout_minor, 30_000_000);
        assert_eq!((s2.next_accrual_date.as_str(), s2.next_interest_minor), ("2027-01-01", 3_600_000));

        // истёкший вклад: ждать нечего, end_payout — сколько вернули
        let s3 = state_at(&c, &d, "2026-05-01").unwrap();
        assert_eq!(s3.next_accrual_date, "");
        assert_eq!(s3.next_interest_minor, 0);
        assert_eq!(s3.end_payout_minor, d.principal_minor + s3.expected_interest_minor);
    }

    #[test]
    fn owner_bank_and_region_are_validated() {
        let c = conn();
        c.execute("INSERT INTO owners(name) VALUES ('Анна')", []).unwrap();
        c.execute("INSERT INTO banks(name) VALUES ('Kaspi')", []).unwrap();
        let owner = c.query_row("SELECT id FROM owners LIMIT 1", [], |r| r.get::<_, i64>(0)).unwrap();
        let bank = c.query_row("SELECT id FROM banks LIMIT 1", [], |r| r.get::<_, i64>(0)).unwrap();
        let id = create_deposit(&c, "Вклад", "KZT", 100_00, 0, "2026-01-01", 3, 1, true, false, Some(owner), Some(bank), "RU").unwrap();
        let d = all_deposits(&c).unwrap().into_iter().find(|x| x.id == id).unwrap();
        assert_eq!((d.owner_name.as_deref(), d.bank_name.as_deref(), d.region.as_str(), d.closed_on.as_deref()), (Some("Анна"), Some("Kaspi"), "RU", None));
        assert!(create_deposit(&c, "X", "KZT", 100_00, 0, "2026-01-01", 3, 1, true, false, Some(999), None, "KZ").is_err());
        assert!(create_deposit(&c, "X", "KZT", 100_00, 0, "2026-01-01", 3, 1, true, false, None, Some(999), "KZ").is_err());
        assert!(create_deposit(&c, "X", "KZT", 100_00, 0, "2026-01-01", 3, 1, true, false, None, None, "US").is_err());
        assert!(create_deposit(&c, "X", "KZT", 100_00, 0, "2026-01-01", 3, 1, true, false, None, None, "KZ").is_ok());
    }

    #[test]
    fn accrued_between_clips_to_opening_and_maturity() {
        let c = conn();
        // 365 000.00 под 12% = ровно 120.00 в день (12 000 минорных единиц)
        let id = create_deposit(&c, "Вклад", "KZT", 36_500_000, 1200, "2026-01-15", 3, 1, false, false, None, None, "KZ").unwrap();
        let d = all_deposits(&c).unwrap().into_iter().find(|x| x.id == id).unwrap();
        let day = |a: &str, b: &str| {
            accrued_between(
                &c,
                &d,
                NaiveDate::parse_from_str(a, "%Y-%m-%d").unwrap(),
                NaiveDate::parse_from_str(b, "%Y-%m-%d").unwrap(),
            )
            .unwrap()
        };
        assert_eq!(day("2026-01-15", "2026-02-01"), 17 * 12_000); // первый месяц — с даты открытия
        assert_eq!(day("2026-02-01", "2026-03-01"), 28 * 12_000); // полный февраль
        assert_eq!(day("2026-04-01", "2026-04-15"), 14 * 12_000); // последний месяц — до возврата
        assert_eq!(day("2026-04-15", "2026-05-01"), 0); // после возврата

        // пополнение участвует в окне со своей даты
        record_topup(&c, id, "2026-02-10", 36_500_000).unwrap();
        assert_eq!(day("2026-02-01", "2026-03-01"), (28 + 19) * 12_000);

        // капитализация: начисления прошлых периодов тоже работают в новом окне
        let id2 = create_deposit(&c, "С капитализацией", "KZT", 36_500_000, 1200, "2026-01-01", 6, 1, true, false, None, None, "KZ").unwrap();
        let d2 = all_deposits(&c).unwrap().into_iter().find(|x| x.id == id2).unwrap();
        let grown = accrued_between(
            &c,
            &d2,
            NaiveDate::parse_from_str("2026-03-01", "%Y-%m-%d").unwrap(),
            NaiveDate::parse_from_str("2026-04-01", "%Y-%m-%d").unwrap(),
        )
        .unwrap();
        assert!(grown > 31 * 12_000, "март на выросшей базе: {grown}");
    }
}
