use anyhow::{anyhow, bail, Result};
use chrono::NaiveDate;
use rusqlite::{params, Connection, OptionalExtension};
use serde::Serialize;

use crate::dates::validate_date;
use crate::loans::add_months;
use crate::money::{div_round_half_even, format_grouped, MAX_MINOR};
use crate::rates::{self, SCALE};
use std::collections::HashMap;

pub const CURRENCIES: [&str; 4] = ["KZT", "USD", "EUR", "RUB"];

fn check_currency(c: &str) -> Result<()> {
    if CURRENCIES.contains(&c) { Ok(()) } else { bail!("Недопустимая валюта") }
}

fn check_kind(k: &str) -> Result<()> {
    if k == "income" || k == "expense" { Ok(()) } else { bail!("Недопустимый тип (income/expense)") }
}

fn check_signed(v: i64) -> Result<()> {
    if v.unsigned_abs() > MAX_MINOR as u64 { bail!("Слишком большая сумма") }
    Ok(())
}

fn db_err(e: rusqlite::Error, unique_msg: &str) -> anyhow::Error {
    let s = e.to_string();
    if s.contains("UNIQUE") {
        anyhow!("{}", unique_msg)
    } else if s.contains("FOREIGN KEY") {
        anyhow!("Нарушена связь с другой записью")
    } else {
        anyhow::Error::new(e)
    }
}

// ---------------------------------------------------------------- банки

#[derive(Serialize)]
pub struct Bank {
    pub id: i64,
    pub name: Option<String>,
    pub is_tax: bool,
}

#[derive(Serialize)]
pub struct Owner {
    pub id: i64,
    pub name: Option<String>,
    pub is_tax: bool,
}

fn clean_text(s: &str, what: &str) -> Result<String> {
    let t = s.trim();
    if t.is_empty() || t.chars().count() > 64 {
        bail!("{what}: от 1 до 64 символов");
    }
    Ok(t.to_string())
}

fn dict_list(conn: &Connection, table: &str) -> Result<Vec<(i64, String)>> {
    let mut st = conn.prepare(&format!("SELECT id, name FROM {table} ORDER BY name COLLATE NOCASE"))?;
    let rows = st.query_map([], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?)))?;
    Ok(rows.collect::<std::result::Result<Vec<_>, _>>()?)
}

fn dict_taken(conn: &Connection, table: &str, name: &str, except_id: i64) -> Result<bool> {
    let lower = name.to_lowercase();
    Ok(dict_list(conn, table)?.into_iter().any(|(id, n)| id != except_id && n.to_lowercase() == lower))
}

fn dict_add(conn: &Connection, table: &str, name: &str, what: &str, dup: &str) -> Result<i64> {
    let name = clean_text(name, what)?;
    if dict_taken(conn, table, &name, -1)? {
        bail!("{}", dup);
    }
    conn.execute(&format!("INSERT INTO {table}(name) VALUES (?1)"), params![name])?;
    Ok(conn.last_insert_rowid())
}

fn dict_rename(conn: &Connection, table: &str, id: i64, name: &str, what: &str, dup: &str, nf: &str) -> Result<()> {
    let name = clean_text(name, what)?;
    if dict_taken(conn, table, &name, id)? {
        bail!("{}", dup);
    }
    let n = conn.execute(&format!("UPDATE {table} SET name = ?1 WHERE id = ?2"), params![name, id])?;
    if n == 0 {
        bail!("{}", nf);
    }
    Ok(())
}

fn dict_delete(conn: &Connection, table: &str, col: &str, id: i64, word: &str) -> Result<()> {
    let name: Option<String> = conn
        .query_row(&format!("SELECT name FROM {table} WHERE id = ?1"), params![id], |r| r.get(0))
        .optional()?;
    let name = name.ok_or_else(|| anyhow!("{word} не найден"))?;
    let n: i64 = conn.query_row(
        &format!("SELECT count(*) FROM balance_lines WHERE {col} = ?1"),
        params![id],
        |r| r.get(0),
    )?;
    if n > 0 {
        bail!("{word} «{name}» используется в счетах ({n}). Сначала удалите или измените эти счета.");
    }
    conn.execute(&format!("DELETE FROM {table} WHERE id = ?1"), params![id])?;
    Ok(())
}

pub fn list_banks(conn: &Connection) -> Result<Vec<Bank>> {
    Ok(dict_list(conn, "banks")?.into_iter().map(|(id, name)| Bank { id, name: Some(name), is_tax: false }).collect())
}
pub fn add_bank(conn: &Connection, name: &str) -> Result<i64> {
    dict_add(conn, "banks", name, "Название банка", "Такой банк уже есть в списке")
}
pub fn rename_bank(conn: &Connection, id: i64, name: &str) -> Result<()> {
    dict_rename(conn, "banks", id, name, "Название банка", "Такой банк уже есть в списке", "Банк не найден")
}
pub fn delete_bank(conn: &Connection, id: i64) -> Result<()> {
    dict_delete(conn, "banks", "bank_id", id, "Банк")
}

// ---------------------------------------------------------------- владельцы

pub fn list_owners(conn: &Connection) -> Result<Vec<Owner>> {
    Ok(dict_list(conn, "owners")?.into_iter().map(|(id, name)| Owner { id, name: Some(name), is_tax: false }).collect())
}
pub fn add_owner(conn: &Connection, name: &str) -> Result<i64> {
    dict_add(conn, "owners", name, "Имя владельца", "Такой владелец уже есть в списке")
}
pub fn rename_owner(conn: &Connection, id: i64, name: &str) -> Result<()> {
    dict_rename(conn, "owners", id, name, "Имя владельца", "Такой владелец уже есть в списке", "Владелец не найден")
}
pub fn delete_owner(conn: &Connection, id: i64) -> Result<()> {
    dict_delete(conn, "owners", "owner_id", id, "Владелец")
}

// ---------------------------------------------------------------- счета (строки баланса)

const REGIONS: [&str; 2] = ["KZ", "RU"];

fn check_region(r: &str) -> Result<()> {
    if REGIONS.contains(&r) { Ok(()) } else { bail!("Регион: RU или KZ") }
}

fn region_name(r: &str) -> &'static str {
    match r {
        "RU" => "Россия",
        "KZ" => "Казахстан",
        _ => "—",
    }
}

#[derive(Serialize)]
pub struct Region {
    pub code: String,
    pub name: String,
}

/// Регионы в использовании: те, по которым заведены строки баланса.
/// Для наполнения списка фильтра, а не захардкоженного перечня.
pub fn list_regions(conn: &Connection) -> Result<Vec<Region>> {
    let mut st = conn.prepare("SELECT DISTINCT region FROM balance_lines ORDER BY region")?;
    let codes = st
        .query_map([], |r| r.get::<_, String>(0))?
        .collect::<std::result::Result<Vec<_>, _>>()?;
    Ok(codes
        .into_iter()
        .map(|code| Region {
            name: if region_name(&code) == "—" { code.clone() } else { region_name(&code).to_string() },
            code,
        })
        .collect())
}

fn check_owner(conn: &Connection, owner_id: i64) -> Result<()> {
    let n: i64 = conn.query_row("SELECT count(*) FROM owners WHERE id = ?1", params![owner_id], |r| r.get(0))?;
    if n == 0 { bail!("Владелец не найден") }
    Ok(())
}

#[derive(Serialize)]
pub struct Line {
    pub id: i64,
    pub owner_id: Option<i64>,
    pub owner: String,
    pub region_name: String,
    pub region: String,
    pub kind: String,
    pub bank_id: Option<i64>,
    pub bank_name: Option<String>,
    pub name: Option<String>,
    pub currency: String,
    pub is_deposit: bool,
    pub interest_rate_bps: i64,
    pub is_tax: bool,
    pub deposit_start_date: Option<String>,
    pub deposit_end_date: Option<String>,
    pub deposit_payout_mode: Option<String>,
    pub label: String,
}

fn make_label(owner: Option<&str>, region: &str, bank_name: Option<&str>, name: Option<&str>, currency: &str) -> String {
    let mut parts: Vec<String> = Vec::new();
    if let Some(o) = owner {
        parts.push(o.to_string());
    }
    parts.push(region_name(region).to_string());
    parts.push(bank_name.unwrap_or("Наличные").to_string());
    let prefix = parts.join(" · ");
    if let Some(n) = name {
        if !n.is_empty() {
            return format!("{prefix} · {n} ({currency})");
        }
    }
    format!("{prefix} ({currency})")
}

pub fn list_lines(conn: &Connection) -> Result<Vec<Line>> {
    let mut st = conn.prepare(
        "SELECT l.id, l.owner_id, o.name, l.region, l.kind, l.bank_id, b.name, l.name, l.currency, l.is_deposit, l.interest_rate_bps, l.is_tax, l.deposit_start_date, l.deposit_end_date, l.deposit_payout_mode
         FROM balance_lines l
         LEFT JOIN owners o ON o.id = l.owner_id
         LEFT JOIN banks b ON b.id = l.bank_id
         ORDER BY o.name COLLATE NOCASE, l.region, l.kind, b.name COLLATE NOCASE, l.name COLLATE NOCASE",
    )?;
    let rows = st.query_map([], |r| {
        let owner: Option<String> = r.get(2)?;
        let region: String = r.get(3)?;
        let bank_name: Option<String> = r.get(6)?;
        let name: String = r.get(7)?;
        let currency: String = r.get(8)?;
        let label = make_label(owner.as_deref(), &region, bank_name.as_deref(), Some(&name), &currency);
        Ok(Line {
            id: r.get(0)?,
            owner_id: r.get(1)?,
            owner: owner.unwrap_or_default(),
            region_name: region_name(&region).to_string(),
            region,
            kind: r.get(4)?,
            bank_id: r.get(5)?,
            bank_name,
            name: Some(name),
            currency,
            is_deposit: r.get(9)?,
            interest_rate_bps: r.get(10)?,
            is_tax: r.get(11)?,
            deposit_start_date: r.get(12)?,
            deposit_end_date: r.get(13)?,
            deposit_payout_mode: r.get(14)?,
            label,
        })
    })?;
    Ok(rows.collect::<std::result::Result<Vec<_>, _>>()?)
}

fn check_bank(conn: &Connection, kind: &str, bank_id: Option<i64>) -> Result<Option<i64>> {
    match kind {
        "cash" => Ok(None),
        "bank" => {
            let id = bank_id.ok_or_else(|| anyhow!("Выберите банк"))?;
            let n: i64 = conn.query_row("SELECT count(*) FROM banks WHERE id = ?1", params![id], |r| r.get(0))?;
            if n == 0 { bail!("Банк не найден") }
            Ok(Some(id))
        }
        _ => bail!("Тип счёта: bank или cash"),
    }
}

#[allow(clippy::too_many_arguments)]
fn line_exists(
    conn: &Connection,
    owner_id: i64,
    region: &str,
    kind: &str,
    bank_id: Option<i64>,
    name: &str,
    currency: &str,
    except_id: i64,
) -> Result<bool> {
    let mut st = conn.prepare(
        "SELECT name FROM balance_lines
         WHERE owner_id IS ?1 AND region = ?2 AND kind = ?3 AND bank_id IS ?4 AND currency = ?5 AND id <> ?6",
    )?;
    let rows = st.query_map(params![owner_id, region, kind, bank_id, currency, except_id], |r| r.get::<_, String>(0))?;
    for n in rows {
        if n?.to_lowercase() == name.to_lowercase() {
            return Ok(true);
        }
    }
    Ok(false)
}

const LINE_DUP: &str = "Такой счёт уже существует (владелец, регион, банк, название и валюта совпадают)";

pub fn add_line(
    conn: &Connection,
    owner_id: i64,
    region: &str,
    kind: &str,
    bank_id: Option<i64>,
    name: &str,
    currency: &str,
    is_deposit: bool,
    interest_rate_bps: i64,
    is_tax: bool,
    deposit_start_date: Option<&str>,
    deposit_end_date: Option<&str>,
    deposit_payout_mode: &str,
) -> Result<i64> {
    let name = name.trim().to_string();
    check_owner(conn, owner_id)?;
    check_region(region)?;
    check_currency(currency)?;
    let bank_id = check_bank(conn, kind, bank_id)?;
    if line_exists(conn, owner_id, region, kind, bank_id, &name, currency, -1)? {
        bail!("{}", LINE_DUP);
    }
    conn.execute(
        "INSERT INTO balance_lines(owner_id, region, kind, bank_id, name, currency, is_deposit, interest_rate_bps, is_tax, deposit_start_date, deposit_end_date, deposit_payout_mode) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12)",
        params![owner_id, region, kind, bank_id, name, currency, is_deposit, interest_rate_bps, if is_tax { 1 } else { 0 }, deposit_start_date, deposit_end_date, deposit_payout_mode],
    )?;
    Ok(conn.last_insert_rowid())
}

/// Тип и валюта счёта не меняются (позиции привязаны к ним); меняются владелец, регион, банк и название.
pub fn update_line(
    conn: &Connection,
    id: i64,
    owner_id: i64,
    region: &str,
    bank_id: Option<i64>,
    name: &str,
    is_deposit: bool,
    interest_rate_bps: i64,
    is_tax: bool,
    deposit_start_date: Option<&str>,
    deposit_end_date: Option<&str>,
    deposit_payout_mode: &str,
) -> Result<()> {
    let name = name.trim().to_string();
    check_owner(conn, owner_id)?;
    check_region(region)?;
    let cur: Option<(String, String)> = conn
        .query_row("SELECT kind, currency FROM balance_lines WHERE id = ?1", params![id], |r| Ok((r.get(0)?, r.get(1)?)))
        .optional()?;
    let (kind, currency) = cur.ok_or_else(|| anyhow!("Счёт не найден"))?;
    let bank_id = check_bank(conn, &kind, bank_id)?;
    if line_exists(conn, owner_id, region, &kind, bank_id, &name, &currency, id)? {
        bail!("{}", LINE_DUP);
    }
    conn.execute(
        "UPDATE balance_lines SET owner_id = ?1, region = ?2, bank_id = ?3, name = ?4, is_deposit = ?5, interest_rate_bps = ?6, is_tax = ?7, deposit_start_date = ?8, deposit_end_date = ?9, deposit_payout_mode = ?10 WHERE id = ?11",
        params![owner_id, region, bank_id, name, if is_deposit { 1 } else { 0 }, interest_rate_bps, if is_tax { 1 } else { 0 }, deposit_start_date, deposit_end_date, deposit_payout_mode, id],
    )?;
    Ok(())
}

/// Удаляет счёт вместе с его позициями.
pub fn delete_line(conn: &Connection, id: i64) -> Result<()> {
    let n = conn.execute("DELETE FROM balance_lines WHERE id = ?1", params![id])?;
    if n == 0 { bail!("Счёт не найден") }
    Ok(())
}

// ---------------------------------------------------------------- позиции баланса

#[derive(Serialize)]
pub struct Snapshot {
    pub id: i64,
    pub line_id: i64,
    pub line_label: String,
    pub date: String,
    pub currency: String,
    pub amount_minor: i64,
    pub amount: String,
    pub is_draft: bool,
}

pub fn list_snapshots(conn: &Connection) -> Result<Vec<Snapshot>> {
    let mut st = conn.prepare(
        "SELECT s.id, s.line_id, o.name, l.region, b.name, l.name, l.currency, s.date, s.amount_minor, s.is_draft
         FROM balance_snapshots s
         JOIN balance_lines l ON l.id = s.line_id
         LEFT JOIN owners o ON o.id = l.owner_id
         LEFT JOIN banks b ON b.id = l.bank_id
         ORDER BY s.date DESC, o.name COLLATE NOCASE, b.name COLLATE NOCASE, l.name COLLATE NOCASE",
    )?;
    let rows = st.query_map([], |r| {
        let owner: Option<String> = r.get(2)?;
        let region: String = r.get(3)?;
        let bank_name: Option<String> = r.get(4)?;
        let line_name: String = r.get(5)?;
        let currency: String = r.get(6)?;
        let m: i64 = r.get(8)?;
        Ok(Snapshot {
            id: r.get(0)?,
            line_id: r.get(1)?,
            line_label: make_label(owner.as_deref(), &region, bank_name.as_deref(), Some(&line_name), &currency),
            date: r.get(7)?,
            currency,
            amount_minor: m,
            amount: format_grouped(m),
            is_draft: r.get::<_, i64>(9)? != 0,
        })
    })?;
    Ok(rows.collect::<std::result::Result<Vec<_>, _>>()?)
}

const SNAP_DUP: &str = "Для этого счёта на эту дату позиция уже существует";

fn line_currency(conn: &Connection, line_id: i64) -> Result<String> {
    let c: Option<String> = conn
        .query_row("SELECT currency FROM balance_lines WHERE id = ?1", params![line_id], |r| r.get(0))
        .optional()?;
    c.ok_or_else(|| anyhow!("Счёт не найден"))
}

pub fn add_snapshot(conn: &Connection, line_id: i64, date: &str, amount_minor: i64) -> Result<i64> {
    validate_date(date)?;
    check_signed(amount_minor)?;
    line_currency(conn, line_id)?;
    conn.execute(
        "INSERT INTO balance_snapshots(line_id, date, amount_minor) VALUES (?1, ?2, ?3)",
        params![line_id, date, amount_minor],
    )
    .map_err(|e| db_err(e, SNAP_DUP))?;
    Ok(conn.last_insert_rowid())
}

pub fn update_snapshot(conn: &Connection, id: i64, line_id: i64, date: &str, amount_minor: i64) -> Result<()> {
    validate_date(date)?;
    check_signed(amount_minor)?;
    line_currency(conn, line_id)?;
    let n = conn
        .execute(
            "UPDATE balance_snapshots SET line_id = ?1, date = ?2, amount_minor = ?3, is_draft = 0 WHERE id = ?4",
            params![line_id, date, amount_minor, id],
        )
        .map_err(|e| db_err(e, SNAP_DUP))?;
    if n == 0 { bail!("Позиция не найдена") }
    Ok(())
}

pub fn delete_snapshot(conn: &Connection, id: i64) -> Result<()> {
    let n = conn.execute("DELETE FROM balance_snapshots WHERE id = ?1", params![id])?;
    if n == 0 { bail!("Позиция не найдена") }
    Ok(())
}

// ---------------------------------------------------------------- актуальные остатки

#[derive(Serialize)]
pub struct LineBalance {
    pub line_id: i64,
    pub label: String,
    pub owner_id: Option<i64>,
    pub owner: String,
    pub region: String,
    pub region_name: String,
    pub place: String,
    pub name: Option<String>,
    pub is_tax: bool,
    pub currency: String,
    pub date: Option<String>,
    pub amount_minor: Option<i64>,
    pub amount: Option<String>,
    pub is_draft: bool,
}

#[derive(Serialize)]
pub struct GroupPart {
    pub currency: String,
    pub amount_minor: i64,
    pub amount: String,
}

#[derive(Serialize)]
pub struct GroupTotal {
    pub label: String,
    pub parts: Vec<GroupPart>,
    pub kzt_minor: Option<i64>,
    pub kzt: Option<String>,
}

#[derive(Serialize)]
pub struct RateUsed {
    pub currency: String,
    pub rate: String,
    pub source_date: String,
    pub source: String,
    pub gap_days: i64,
}

#[derive(Serialize)]
pub struct Balances {
    pub rows: Vec<LineBalance>,
    pub groups: Vec<GroupTotal>,
    pub grand_kzt_minor: Option<i64>,
    pub grand_kzt: Option<String>,
    pub rates: Vec<RateUsed>,
    pub missing_rates: Vec<String>,
}

fn cur_pos(c: &str) -> usize {
    CURRENCIES.iter().position(|x| *x == c).unwrap_or(usize::MAX)
}

fn fmt_rate(rs: i64) -> String {
    format!("{}.{:04}", rs / SCALE, (rs % SCALE) / 100)
}

fn add_part(parts: &mut Vec<(String, i64)>, cur: &str, m: i64) -> Result<()> {
    match parts.iter_mut().find(|e| e.0 == cur) {
        Some(e) => e.1 = e.1.checked_add(m).ok_or_else(|| anyhow!("Переполнение суммы"))?,
        None => parts.push((cur.to_string(), m)),
    }
    Ok(())
}

/// Эквивалент в KZT: суммы × курсы без промежуточного округления, одно банковское округление в конце.
fn to_kzt(parts: &[(String, i64)], rate_map: &HashMap<String, Option<rates::Rate>>) -> Option<i64> {
    let mut sum: i128 = 0;
    for (cur, amount) in parts {
        let r = rate_map.get(cur)?.as_ref()?;
        sum += (*amount as i128) * (r.rate_scaled as i128);
    }
    i64::try_from(div_round_half_even(sum, SCALE as i128)).ok()
}

/// (ключ сортировки, подпись группы)
fn group_key(row: &LineBalance, group: &str) -> ((String, usize), String) {
    let pos = cur_pos(&row.currency);
    let owner = if row.owner.is_empty() { "—".to_string() } else { row.owner.clone() };
    match group {
        "currency" => ((String::new(), pos), row.currency.clone()),
        "region" => ((row.region_name.clone(), 0), row.region_name.clone()),
        "region_currency" => ((row.region_name.clone(), pos), format!("{} · {}", row.region_name, row.currency)),
        "owner" => ((owner.clone(), 0), owner),
        "owner_currency" => ((owner.clone(), pos), format!("{} · {}", owner, row.currency)),
        _ => ((String::new(), 0), "Всего".to_string()),
    }
}

const GROUPS: [&str; 6] = ["currency", "region", "region_currency", "owner", "owner_currency", "all"];

/// Остаток по каждому счёту = последняя позиция на дату <= as_of (нет позиций -> date/amount = None).
/// Итоги группируются по `group`; эквиваленты в KZT считаются по курсам из кэша на as_of.
pub fn current_balances(
    conn: &Connection,
    as_of: &str,
    owner_id: Option<i64>,
    region: Option<&str>,
    hide_zero: bool,
    group: &str,
) -> Result<Balances> {
    validate_date(as_of)?;
    if let Some(r) = region {
        check_region(r)?;
    }
    if !GROUPS.contains(&group) {
        bail!("Недопустимая группировка итогов");
    }
    let mut st = conn.prepare(
        "SELECT l.id, l.owner_id, o.name, l.region, b.name, l.name, l.currency,
            (SELECT s.date FROM balance_snapshots s
              WHERE s.line_id = l.id AND s.date <= ?1 ORDER BY s.date DESC LIMIT 1),
            (SELECT s.amount_minor FROM balance_snapshots s
              WHERE s.line_id = l.id AND s.date <= ?1 ORDER BY s.date DESC LIMIT 1),
            COALESCE((SELECT s.is_draft FROM balance_snapshots s
              WHERE s.line_id = l.id AND s.date <= ?1 ORDER BY s.date DESC LIMIT 1), 0),
            l.is_tax, l.is_deposit, l.interest_rate_bps
         FROM balance_lines l
         LEFT JOIN owners o ON o.id = l.owner_id
         LEFT JOIN banks b ON b.id = l.bank_id
         WHERE (?2 IS NULL OR l.owner_id = ?2) AND (?3 IS NULL OR l.region = ?3)
         ORDER BY o.name COLLATE NOCASE, l.region, l.kind, b.name COLLATE NOCASE, l.name COLLATE NOCASE",
    )?;
    let rows = st.query_map(params![as_of, owner_id, region], |r| {
        let owner: Option<String> = r.get(2)?;
        let region: String = r.get(3)?;
        let bank_name: Option<String> = r.get(4)?;
        let name: String = r.get(5)?;
        let currency: String = r.get(6)?;
        let amount_minor: Option<i64> = r.get(8)?;
        Ok(LineBalance {
            line_id: r.get(0)?,
            label: make_label(owner.as_deref(), &region, bank_name.as_deref(), Some(&name), &currency),
            owner_id: r.get(1)?,
            owner: owner.unwrap_or_default(),
            region_name: region_name(&region).to_string(),
            region,
            place: bank_name.unwrap_or_else(|| "Наличные".to_string()),
            name: Some(name),
            currency,
            is_tax: r.get(10)?,
            date: r.get(7)?,
            amount_minor,
            amount: amount_minor.map(format_grouped),
            is_draft: r.get::<_, Option<i64>>(9)?.unwrap_or(0) != 0,
        })
    })?;
    let mut out = rows.collect::<std::result::Result<Vec<_>, _>>()?;
    if hide_zero {
        out.retain(|r| r.amount_minor != Some(0));
    }

    // суммы по группам и общие суммы по валютам
    let mut agg: Vec<((String, usize), String, Vec<(String, i64)>)> = Vec::new();
    let mut all: Vec<(String, i64)> = Vec::new();
    for row in &out {
        let Some(m) = row.amount_minor else { continue };
        let (key, label) = group_key(row, group);
        let idx = match agg.iter().position(|e| e.0 == key) {
            Some(i) => i,
            None => {
                agg.push((key, label, Vec::new()));
                agg.len() - 1
            }
        };
        add_part(&mut agg[idx].2, &row.currency, m)?;
        add_part(&mut all, &row.currency, m)?;
    }
    all.sort_by_key(|e| cur_pos(&e.0));

    // курсы на as_of по каждой валюте, которая встречается в суммах
    let mut rate_map: HashMap<String, Option<rates::Rate>> = HashMap::new();
    for (cur, _) in &all {
        rate_map.insert(cur.clone(), rates::lookup(conn, cur, as_of)?);
    }

    agg.sort_by(|a, b| a.0.cmp(&b.0));
    let groups: Vec<GroupTotal> = agg
        .into_iter()
        .map(|(_, label, mut parts)| {
            parts.sort_by_key(|e| cur_pos(&e.0));
            let kzt_minor = to_kzt(&parts, &rate_map);
            GroupTotal {
                label,
                kzt: kzt_minor.map(format_grouped),
                kzt_minor,
                parts: parts
                    .into_iter()
                    .map(|(currency, m)| GroupPart { amount: format_grouped(m), currency, amount_minor: m })
                    .collect(),
            }
        })
        .collect();

    let grand_kzt_minor = to_kzt(&all, &rate_map);

    let mut rates_used = Vec::new();
    let mut missing = Vec::new();
    for (cur, _) in &all {
        if cur == "KZT" {
            continue;
        }
        match rate_map.get(cur).and_then(|r| r.as_ref()) {
            Some(r) => rates_used.push(RateUsed {
                rate: fmt_rate(r.rate_scaled),
                gap_days: rates::gap_days(as_of, &r.source_date),
                source_date: r.source_date.clone(),
                source: r.source.clone(),
                currency: cur.clone(),
            }),
            None => missing.push(cur.clone()),
        }
    }

    Ok(Balances {
        rows: out,
        groups,
        grand_kzt: grand_kzt_minor.map(format_grouped),
        grand_kzt_minor,
        rates: rates_used,
        missing_rates: missing,
    })
}

// ---------------------------------------------------------------- перенос остатков (черновики)

#[derive(Serialize)]
pub struct CopyResult {
    pub created: usize,
    pub skipped_existing: usize,
    pub skipped_closed: usize,
    pub skipped_empty: usize,
}

/// Копирует на дату `target` последнюю известную позицию каждого счёта (раньше этой даты) как черновик.
/// Пропускаются: счета с позицией на эту дату, закрытые (последний остаток 0) и счета без истории.
pub fn copy_balances_to_date(conn: &Connection, target: &str) -> Result<CopyResult> {
    validate_date(target)?;
    conn.execute_batch("SAVEPOINT copy_balances;")?;
    let res = (|| -> Result<CopyResult> {
        let mut out = CopyResult { created: 0, skipped_existing: 0, skipped_closed: 0, skipped_empty: 0 };
        let ids = {
            let mut st = conn.prepare("SELECT id FROM balance_lines ORDER BY id")?;
            let rows = st.query_map([], |r| r.get::<_, i64>(0))?;
            rows.collect::<std::result::Result<Vec<i64>, _>>()?
        };
        for id in ids {
            let exists: i64 = conn.query_row(
                "SELECT count(*) FROM balance_snapshots WHERE line_id = ?1 AND date = ?2",
                params![id, target],
                |r| r.get(0),
            )?;
            if exists > 0 {
                out.skipped_existing += 1;
                continue;
            }
            let src: Option<i64> = conn
                .query_row(
                    "SELECT amount_minor FROM balance_snapshots WHERE line_id = ?1 AND date < ?2 ORDER BY date DESC LIMIT 1",
                    params![id, target],
                    |r| r.get(0),
                )
                .optional()?;
            match src {
                None => out.skipped_empty += 1,
                Some(0) => out.skipped_closed += 1,
                Some(m) => {
                    conn.execute(
                        "INSERT INTO balance_snapshots(line_id, date, amount_minor, is_draft) VALUES (?1, ?2, ?3, 1)",
                        params![id, target, m],
                    )?;
                    out.created += 1;
                }
            }
        }
        Ok(out)
    })();
    match res {
        Ok(v) => {
            conn.execute_batch("RELEASE copy_balances;")?;
            Ok(v)
        }
        Err(e) => {
            let _ = conn.execute_batch("ROLLBACK TO copy_balances; RELEASE copy_balances;");
            Err(e)
        }
    }
}

pub fn confirm_snapshot(conn: &Connection, id: i64) -> Result<()> {
    let n = conn.execute("UPDATE balance_snapshots SET is_draft = 0 WHERE id = ?1 AND is_draft = 1", params![id])?;
    if n == 0 { bail!("Черновик не найден (возможно, уже подтверждён)") }
    Ok(())
}

pub fn confirm_drafts(conn: &Connection, date: &str) -> Result<usize> {
    validate_date(date)?;
    Ok(conn.execute("UPDATE balance_snapshots SET is_draft = 0 WHERE date = ?1 AND is_draft = 1", params![date])?)
}

pub fn discard_drafts(conn: &Connection, date: &str) -> Result<usize> {
    validate_date(date)?;
    Ok(conn.execute("DELETE FROM balance_snapshots WHERE date = ?1 AND is_draft = 1", params![date])?)
}

// ---------------------------------------------------------------- категории

#[derive(Serialize)]
pub struct Category {
    pub id: i64,
    pub name: Option<String>,
    pub is_tax: bool,
    #[serde(rename = "type")]
    pub kind: String,
    pub is_interest: bool,
}

pub fn list_categories(conn: &Connection) -> Result<Vec<Category>> {
    let mut st = conn.prepare(
        "SELECT id, name, type, is_interest, is_tax FROM categories ORDER BY type, name COLLATE NOCASE",
    )?;
    let rows = st.query_map([], |r| {
        Ok(Category { id: r.get(0)?, name: r.get(1)?, kind: r.get(2)?, is_interest: r.get::<_, i64>(3)? != 0, is_tax: r.get::<_, i64>(4)? != 0 })
    })?;
    Ok(rows.collect::<std::result::Result<Vec<_>, _>>()?)
}

fn clean_name(name: &str) -> Result<String> {
    let n = name.trim();
    if n.is_empty() || n.chars().count() > 64 {
        bail!("Название категории: от 1 до 64 символов");
    }
    Ok(n.to_string())
}

fn count_ops(conn: &Connection, category_id: i64) -> Result<i64> {
    Ok(conn.query_row("SELECT count(*) FROM operations WHERE category_id = ?1", params![category_id], |r| r.get(0))?)
}

fn name_exists(conn: &Connection, kind: &str, name: &str, except_id: i64) -> Result<bool> {
    let lower = name.to_lowercase();
    let mut st = conn.prepare("SELECT name FROM categories WHERE type = ?1 AND id <> ?2")?;
    let names = st.query_map(params![kind, except_id], |r| r.get::<_, String>(0))?;
    for n in names {
        if n?.to_lowercase() == lower {
            return Ok(true);
        }
    }
    Ok(false)
}

pub fn add_category(conn: &Connection, name: &str, kind: &str, is_interest: bool, is_tax: bool) -> Result<i64> {
    let name = clean_name(name)?;
    check_kind(kind)?;
    if name_exists(conn, kind, &name, -1)? { bail!("Такая категория уже существует") }
    conn.execute(
        "INSERT INTO categories(name, type, is_interest, is_tax) VALUES (?1, ?2, ?3, ?4)",
        params![name, kind, is_interest as i64, is_tax as i64],
    )?;
    Ok(conn.last_insert_rowid())
}

pub fn update_category(conn: &Connection, id: i64, name: &str, kind: &str, is_interest: bool, is_tax: bool) -> Result<()> {
    let name = clean_name(name)?;
    check_kind(kind)?;
    let cur: Option<String> = conn
        .query_row("SELECT type FROM categories WHERE id = ?1", params![id], |r| r.get(0))
        .optional()?;
    let cur = cur.ok_or_else(|| anyhow!("Категория не найдена"))?;
    if cur != kind {
        let n = count_ops(conn, id)?;
        if n > 0 { bail!("Нельзя изменить тип: к категории привязано {n} операций") }
    }
    if name_exists(conn, kind, &name, id)? { bail!("Такая категория уже существует") }
    conn.execute(
        "UPDATE categories SET name = ?1, type = ?2, is_interest = ?3, is_tax = ?4 WHERE id = ?5",
        params![name, kind, is_interest as i64, is_tax as i64, id],
    )?;
    Ok(())
}

pub fn delete_category(conn: &Connection, id: i64) -> Result<()> {
    let name: Option<String> = conn
        .query_row("SELECT name FROM categories WHERE id = ?1", params![id], |r| r.get(0))
        .optional()?;
    let name = name.ok_or_else(|| anyhow!("Категория не найдена"))?;
    let n = count_ops(conn, id)?;
    if n > 0 {
        bail!("К категории «{name}» привязано {n} операций. Переназначьте их на другую категорию или удалите операции.");
    }
    conn.execute("DELETE FROM categories WHERE id = ?1", params![id])?;
    Ok(())
}

// ---------------------------------------------------------------- операции

#[derive(Serialize)]
pub struct Operation {
    pub id: i64,
    pub date: String,
    #[serde(rename = "type")]
    pub kind: String,
    pub currency: String,
    pub amount_minor: i64,
    pub amount: String,
    pub category_id: Option<i64>,
    pub category_name: Option<String>,
    pub comment: Option<String>,
    /// проводка порождена расписанием (op_rules.id)
    pub rule_id: Option<i64>,
    /// интервал расписания-источника (для бейджа), None — разовая
    pub recurrence: Option<String>,
}

#[derive(Serialize)]
pub struct OpRule {
    pub id: i64,
    pub date: String,
    #[serde(rename = "type")]
    pub kind: String,
    pub currency: String,
    /// валюта пересчёта (None — проводки в currency)
    pub to_currency: Option<String>,
    /// ручной курс to за 1 from ×1e6 (None — системный курс на дату проводки)
    pub rate_scaled: Option<i64>,
    pub rate: Option<String>,
    pub amount_minor: i64,
    pub amount: String,
    pub category_id: Option<i64>,
    pub category_name: Option<String>,
    pub comment: Option<String>,
    pub recurrence: String,
    pub recurrence_count: Option<i64>,
    pub recurrence_end: Option<String>,
    /// дата следующей проводки (NULL — расписание завершено)
    pub next_due: Option<String>,
    pub done_count: i64,
}

fn validate_op(
    conn: &Connection,
    date: &str,
    kind: &str,
    currency: &str,
    amount_minor: i64,
    category_id: Option<i64>,
    comment: Option<&str>,
) -> Result<Option<String>> {
    validate_date(date)?;
    check_kind(kind)?;
    check_currency(currency)?;
    if amount_minor <= 0 { bail!("Сумма операции должна быть больше нуля") }
    check_signed(amount_minor)?;
    if let Some(cid) = category_id {
        let ct: Option<String> = conn
            .query_row("SELECT type FROM categories WHERE id = ?1", params![cid], |r| r.get(0))
            .optional()?;
        match ct {
            None => bail!("Категория не найдена"),
            Some(t) if t != kind => bail!("Тип категории не совпадает с типом операции"),
            _ => {}
        }
    }
    let comment = comment.map(|c| c.trim()).filter(|c| !c.is_empty()).map(|c| c.to_string());
    if comment.as_ref().map_or(false, |c| c.chars().count() > 500) {
        bail!("Комментарий: не более 500 символов");
    }
    // хотя бы один след: без категории и комментария проводку не найти и не объяснить
    if category_id.is_none() && comment.is_none() {
        bail!("Укажите категорию или напишите комментарий");
    }
    Ok(comment)
}

pub const RECURRENCES: [&str; 4] = ["daily", "weekly", "monthly", "yearly"];

/// Дата k-го повтора (0 — якорь). Считаем от якоря, а не цепочкой: clamp к концу
/// месяца не должен «съедать» день следующих проводок.
fn occurrence_date(anchor: NaiveDate, rec: &str, k: i64) -> NaiveDate {
    match rec {
        "daily" => anchor + chrono::Duration::days(k),
        "weekly" => anchor + chrono::Duration::days(7 * k),
        "monthly" => add_months(anchor, k),
        _ => add_months(anchor, 12 * k), // yearly
    }
}

/// Перевод суммы в другую валюту. rate_scaled — ручной курс (единиц «to» за 1 «from», ×1e6),
/// иначе системный курс НБРК на дату (через lookup с откатом на предыдущий).
fn convert_amount(
    conn: &Connection,
    amount: i64,
    from: &str,
    to: &str,
    on_date: &str,
    rate_scaled: Option<i64>,
) -> Result<i64> {
    if from == to {
        return Ok(amount);
    }
    let (num, den) = match rate_scaled {
        Some(rs) => (amount as i128 * rs as i128, SCALE as i128),
        None => {
            let rf = rates::lookup(conn, from, on_date)?.ok_or_else(|| anyhow!("Нет курса {from} на {on_date}"))?;
            let rt = rates::lookup(conn, to, on_date)?.ok_or_else(|| anyhow!("Нет курса {to} на {on_date}"))?;
            (amount as i128 * rf.rate_scaled as i128, rt.rate_scaled as i128)
        }
    };
    i64::try_from(div_round_half_even(num, den)).map_err(|_| anyhow!("Слишком большая сумма после пересчёта"))
}

/// Разовая операция без пересчёта (удобно в тестах и внутренних вызовах).
#[cfg(test)]
pub fn add_operation(
    conn: &Connection,
    date: &str,
    kind: &str,
    currency: &str,
    amount_minor: i64,
    category_id: Option<i64>,
    comment: Option<&str>,
) -> Result<i64> {
    insert_op(conn, date, kind, currency, amount_minor, category_id, comment, None, None)
}

/// Разовая операция с возможным пересчётом в другую валюту (manual_rate — строка вида "4.5").
#[allow(clippy::too_many_arguments)]
pub fn add_operation_converted(
    conn: &Connection,
    date: &str,
    kind: &str,
    currency: &str,
    amount_minor: i64,
    category_id: Option<i64>,
    comment: Option<&str>,
    to_currency: Option<&str>,
    manual_rate: Option<&str>,
) -> Result<i64> {
    let to = norm_to_currency(to_currency, currency)?;
    let rate = parse_rate(manual_rate)?;
    if rate.is_some() && to.is_none() { bail!("Курс указан — выберите валюту пересчёта") }
    let real_currency = to.clone().unwrap_or_else(|| currency.to_string());
    let real_amount = match to {
        Some(t) => convert_amount(conn, amount_minor, currency, &t, date, rate)?,
        None => amount_minor,
    };
    insert_op(conn, date, kind, &real_currency, real_amount, category_id, comment, None, None)
}

fn norm_to_currency(to: Option<&str>, from: &str) -> Result<Option<String>> {
    let t = to.map(str::trim).filter(|t| !t.is_empty() && *t != from).map(|t| t.to_string());
    if let Some(t) = &t {
        if !CURRENCIES.contains(&t.as_str()) { bail!("Недопустимая валюта пересчёта") }
    }
    Ok(t)
}

fn parse_rate(s: Option<&str>) -> Result<Option<i64>> {
    match s.map(str::trim).filter(|s| !s.is_empty()) {
        Some(s) => {
            let rs = rates::parse_decimal_scaled(s)?;
            if rs <= 0 { bail!("Курс должен быть больше нуля") }
            Ok(Some(rs))
        }
        None => Ok(None),
    }
}

#[allow(clippy::too_many_arguments)]
fn insert_op(
    conn: &Connection,
    date: &str,
    kind: &str,
    currency: &str,
    amount_minor: i64,
    category_id: Option<i64>,
    comment: Option<&str>,
    rule_id: Option<i64>,
    rec: Option<&str>,
) -> Result<i64> {
    let comment = validate_op(conn, date, kind, currency, amount_minor, category_id, comment)?;
    conn.execute(
        "INSERT INTO operations(date, type, currency, amount_minor, category_id, comment, recurrence, rule_id)
         VALUES (?1,?2,?3,?4,?5,?6,?7,?8)",
        params![date, kind, currency, amount_minor, category_id, comment, rec, rule_id],
    )
    .map_err(|e| db_err(e, "Такая операция уже существует"))?;
    Ok(conn.last_insert_rowid())
}

/// Создание расписания. Проводки порождаются только за прошедшие даты (до today включительно),
/// остальные появятся при следующих запусках через refresh_rules.
#[allow(clippy::too_many_arguments)]
pub fn create_rule(
    conn: &Connection,
    date: &str,
    kind: &str,
    currency: &str,
    amount_minor: i64,
    category_id: Option<i64>,
    comment: Option<&str>,
    rec: &str,
    count: Option<i64>,
    end: Option<&str>,
    to_currency: Option<&str>,
    manual_rate: Option<&str>,
    today: &str,
) -> Result<(i64, usize)> {
    if !RECURRENCES.contains(&rec) { bail!("Интервал повтора: ежедневно, еженедельно, ежемесячно или ежегодно") }
    validate_date(date)?;
    let anchor = NaiveDate::parse_from_str(date, "%Y-%m-%d")?;
    let end = match end {
        Some(e) => {
            validate_date(e)?;
            let e = NaiveDate::parse_from_str(e, "%Y-%m-%d")?;
            if e < anchor { bail!("Дата окончания раньше начала") }
            Some(e)
        }
        None => None,
    };
    if let Some(c) = count {
        if !(1..=600).contains(&c) { bail!("Число операций: от 1 до 600") }
    }
    let to = norm_to_currency(to_currency, currency)?;
    let rate = parse_rate(manual_rate)?;
    if rate.is_some() && to.is_none() { bail!("Курс указан — выберите валюту пересчёта") }
    // курс на валидность сразу, даже если первая проводка ещё не пришла
    let cur = to.clone().unwrap_or_else(|| currency.to_string());
    if to.is_some() { convert_amount(conn, amount_minor, currency, &cur, date, rate)?; }
    validate_op(conn, date, kind, &cur, amount_minor, category_id, comment)?;

    conn.execute(
        "INSERT INTO op_rules(date, type, currency, to_currency, rate_scaled, amount_minor, category_id, comment, recurrence, recurrence_count, recurrence_end, next_due, done_count)
         VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?1,0)",
        params![date, kind, currency, to, rate, amount_minor, category_id, comment, rec, count, end.map(|e| e.format("%Y-%m-%d").to_string())],
    )?;
    let id = conn.last_insert_rowid();
    let made = advance_rule(conn, id, today)?;
    Ok((id, made))
}

/// Правка расписания: сумма, валюта/пересчёт, категория, комментарий, интервал,
/// лимит и дата окончания. Якорь (дата начала) и тип не меняются — на них держится
/// уже созданная история. Проводки, порождённые ранее, остаются как есть; меняются
/// только будущие даты и суммы. Завершённое расписание можно «оживить», увеличив лимит
/// или отодвинув окончание. Возвращает число новых проводок, созданных после правки.
#[allow(clippy::too_many_arguments)]
pub fn edit_rule(
    conn: &Connection,
    id: i64,
    currency: &str,
    amount_minor: i64,
    category_id: Option<i64>,
    comment: Option<&str>,
    rec: &str,
    count: Option<i64>,
    end: Option<&str>,
    to_currency: Option<&str>,
    manual_rate: Option<&str>,
    today: &str,
) -> Result<usize> {
    if !RECURRENCES.contains(&rec) { bail!("Интервал повтора: ежедневно, еженедельно, ежемесячно или ежегодно") }
    let (kind, date_s): (String, String) = conn.query_row(
        "SELECT type, date FROM op_rules WHERE id = ?1",
        params![id],
        |r| Ok((r.get(0)?, r.get(1)?)),
    ).optional()?.ok_or_else(|| anyhow!("Расписание не найдено"))?;
    let anchor = NaiveDate::parse_from_str(&date_s, "%Y-%m-%d")?;
    let end = match end {
        Some(e) => {
            validate_date(e)?;
            let e = NaiveDate::parse_from_str(e, "%Y-%m-%d")?;
            if e < anchor { bail!("Дата окончания раньше начала") }
            Some(e)
        }
        None => None,
    };
    if let Some(c) = count {
        if !(1..=600).contains(&c) { bail!("Число операций: от 1 до 600") }
        let done: i64 = conn.query_row("SELECT done_count FROM op_rules WHERE id = ?1", params![id], |r| r.get(0))?;
        if (c as i64) < done { bail!("Лимит меньше, чем уже создано операций ({done})") }
    }
    let to = norm_to_currency(to_currency, currency)?;
    let rate = parse_rate(manual_rate)?;
    if rate.is_some() && to.is_none() { bail!("Курс указан — выберите валюту пересчёта") }
    let cur = to.clone().unwrap_or_else(|| currency.to_string());
    if to.is_some() { convert_amount(conn, amount_minor, currency, &cur, &date_s, rate)?; }
    validate_op(conn, &date_s, &kind, &cur, amount_minor, category_id, comment)?;

    let n = conn.execute(
        "UPDATE op_rules SET currency=?2, to_currency=?3, rate_scaled=?4, amount_minor=?5, category_id=?6,
                comment=?7, recurrence=?8, recurrence_count=?9, recurrence_end=?10
         WHERE id=?1",
        params![id, currency, to, rate, amount_minor, category_id, comment, rec, count, end.map(|e| e.format("%Y-%m-%d").to_string())],
    )?;
    if n == 0 { bail!("Расписание не найдено") }
    advance_rule(conn, id, today)
}

/// Порождает проводки расписания за все даты <= today. Возвращает число созданных.
pub fn advance_rule(conn: &Connection, id: i64, today: &str) -> Result<usize> {
    let r = conn.query_row(
        "SELECT date, type, currency, to_currency, rate_scaled, amount_minor, category_id, comment,
                recurrence, recurrence_count, recurrence_end, done_count
         FROM op_rules WHERE id = ?1",
        params![id],
        |row| Ok((
            row.get::<_, String>(0)?, row.get::<_, String>(1)?, row.get::<_, String>(2)?,
            row.get::<_, Option<String>>(3)?, row.get::<_, Option<i64>>(4)?, row.get::<_, i64>(5)?,
            row.get::<_, Option<i64>>(6)?, row.get::<_, Option<String>>(7)?, row.get::<_, String>(8)?,
            row.get::<_, Option<i64>>(9)?, row.get::<_, Option<String>>(10)?, row.get::<_, i64>(11)?,
        )),
    ).optional()?.ok_or_else(|| anyhow!("Расписание не найдено"))?;
    let (date_s, kind, currency, to, rate, amount, category, comment, rec, count, end_s, mut k) = r;
    let anchor = NaiveDate::parse_from_str(&date_s, "%Y-%m-%d")?;
    let end = match &end_s { Some(e) => Some(NaiveDate::parse_from_str(e, "%Y-%m-%d")?), None => None };
    let upto = NaiveDate::parse_from_str(today, "%Y-%m-%d")?;
    let to_cur = to.clone().unwrap_or_else(|| currency.clone());
    let mut made = 0usize;

    loop {
        if let Some(c) = count { if k >= c { break } }
        if k >= 2400 { break } // страховка для бесконечных правил с давним якорем
        let d = occurrence_date(anchor, &rec, k);
        if d > upto { break }
        if let Some(e) = end { if d > e { break } }
        let real = convert_amount(conn, amount, &currency, &to_cur, &d.format("%Y-%m-%d").to_string(), rate)?;
        insert_op(conn, &d.format("%Y-%m-%d").to_string(), &kind, &to_cur, real, category, comment.as_deref(), Some(id), Some(&rec))?;
        k += 1;
        made += 1;
    }

    // следующая дата: первая, до которой ещё надо дорасти; NULL — всё сделано
    let next: Option<String> = if count.map_or(false, |c| k >= c) {
        None
    } else {
        let d = occurrence_date(anchor, &rec, k);
        match end { Some(e) if d > e => None, _ => Some(d.format("%Y-%m-%d").to_string()) }
    };
    conn.execute("UPDATE op_rules SET done_count = ?1, next_due = ?2 WHERE id = ?3", params![k, next, id])?;
    Ok(made)
}

/// Даты будущих проводок правил, которым нужен системный курс (до today включительно).
/// Нужны перед стартом, чтобы ensure_rates успел скачать курсы за эти даты.
pub fn pending_rule_dates(conn: &Connection, today: &str) -> Result<Vec<String>> {
    let upto = NaiveDate::parse_from_str(today, "%Y-%m-%d")?;
    let mut st = conn.prepare(
        "SELECT date, recurrence, recurrence_count, recurrence_end, done_count
         FROM op_rules WHERE next_due IS NOT NULL AND next_due <= ?1 AND to_currency IS NOT NULL AND rate_scaled IS NULL",
    )?;
    let rules = st.query_map(params![today], |r| {
        Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?, r.get::<_, Option<i64>>(2)?,
            r.get::<_, Option<String>>(3)?, r.get::<_, i64>(4)?))
    })?;
    let mut out = Vec::new();
    for row in rules {
        let (date_s, rec, count, end, mut k) = row?;
        let anchor = NaiveDate::parse_from_str(&date_s, "%Y-%m-%d")?;
        let end = match &end { Some(e) => Some(NaiveDate::parse_from_str(e, "%Y-%m-%d")?), None => None };
        while k < 2400 && count.map_or(true, |c| k < c) {
            let d = occurrence_date(anchor, &rec, k);
            if d > upto { break }
            if let Some(e) = end { if d > e { break } }
            out.push(d.format("%Y-%m-%d").to_string());
            k += 1;
        }
    }
    out.sort();
    out.dedup();
    Ok(out)
}

/// Дозаполнить все расписания до даты (вызывается при старте приложения).
pub fn refresh_rules(conn: &Connection, today: &str) -> Result<usize> {
    let ids: Vec<i64> = conn
        .prepare("SELECT id FROM op_rules WHERE next_due IS NOT NULL AND next_due <= ?1 ORDER BY id")?
        .query_map(params![today], |r| r.get(0))?
        .collect::<std::result::Result<_, _>>()?;
    let mut made = 0;
    for id in ids {
        made += advance_rule(conn, id, today)?;
    }
    Ok(made)
}

pub fn list_rules(conn: &Connection) -> Result<Vec<OpRule>> {
    let mut st = conn.prepare(
        "SELECT r.id, r.date, r.type, r.currency, r.to_currency, r.rate_scaled, r.amount_minor, r.category_id, c.name, r.comment,
                r.recurrence, r.recurrence_count, r.recurrence_end, r.next_due, r.done_count
         FROM op_rules r LEFT JOIN categories c ON c.id = r.category_id ORDER BY r.id",
    )?;
    let rows = st.query_map([], |row| {
        let amount: i64 = row.get(6)?;
        let rate_scaled: Option<i64> = row.get(5)?;
        Ok(OpRule {
            id: row.get(0)?,
            date: row.get(1)?,
            kind: row.get(2)?,
            currency: row.get(3)?,
            to_currency: row.get(4)?,
            rate: rate_scaled.map(|rs| format!("{}.{:04}", rs / SCALE, (rs % SCALE) / 100)),
            rate_scaled,
            amount_minor: amount,
            amount: format_grouped(amount),
            category_id: row.get(7)?,
            category_name: row.get(8)?,
            comment: row.get(9)?,
            recurrence: row.get(10)?,
            recurrence_count: row.get(11)?,
            recurrence_end: row.get(12)?,
            next_due: row.get(13)?,
            done_count: row.get(14)?,
        })
    })?;
    Ok(rows.collect::<std::result::Result<Vec<_>, _>>()?)
}

/// Удалить расписание; с ним — все порождённые им проводки.
pub fn remove_rule(conn: &Connection, id: i64) -> Result<()> {
    let n = conn.execute("DELETE FROM op_rules WHERE id = ?1", params![id])?;
    if n == 0 { bail!("Расписание не найдено") }
    conn.execute("DELETE FROM operations WHERE rule_id = ?1", params![id])?;
    Ok(())
}

pub fn update_operation(
    conn: &Connection,
    id: i64,
    date: &str,
    kind: &str,
    currency: &str,
    amount_minor: i64,
    category_id: Option<i64>,
    comment: Option<&str>,
) -> Result<()> {
    let comment = validate_op(conn, date, kind, currency, amount_minor, category_id, comment)?;
    let n = conn
        .execute(
            "UPDATE operations SET date=?1, type=?2, currency=?3, amount_minor=?4, category_id=?5, comment=?6 WHERE id=?7",
            params![date, kind, currency, amount_minor, category_id, comment, id],
        )
        .map_err(|e| db_err(e, "Такая операция уже существует"))?;
    if n == 0 { bail!("Операция не найдена") }
    Ok(())
}

pub fn delete_operation(conn: &Connection, id: i64) -> Result<()> {
    let n = conn.execute("DELETE FROM operations WHERE id = ?1", params![id])?;
    if n == 0 { bail!("Операция не найдена") }
    Ok(())
}

pub fn list_operations(
    conn: &Connection,
    from: Option<&str>,
    to: Option<&str>,
    kind: Option<&str>,
    category_id: Option<i64>,
) -> Result<Vec<Operation>> {
    if let Some(d) = from { validate_date(d)? }
    if let Some(d) = to { validate_date(d)? }
    if let Some(k) = kind { check_kind(k)? }
    let mut st = conn.prepare(
        "SELECT o.id, o.date, o.type, o.currency, o.amount_minor, o.category_id, c.name, o.comment, o.rule_id, o.recurrence
         FROM operations o LEFT JOIN categories c ON c.id = o.category_id
         WHERE (?1 IS NULL OR o.date >= ?1)
           AND (?2 IS NULL OR o.date <= ?2)
           AND (?3 IS NULL OR o.type = ?3)
           AND (?4 IS NULL OR o.category_id = ?4)
         ORDER BY o.date ASC, o.id ASC",
    )?;
    let rows = st.query_map(params![from, to, kind, category_id], |r| {
        let m: i64 = r.get(4)?;
        Ok(Operation {
            id: r.get(0)?,
            date: r.get(1)?,
            kind: r.get(2)?,
            currency: r.get(3)?,
            amount_minor: m,
            amount: format_grouped(m),
            category_id: r.get(5)?,
            category_name: r.get(6)?,
            comment: r.get(7)?,
            rule_id: r.get(8)?,
            recurrence: r.get(9)?,
        })
    })?;
    Ok(rows.collect::<std::result::Result<Vec<_>, _>>()?)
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

    /// add_line с нейтральными значениями депозитных полей (обычный счёт, без налогов).
    fn plain_line(conn: &Connection, owner_id: i64, region: &str, kind: &str, bank_id: Option<i64>, name: &str, currency: &str) -> Result<i64> {
        add_line(conn, owner_id, region, kind, bank_id, name, currency, false, 0, false, None, None, "monthly")
    }

    #[test]
    fn regions_come_from_lines() {
        let c = conn();
        let me = add_owner(&c, "Костя").unwrap();
        assert_eq!(list_regions(&c).unwrap().len(), 0); // пока нет строк — список пуст
        plain_line(&c, me, "KZ", "cash", None, "Нал", "KZT").unwrap();
        plain_line(&c, me, "RU", "cash", None, "Нал", "RUB").unwrap();
        let rs = list_regions(&c).unwrap();
        assert_eq!(rs.iter().map(|r| (r.code.as_str(), r.name.as_str())).collect::<Vec<_>>(),
            vec![("KZ", "Казахстан"), ("RU", "Россия")]);
    }

    #[test]
    fn owners_banks_lines_snapshots() {
        let c = conn();
        let me = add_owner(&c, "Костя").unwrap();
        let wife = add_owner(&c, "Жена").unwrap();
        assert!(add_owner(&c, "костя").is_err());
        let kaspi = add_bank(&c, "Kaspi").unwrap();
        assert!(add_bank(&c, "kaspi").is_err());

        let l1 = plain_line(&c, me, "KZ", "bank", Some(kaspi), "Gold", "KZT").unwrap();
        let l2 = plain_line(&c, me, "KZ", "bank", Some(kaspi), "Депозит", "KZT").unwrap(); // несколько строк в одном банке
        assert!(plain_line(&c, me, "KZ", "bank", Some(kaspi), "gold", "KZT").is_err()); // дубль без учёта регистра
        plain_line(&c, me, "RU", "bank", Some(kaspi), "Gold", "KZT").unwrap(); // другой регион — другая строка
        let cash = plain_line(&c, wife, "RU", "cash", None, "Кошелёк", "RUB").unwrap();
        assert!(plain_line(&c, 999, "KZ", "cash", None, "Z", "KZT").is_err()); // нет владельца
        assert!(plain_line(&c, me, "XX", "cash", None, "Z", "KZT").is_err()); // нет региона
        assert!(plain_line(&c, me, "KZ", "bank", None, "X", "KZT").is_err()); // банк обязателен
        assert!(plain_line(&c, me, "KZ", "bank", Some(999), "X", "KZT").is_err());
        assert!(plain_line(&c, me, "KZ", "cash", None, "Y", "GBP").is_err());
        assert!(delete_bank(&c, kaspi).is_err()); // банк используется
        assert!(delete_owner(&c, me).is_err()); // владелец используется

        let s1 = add_snapshot(&c, l1, "2026-10-31", 150_000_00).unwrap();
        assert!(add_snapshot(&c, l1, "2026-10-31", 1).is_err()); // дубль на дату
        add_snapshot(&c, l2, "2026-10-31", -50_00).unwrap(); // отрицательные разрешены
        add_snapshot(&c, cash, "2026-10-31", 100_00).unwrap();
        assert!(add_snapshot(&c, l1, "2026-13-01", 1).is_err());
        assert!(add_snapshot(&c, 9999, "2026-10-31", 1).is_err());

        update_snapshot(&c, s1, l1, "2026-10-30", 200_00).unwrap();
        let list = list_snapshots(&c).unwrap();
        assert_eq!(list.len(), 3);
        assert!(list.iter().any(|s| s.amount == "200.00" && s.date == "2026-10-30"));
        assert!(list.iter().any(|s| s.line_label.contains("Костя")));

        update_line(&c, l2, wife, "KZ", Some(kaspi), "Депозит 12 мес", false, 0, false, None, None, "monthly").unwrap();
        let lines = list_lines(&c).unwrap();
        assert!(lines.iter().any(|l| l.label == "Жена · Казахстан · Kaspi · Депозит 12 мес (KZT)"));

        // депозитные поля: создание и изменение
        let dep = add_line(&c, me, "KZ", "cash", None, "Деп", "KZT", true, 1450, true, Some("2026-11-01"), Some("2027-11-01"), "at_maturity").unwrap();
        let lines = list_lines(&c).unwrap();
        let d = lines.iter().find(|l| l.id == dep).unwrap();
        assert!(d.is_deposit && d.is_tax && d.interest_rate_bps == 1450);
        assert_eq!((d.deposit_start_date.as_deref(), d.deposit_end_date.as_deref(), d.deposit_payout_mode.as_deref()),
                   (Some("2026-11-01"), Some("2027-11-01"), Some("at_maturity")));
        update_line(&c, dep, me, "KZ", None, "Деп", true, 1500, false, Some("2026-11-01"), None, "monthly").unwrap();
        let d = list_lines(&c).unwrap().into_iter().find(|l| l.id == dep).unwrap();
        assert_eq!((d.interest_rate_bps, d.is_tax, d.deposit_end_date.as_deref(), d.deposit_payout_mode.as_deref()),
                   (1500, false, None, Some("monthly")));

        delete_line(&c, l2).unwrap();
        assert_eq!(list_snapshots(&c).unwrap().len(), 2); // позиции удалены каскадом
        rename_bank(&c, kaspi, "Kaspi Bank").unwrap();
        rename_owner(&c, wife, "Супруга").unwrap();
        for l in list_lines(&c).unwrap() {
            delete_line(&c, l.id).unwrap();
        }
        delete_bank(&c, kaspi).unwrap();
        delete_owner(&c, me).unwrap();
        delete_owner(&c, wife).unwrap();
    }

    #[test]
    fn current_balances_work() {
        let c = conn();
        let me = add_owner(&c, "Костя").unwrap();
        let wife = add_owner(&c, "Жена").unwrap();
        let bank = add_bank(&c, "Kaspi").unwrap();
        let a = plain_line(&c, me, "KZ", "bank", Some(bank), "Gold", "KZT").unwrap();
        let b = plain_line(&c, me, "KZ", "bank", Some(bank), "Депозит", "KZT").unwrap();
        let w = plain_line(&c, wife, "RU", "cash", None, "Кошелёк", "KZT").unwrap();
        let closed = plain_line(&c, me, "KZ", "cash", None, "Старый", "USD").unwrap();
        let usd = plain_line(&c, me, "KZ", "cash", None, "USD нал", "USD").unwrap();
        add_snapshot(&c, a, "2026-10-01", 100_000_00).unwrap();
        add_snapshot(&c, a, "2026-11-01", 150_000_00).unwrap();
        add_snapshot(&c, b, "2026-10-15", -20_000_00).unwrap();
        add_snapshot(&c, w, "2026-10-20", 5_000_00).unwrap();
        add_snapshot(&c, closed, "2026-09-01", 10_00).unwrap();
        add_snapshot(&c, closed, "2026-10-01", 0).unwrap(); // счёт закрыт нулём
        add_snapshot(&c, usd, "2026-11-01", 100_00).unwrap();

        // курсов ещё нет: KZT считается, USD — «н/д»
        let r = current_balances(&c, "2026-11-03", None, None, true, "currency").unwrap();
        assert_eq!(r.rows.len(), 4); // закрытый (0) скрыт
        let kzt = r.groups.iter().find(|g| g.label == "KZT").unwrap();
        assert_eq!(kzt.parts[0].amount_minor, 150_000_00 - 20_000_00 + 5_000_00);
        assert_eq!(kzt.kzt_minor, Some(13_500_000));
        let usd_g = r.groups.iter().find(|g| g.label == "USD").unwrap();
        assert_eq!(usd_g.kzt_minor, None);
        assert_eq!(r.missing_rates, vec!["USD".to_string()]);
        assert_eq!(r.grand_kzt_minor, None);

        // курс появился: 100.00 USD * 480.55 = 48 055.00 KZT
        rates::store(&c, "USD", "2026-11-03", "2026-11-03", 480_550_000, "nbrk", 0).unwrap();
        let r = current_balances(&c, "2026-11-03", None, None, true, "currency").unwrap();
        let usd_g = r.groups.iter().find(|g| g.label == "USD").unwrap();
        assert_eq!(usd_g.kzt_minor, Some(4_805_500));
        assert_eq!(r.grand_kzt_minor, Some(13_500_000 + 4_805_500));
        assert!(r.missing_rates.is_empty());
        assert_eq!(r.rates.len(), 1);
        assert_eq!((r.rates[0].rate.as_str(), r.rates[0].gap_days), ("480.5500", 0));

        // группировка по региону: суммы по валютам внутри группы + эквивалент в KZT
        let r = current_balances(&c, "2026-11-03", None, None, true, "region").unwrap();
        let labels: Vec<&str> = r.groups.iter().map(|g| g.label.as_str()).collect();
        assert_eq!(labels, vec!["Казахстан", "Россия"]);
        assert_eq!(r.groups[0].parts.len(), 2); // KZT и USD
        assert_eq!(r.groups[0].kzt_minor, Some(13_000_000 + 4_805_500));
        assert_eq!(r.groups[1].kzt_minor, Some(500_000));

        // регион и валюта
        let r = current_balances(&c, "2026-11-03", None, None, true, "region_currency").unwrap();
        let labels: Vec<&str> = r.groups.iter().map(|g| g.label.as_str()).collect();
        assert_eq!(labels, vec!["Казахстан · KZT", "Казахстан · USD", "Россия · KZT"]);

        // владелец
        let r = current_balances(&c, "2026-11-03", None, None, true, "owner").unwrap();
        let labels: Vec<&str> = r.groups.iter().map(|g| g.label.as_str()).collect();
        assert_eq!(labels, vec!["Жена", "Костя"]);

        // всего
        let r = current_balances(&c, "2026-11-03", None, None, true, "all").unwrap();
        assert_eq!(r.groups.len(), 1);
        assert_eq!(r.groups[0].kzt_minor, r.grand_kzt_minor);

        // курс из кэша на более позднюю дату (офлайн-запасной вариант)
        let r = current_balances(&c, "2026-11-10", None, None, true, "currency").unwrap();
        assert_eq!(r.rates[0].source, "cache_prev");
        assert_eq!(r.rates[0].gap_days, 7);

        // на 10 октября: у депозита, кошелька и USD ещё нет позиций
        let r2 = current_balances(&c, "2026-10-10", None, None, true, "currency").unwrap();
        assert_eq!(r2.rows.iter().filter(|x| x.amount_minor.is_none()).count(), 3);
        assert_eq!(r2.groups.len(), 1);
        assert_eq!(r2.groups[0].parts[0].amount_minor, 100_000_00);

        // фильтры
        assert_eq!(current_balances(&c, "2026-11-03", Some(wife), None, true, "all").unwrap().rows.len(), 1);
        assert_eq!(current_balances(&c, "2026-11-03", None, Some("RU"), true, "all").unwrap().rows.len(), 1);
        assert_eq!(current_balances(&c, "2026-11-03", None, Some("KZ"), true, "all").unwrap().rows.len(), 3);
        assert_eq!(current_balances(&c, "2026-11-03", None, None, false, "all").unwrap().rows.len(), 5);
        assert!(current_balances(&c, "2026-11-03", None, Some("XX"), true, "all").is_err());
        assert!(current_balances(&c, "2026-13-03", None, None, true, "all").is_err());
        assert!(current_balances(&c, "2026-11-03", None, None, true, "bogus").is_err());

        let first = &current_balances(&c, "2026-11-03", Some(me), None, true, "all").unwrap().rows[0];
        assert_eq!(first.amount.as_deref(), Some("150\u{a0}000.00")); // группировка тысяч
    }

    #[test]
    fn copy_balances_as_drafts() {
        let c = conn();
        let me = add_owner(&c, "Костя").unwrap();
        let bank = add_bank(&c, "Kaspi").unwrap();
        let a = plain_line(&c, me, "KZ", "bank", Some(bank), "Gold", "KZT").unwrap();
        let b = plain_line(&c, me, "KZ", "bank", Some(bank), "Депозит", "KZT").unwrap();
        let closed = plain_line(&c, me, "KZ", "cash", None, "Старый", "USD").unwrap();
        plain_line(&c, me, "KZ", "cash", None, "Новый", "EUR").unwrap(); // без истории
        add_snapshot(&c, a, "2026-10-01", 100_000_00).unwrap();
        add_snapshot(&c, a, "2026-10-20", 120_000_00).unwrap();
        add_snapshot(&c, b, "2026-10-01", 50_000_00).unwrap();
        add_snapshot(&c, closed, "2026-09-01", 0).unwrap();
        add_snapshot(&c, b, "2026-11-01", 55_000_00).unwrap(); // на целевую дату уже есть

        let r = copy_balances_to_date(&c, "2026-11-01").unwrap();
        assert_eq!((r.created, r.skipped_existing, r.skipped_closed, r.skipped_empty), (1, 1, 1, 1));

        // скопирована последняя известная позиция (от 20 октября) как черновик
        let list = list_snapshots(&c).unwrap();
        let d = list.iter().find(|s| s.date == "2026-11-01" && s.line_id == a).unwrap();
        assert!(d.is_draft);
        assert_eq!(d.amount_minor, 120_000_00);
        assert!(!list.iter().find(|s| s.date == "2026-11-01" && s.line_id == b).unwrap().is_draft);
        let draft_id = d.id;

        // повторное копирование ничего не создаёт
        assert_eq!(copy_balances_to_date(&c, "2026-11-01").unwrap().created, 0);

        // текущие остатки показывают черновик
        let bal = current_balances(&c, "2026-11-01", None, None, true, "all").unwrap();
        assert!(bal.rows.iter().any(|r| r.line_id == a && r.is_draft));

        // редактирование снимает флаг черновика
        update_snapshot(&c, draft_id, a, "2026-11-01", 125_000_00).unwrap();
        assert!(!list_snapshots(&c).unwrap().iter().find(|s| s.id == draft_id).unwrap().is_draft);
        assert!(confirm_snapshot(&c, draft_id).is_err()); // уже подтверждён

        // подтвердить все на дату
        let r2 = copy_balances_to_date(&c, "2026-12-01").unwrap();
        assert_eq!(r2.created, 2); // a (125 000) и b (55 000)
        assert_eq!(confirm_drafts(&c, "2026-12-01").unwrap(), 2);
        assert!(list_snapshots(&c).unwrap().iter().all(|s| !s.is_draft));

        // удалить все черновики на дату
        copy_balances_to_date(&c, "2027-01-01").unwrap();
        assert_eq!(discard_drafts(&c, "2027-01-01").unwrap(), 2);
        assert!(confirm_snapshot(&c, 99_999).is_err());
        assert!(copy_balances_to_date(&c, "2026-13-01").is_err());
    }

    #[test]
    fn categories_and_operations() {
        let c = conn();
        let food = add_category(&c, "Еда", "expense", false, false).unwrap();
        let sal = add_category(&c, "Зарплата", "income", false, false).unwrap();
        assert!(add_category(&c, "еда", "expense", false, false).is_err()); // дубль без учёта регистра
        add_category(&c, "Еда", "income", false, false).unwrap(); // другой тип — можно

        add_operation(&c, "2026-11-01", "expense", "KZT", 5_000_00, Some(food), Some("  обед ")).unwrap();
        let op2 = add_operation(&c, "2026-11-02", "income", "USD", 100_00, Some(sal), None).unwrap();
        assert!(add_operation(&c, "2026-11-02", "income", "KZT", 1, Some(food), None).is_err()); // тип не совпал
        assert!(add_operation(&c, "2026-11-02", "expense", "KZT", 0, None, None).is_err()); // сумма 0
        assert!(add_operation(&c, "2026-11-02", "expense", "KZT", 1, Some(9999), None).is_err()); // нет категории

        // удаление категории с операциями запрещено
        let err = delete_category(&c, food).unwrap_err().to_string();
        assert!(err.contains("привязана") || err.contains("привязано"), "{err}");
        // смена типа категории с операциями запрещена
        assert!(update_category(&c, food, "Еда", "income", false, false).is_err());
        update_category(&c, food, "Питание", "expense", true, false).unwrap();

        // фильтры
        assert_eq!(list_operations(&c, None, None, None, None).unwrap().len(), 2);
        assert_eq!(list_operations(&c, Some("2026-11-02"), None, None, None).unwrap().len(), 1);
        assert_eq!(list_operations(&c, None, None, Some("expense"), None).unwrap().len(), 1);
        assert_eq!(list_operations(&c, None, None, None, Some(sal)).unwrap().len(), 1);
        let first = list_operations(&c, None, None, Some("expense"), None).unwrap();
        assert_eq!(first[0].comment.as_deref(), Some("обед"));
        assert_eq!(first[0].category_name.as_deref(), Some("Питание"));

        delete_operation(&c, op2).unwrap();
        delete_category(&c, sal).unwrap(); // теперь можно

        // ни категории, ни комментария — проводке не место в журнале; пробелы не считаются
        assert!(add_operation(&c, "2026-11-03", "expense", "KZT", 100, None, None).is_err());
        assert!(add_operation(&c, "2026-11-03", "expense", "KZT", 100, None, Some("   ")).is_err());
        let trace_only = add_operation(&c, "2026-11-03", "expense", "KZT", 100, None, Some("мелочь")).unwrap();
        assert_eq!(list_operations(&c, Some("2026-11-03"), None, None, None).unwrap().len(), 1);
        delete_operation(&c, trace_only).unwrap();
    }

    #[test]
    fn rules_generate_only_past_and_catch_up() {
        let c = conn();
        let sal = add_category(&c, "Зарплата", "income", false, false).unwrap();

        // ежемесячно, 30 повторов, якорь 2025-01-31; «сегодня» — начало апреля 2025:
        // создаются только прошедшие даты (январь/февраль/март), апрель — ещё нет
        let (id, made) = create_rule(&c, "2025-01-31", "income", "KZT", 300_00, Some(sal), Some("зп"), "monthly", Some(30), None, None, None, "2025-04-05").unwrap();
        assert_eq!(made, 3);
        let ops = list_operations(&c, None, None, None, Some(sal)).unwrap();
        assert_eq!(ops.len(), 3);
        assert_eq!(ops[0].date, "2025-01-31"); // хронологический порядок
        assert_eq!(ops[1].date, "2025-02-28"); // clamp к концу месяца, якорь не съезжает
        assert_eq!(ops[2].date, "2025-03-31");
        assert!(ops.iter().all(|o| o.rule_id == Some(id) && o.recurrence.as_deref() == Some("monthly")));

        let rule = list_rules(&c).unwrap().into_iter().find(|r| r.id == id).unwrap();
        assert_eq!(rule.next_due.as_deref(), Some("2025-04-30")); // add_months(31.01, 3) = 30.04 (в апреле 30 дней)
        assert_eq!(rule.done_count, 3);

        // старт через месяц: досоздана одна прошедшая проводка
        let made = refresh_rules(&c, "2025-05-01").unwrap();
        assert_eq!(made, 1); // только 30.04
        let rule = list_rules(&c).unwrap().into_iter().find(|r| r.id == id).unwrap();
        assert_eq!(rule.done_count, 4);
        assert_eq!(rule.next_due.as_deref(), Some("2025-05-31"));

        // удалить расписание — проводки правила исчезают, чужие остаются
        add_operation(&c, "2025-03-01", "income", "KZT", 100, Some(sal), None).unwrap();
        remove_rule(&c, id).unwrap();
        let left = list_operations(&c, None, None, None, Some(sal)).unwrap();
        assert!(left.iter().all(|o| o.rule_id.is_none()));
        assert_eq!(left.len(), 1);
        assert!(remove_rule(&c, id).is_err());
    }

    #[test]
    fn rule_validation_and_lifecycle() {
        let c = conn();
        // бесконечное правило до даты окончания: недельное, якорь 2026-05-01, окончание 2026-06-05,
        // «сегодня» 2026-12-01 → все 6 дат созданы, правило завершено
        let (_id, made) = create_rule(&c, "2026-05-01", "expense", "KZT", 50_00, None, Some("абонемент"), "weekly", None, Some("2026-06-05"), None, None, "2026-12-01").unwrap();
        assert_eq!(made, 6);
        let rule = list_rules(&c).unwrap().remove(0);
        assert_eq!(rule.next_due, None);
        assert_eq!(refresh_rules(&c, "2027-01-01").unwrap(), 0);

        // валидация
        assert!(create_rule(&c, "2026-01-01", "income", "KZT", 1, None, None, "hourly", None, None, None, None, "2026-01-01").is_err());
        assert!(create_rule(&c, "2026-01-01", "income", "KZT", 1, None, None, "daily", Some(0), None, None, None, "2026-01-01").is_err());
        assert!(create_rule(&c, "2026-01-01", "income", "KZT", 1, None, None, "daily", Some(700), None, None, None, "2026-01-01").is_err());
        assert!(create_rule(&c, "2026-01-01", "income", "KZT", 1, None, None, "daily", None, Some("2025-12-31"), None, None, "2026-01-01").is_err());
        // будущая дата: правило создано, но проводок пока нет
        let (id2, made2) = create_rule(&c, "2027-01-15", "income", "KZT", 100, None, Some("аренда"), "monthly", None, None, None, None, "2026-01-01").unwrap();
        assert_eq!(made2, 0);
        assert_eq!(list_rules(&c).unwrap().into_iter().find(|r| r.id == id2).unwrap().next_due.as_deref(), Some("2027-01-15"));
    }

    #[test]
    fn edit_rule_revives_finished_schedule() {
        let c = conn();
        let sal = add_category(&c, "Зарплата", "income", false, false).unwrap();

        // было с лимитом 3, якорь 2026-01-10, «сегодня» июнь → январь/февраль/март созданы, завершено
        let (id, made) = create_rule(&c, "2026-01-10", "income", "KZT", 300_00, Some(sal), Some("зп"), "monthly", Some(3), None, None, None, "2026-06-01").unwrap();
        assert_eq!(made, 3);
        let rule = list_rules(&c).unwrap().into_iter().find(|r| r.id == id).unwrap();
        assert_eq!(rule.next_due, None);
        assert_eq!(rule.done_count, 3);

        // убрали лимит (сделали бессрочным), сумму не меняли → апрель и май догоняются по-старому
        let made = edit_rule(&c, id, "KZT", 300_00, Some(sal), Some("зп"), "monthly", None, None, None, None, "2026-06-01").unwrap();
        assert_eq!(made, 2, "должны догнаться апрель и май");
        let rule = list_rules(&c).unwrap().into_iter().find(|r| r.id == id).unwrap();
        assert_eq!(rule.done_count, 5);
        assert_eq!(rule.next_due.as_deref(), Some("2026-06-10"));

        // все 5 порождённых проводок по старой сумме (правка суммы их не меняет)
        let ops = list_operations(&c, None, None, None, Some(sal)).unwrap();
        assert_eq!(ops.len(), 5);
        assert!(ops.iter().filter(|o| o.rule_id == Some(id)).all(|o| o.amount_minor == 300_00));

        // меняем сумму → будущие проводки получат новую, прошлые останутся как есть
        assert_eq!(edit_rule(&c, id, "KZT", 350_00, Some(sal), Some("зп"), "monthly", None, None, None, None, "2026-06-01").unwrap(), 0);
        assert_eq!(refresh_rules(&c, "2026-07-15").unwrap(), 2); // 10.06 и 10.07
        let since_june = list_operations(&c, Some("2026-06-01"), None, None, Some(sal)).unwrap();
        assert_eq!(since_june.len(), 2);
        assert_eq!((since_june[0].date.as_str(), since_june[0].amount_minor), ("2026-06-10", 350_00));
        assert_eq!((since_june[1].date.as_str(), since_june[1].amount_minor), ("2026-07-10", 350_00));

        // валидация при правке
        assert!(edit_rule(&c, id, "KZT", 100, Some(sal), None, "monthly", Some(4), None, None, None, "2026-06-01").is_err()); // лимит < done_count
        assert!(edit_rule(&c, id, "KZT", 100, Some(sal), None, "hourly", None, None, None, None, "2026-06-01").is_err());
        assert!(edit_rule(&c, id, "KZT", 100, Some(sal), None, "monthly", None, Some("2025-01-01"), None, None, "2026-06-01").is_err()); // окончание раньше якоря
        assert!(edit_rule(&c, 999, "KZT", 100, Some(sal), None, "monthly", None, None, None, None, "2026-06-01").is_err()); // нет такого
    }

    #[test]
    fn currency_conversion_single_and_rule() {
        let c = conn();
        // система-курс: USD→KZT по курсу 480.55 на дату
        c.execute(
            "INSERT INTO exchange_rates(resolved_for_date, currency, source_date, rate_scaled, quant, source, needs_recheck) VALUES ('2026-02-01','USD','2026-02-01',480550000,1,'nbrk',0)",
            [],
        ).unwrap();
        let id = add_operation_converted(&c, "2026-02-01", "expense", "USD", 10_000, None, Some("usd"), Some("KZT"), None).unwrap();
        let ops = list_operations(&c, None, None, None, None).unwrap();
        let o = ops.iter().find(|x| x.id == id).unwrap();
        assert_eq!(o.currency, "KZT");
        // 100 USD * 480.55 = 48 055.00 = 4_805_500 минор
        assert_eq!(o.amount_minor, 4_805_500);

        // ручной курс EUR→USD = 1.1
        let id2 = add_operation_converted(&c, "2026-03-01", "income", "EUR", 50_000, None, Some("обмен"), Some("USD"), Some("1.1")).unwrap();
        let o2 = list_operations(&c, None, None, None, None).unwrap().into_iter().find(|x| x.id == id2).unwrap();
        assert_eq!(o2.currency, "USD");
        assert_eq!(o2.amount_minor, 55_000);

        // валюта без курса на дату — ошибка; при отсутствии точной даты — откат на ближайший прошлый
        assert!(add_operation_converted(&c, "2026-05-01", "expense", "EUR", 100, None, Some("нет курса"), Some("KZT"), None).is_err());
        assert!(add_operation_converted(&c, "2026-02-10", "expense", "USD", 10_000, None, Some("старый курс"), Some("KZT"), None).is_ok()); // возьмёт курс 01.02

        // правило с ручным курсом: каждая проводка конвертируется им же
        let (rid, made) = create_rule(&c, "2025-11-01", "expense", "EUR", 10_000, None, Some("евро-рассылка"), "monthly", Some(2), None, Some("KZT"), Some("500"), "2026-01-01").unwrap();
        assert_eq!(made, 2);
        let ops: Vec<_> = list_operations(&c, None, None, None, None).unwrap().into_iter().filter(|o| o.rule_id == Some(rid)).collect();
        assert_eq!(ops.len(), 2);
        assert!(ops.iter().all(|o| o.currency == "KZT" && o.amount_minor == 5_000_000)); // 100 EUR * 500 = 50 000.00
        assert_eq!(list_rules(&c).unwrap().into_iter().find(|r| r.id == rid).unwrap().rate.as_deref(), Some("500.0000"));
    }
}

#[derive(serde::Serialize)]
pub struct RateRow {
    pub resolved_for_date: String,
    pub currency: String,
    pub rate_scaled: i64,
    pub source_date: String,
    pub source: String,
}

pub fn list_exchange_rates(conn: &Connection) -> Result<Vec<RateRow>> {
    let mut stmt = conn.prepare(
        "SELECT resolved_for_date, currency, rate_scaled, source_date, source 
         FROM exchange_rates 
         ORDER BY resolved_for_date DESC, currency ASC"
    )?;
    
    let rows = stmt.query_map([], |r| {
        Ok(RateRow {
            resolved_for_date: r.get(0)?,
            currency: r.get(1)?,
            rate_scaled: r.get(2)?,
            source_date: r.get(3)?,
            source: r.get(4)?,
        })
    })?;

    let mut out = Vec::new();
    for row in rows {
        out.push(row?);
    }
    Ok(out)
}
