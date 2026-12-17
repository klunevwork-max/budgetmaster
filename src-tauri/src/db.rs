use anyhow::{bail, Result};
use rusqlite::{params, Connection};
use std::path::Path;

use crate::kdf::key_pragma;

pub const LATEST_VERSION: i64 = 14;

pub fn open_with_key(path: &Path, key: &[u8; 32], salt: &[u8; 16]) -> Result<Connection> {
    let conn = Connection::open(path)?;
    conn.execute_batch(&key_pragma(key, salt))?;
    conn.query_row("SELECT count(*) FROM sqlite_master", [], |r| r.get::<_, i64>(0))?;
    conn.execute_batch("PRAGMA foreign_keys = ON;")?;
    Ok(conn)
}

pub fn migrate(conn: &Connection) -> Result<()> {
    let _ = conn.execute("ALTER TABLE balance_lines ADD COLUMN is_tax INTEGER NOT NULL DEFAULT 0", []);
    let v: i64 = conn.query_row("PRAGMA user_version", [], |r| r.get(0))?;
    if v > LATEST_VERSION {
        bail!("База создана более новой версией приложения");
    }
    if v < 1 {
        let sql = format!("BEGIN;\n{SCHEMA_V1}\nPRAGMA user_version = 1;\nCOMMIT;");
        if let Err(e) = conn.execute_batch(&sql) { let _ = conn.execute_batch("ROLLBACK;"); return Err(e.into()); }
    }
    if v < 2 {
        let sql = format!("BEGIN;\n{SCHEMA_V2}\nPRAGMA user_version = 2;\nCOMMIT;");
        if let Err(e) = conn.execute_batch(&sql) { let _ = conn.execute_batch("ROLLBACK;"); return Err(e.into()); }
    }
    if v < 3 {
        let sql = format!("BEGIN;\n{SCHEMA_V3}\nPRAGMA user_version = 3;\nCOMMIT;");
        if let Err(e) = conn.execute_batch(&sql) { let _ = conn.execute_batch("ROLLBACK;"); return Err(e.into()); }
    }
    if v < 4 {
        let sql = format!("BEGIN;\n{SCHEMA_V4}\nPRAGMA user_version = 4;\nCOMMIT;");
        if let Err(e) = conn.execute_batch(&sql) { let _ = conn.execute_batch("ROLLBACK;"); return Err(e.into()); }
    }
    if v < 5 {
        let sql = format!("BEGIN;\n{SCHEMA_V5}\nPRAGMA user_version = 5;\nCOMMIT;");
        if let Err(e) = conn.execute_batch(&sql) { let _ = conn.execute_batch("ROLLBACK;"); return Err(e.into()); }
    }
    if v < 6 {
        let sql = format!("BEGIN;\n{SCHEMA_V6}\nPRAGMA user_version = 6;\nCOMMIT;");
        if let Err(e) = conn.execute_batch(&sql) { let _ = conn.execute_batch("ROLLBACK;"); return Err(e.into()); }
    }
    // Ремонт повреждённого/чужого состояния таблицы loans возможен и на уже мигрированной базе
    let renamed = v7_surgery(conn)?;
    if v < 7 || renamed {
        let sql = format!("BEGIN;\n{SCHEMA_V7}\nPRAGMA user_version = 7;\nCOMMIT;");
        if let Err(e) = conn.execute_batch(&sql) { let _ = conn.execute_batch("ROLLBACK;"); return Err(e.into()); }
    }
    if v < 8 {
        let sql = format!("BEGIN;\n{SCHEMA_V8}\nPRAGMA user_version = 8;\nCOMMIT;");
        if let Err(e) = conn.execute_batch(&sql) { let _ = conn.execute_batch("ROLLBACK;"); return Err(e.into()); }
    }
    if v < 9 {
        // ADD COLUMN без IF NOT EXISTS: повтор после прерванной миграции даёт duplicate column — игнорируем
        for ddl in [
            "ALTER TABLE operations ADD COLUMN recurrence TEXT",
            "ALTER TABLE operations ADD COLUMN recurrence_count INTEGER",
            "ALTER TABLE operations ADD COLUMN recurrence_end TEXT",
            "ALTER TABLE operations ADD COLUMN series_id INTEGER",
        ] {
            let _ = conn.execute(ddl, []);
        }
        let sql = format!(
            "BEGIN;\nCREATE INDEX IF NOT EXISTS idx_op_series ON operations(series_id);\nPRAGMA user_version = {LATEST_VERSION};\nCOMMIT;"
        );
        if let Err(e) = conn.execute_batch(&sql) { let _ = conn.execute_batch("ROLLBACK;"); return Err(e.into()); }
    }
    if v < 10 {
        // Расписания: регулярные операции порождают проводки только за прошедшие даты
        // и дозаполняются при старте. operations.rule_id — к какому правилу принадлежит проводка.
        for ddl in [
            "DROP TABLE IF EXISTS op_rules", // v10 ещё не релизована: пересоздаём с nullable next_due
            "CREATE TABLE IF NOT EXISTS op_rules (
                id               INTEGER PRIMARY KEY AUTOINCREMENT,
                date             TEXT NOT NULL CHECK (date GLOB '[0-9][0-9][0-9][0-9]-[0-9][0-9]-[0-9][0-9]'),
                type             TEXT NOT NULL CHECK (type IN ('income','expense')),
                currency         TEXT NOT NULL CHECK (currency IN ('KZT','USD','EUR','RUB')),
                to_currency      TEXT CHECK (to_currency IS NULL OR to_currency IN ('KZT','USD','EUR','RUB')),
                rate_scaled      INTEGER CHECK (rate_scaled IS NULL OR rate_scaled > 0),
                amount_minor     INTEGER NOT NULL CHECK (amount_minor > 0),
                category_id      INTEGER REFERENCES categories(id) ON DELETE SET NULL,
                comment          TEXT,
                recurrence       TEXT NOT NULL CHECK (recurrence IN ('daily','weekly','monthly','yearly')),
                recurrence_count INTEGER CHECK (recurrence_count IS NULL OR recurrence_count BETWEEN 1 AND 600),
                recurrence_end   TEXT CHECK (recurrence_end IS NULL OR recurrence_end GLOB '[0-9][0-9][0-9][0-9]-[0-9][0-9]-[0-9][0-9]'),
                next_due         TEXT,
                done_count       INTEGER NOT NULL DEFAULT 0,
                created_at       TEXT NOT NULL DEFAULT (datetime('now'))
            )",
            "ALTER TABLE operations ADD COLUMN rule_id INTEGER",
            "CREATE INDEX IF NOT EXISTS idx_op_rule ON operations(rule_id)",
            "CREATE INDEX IF NOT EXISTS idx_rule_due ON op_rules(next_due)",
        ] {
            let _ = conn.execute(ddl, []); // повтор после прерванной миграции — уже создано, игнорируем
        }
        let sql = format!("BEGIN;\nPRAGMA user_version = {LATEST_VERSION};\nCOMMIT;");
        if let Err(e) = conn.execute_batch(&sql) { let _ = conn.execute_batch("ROLLBACK;"); return Err(e.into()); }
    }
    if v < 11 {
        // Категории-налоги: помечаются, чтобы в отчёте можно было «исключить налоги».
        // В v12 признак убрали в пользу имени категории — колонка остаётся только в старых БД.
        let _ = conn.execute("ALTER TABLE categories ADD COLUMN is_tax INTEGER NOT NULL DEFAULT 0", []);
        let sql = format!("BEGIN;\nPRAGMA user_version = {LATEST_VERSION};\nCOMMIT;");
        if let Err(e) = conn.execute_batch(&sql) { let _ = conn.execute_batch("ROLLBACK;"); return Err(e.into()); }
    }
    if v < 12 {
        // У категорий нет служебных признаков: «налог» определяется по имени категории
        // (Налог / Налоги / Налоговый…), а «проценты» нигде не использовались.
        let cols = columns_of(conn, "categories")?;
        for col in ["is_interest", "is_tax"] {
            if cols.iter().any(|c| c == col) {
                let _ = conn.execute(&format!("ALTER TABLE categories DROP COLUMN {col}"), []);
            }
        }
        let sql = format!("BEGIN;\nPRAGMA user_version = {LATEST_VERSION};\nCOMMIT;");
        if let Err(e) = conn.execute_batch(&sql) { let _ = conn.execute_batch("ROLLBACK;"); return Err(e.into()); }
    }
    if v < 13 {
        // Вклады: начисление «в конце срока» (accrual_months = 0) и флаг выплаты
        // процентов 1-го числа каждого месяца. CHECK старой колонки не допускает 0,
        // поэтому пересоздаём таблицу с новой формой (данные сохраняются;
        // пополнения — во временную таблицу, т.к. DROP идёт с каскадом).
        let cols = columns_of(conn, "deposits")?;
        if !cols.is_empty() {
            if !cols.iter().any(|c| c == "payout_first") {
                let _ = conn.execute("ALTER TABLE deposits ADD COLUMN payout_first INTEGER NOT NULL DEFAULT 0 CHECK (payout_first IN (0,1))", []);
            }
            let rebuilt = r#"
CREATE TABLE deposits_v13 (
    id              INTEGER PRIMARY KEY AUTOINCREMENT,
    name            TEXT NOT NULL,
    currency        TEXT NOT NULL CHECK (currency IN ('KZT','USD','EUR','RUB')),
    principal_minor INTEGER NOT NULL CHECK (principal_minor > 0),
    rate_bp         INTEGER NOT NULL CHECK (rate_bp >= 0 AND rate_bp <= 100000),
    start_date      TEXT NOT NULL CHECK (start_date GLOB '[0-9][0-9][0-9][0-9]-[0-9][0-9]-[0-9][0-9]'),
    term_months     INTEGER NOT NULL CHECK (term_months BETWEEN 1 AND 600),
    accrual_months  INTEGER NOT NULL CHECK (accrual_months IN (0,1,3,6,12)),
    capitalize      INTEGER NOT NULL DEFAULT 1 CHECK (capitalize IN (0,1)),
    payout_first    INTEGER NOT NULL DEFAULT 0 CHECK (payout_first IN (0,1)),
    created_at      TEXT NOT NULL DEFAULT (datetime('now'))
);
INSERT INTO deposits_v13(id, name, currency, principal_minor, rate_bp, start_date, term_months, accrual_months, capitalize, payout_first, created_at)
    SELECT id, name, currency, principal_minor, rate_bp, start_date, term_months, accrual_months, capitalize, COALESCE(payout_first, 0), created_at FROM deposits;
-- архив пополнений без внешних ключей: DROP TABLE deposits иначе снёс бы детей по каскаду
CREATE TABLE deposit_topups_bak (
    id           INTEGER PRIMARY KEY AUTOINCREMENT,
    deposit_id   INTEGER NOT NULL,
    date         TEXT NOT NULL,
    amount_minor INTEGER NOT NULL,
    created_at   TEXT
);
INSERT INTO deposit_topups_bak(id, deposit_id, date, amount_minor, created_at)
    SELECT id, deposit_id, date, amount_minor, created_at FROM deposit_topups;
DROP TABLE deposit_topups;
DROP TABLE deposits;
ALTER TABLE deposits_v13 RENAME TO deposits;
CREATE TABLE deposit_topups (
    id           INTEGER PRIMARY KEY AUTOINCREMENT,
    deposit_id   INTEGER NOT NULL REFERENCES deposits(id) ON DELETE CASCADE,
    date         TEXT NOT NULL CHECK (date GLOB '[0-9][0-9][0-9][0-9]-[0-9][0-9]-[0-9][0-9]'),
    amount_minor INTEGER NOT NULL CHECK (amount_minor > 0),
    created_at   TEXT NOT NULL DEFAULT (datetime('now'))
);
INSERT INTO deposit_topups(id, deposit_id, date, amount_minor, created_at)
    SELECT id, deposit_id, date, amount_minor, created_at FROM deposit_topups_bak;
DROP TABLE deposit_topups_bak;
CREATE INDEX IF NOT EXISTS idx_topup_deposit ON deposit_topups(deposit_id);
"#;
            // порядок в SQL важен: детей отцепляем до DROP TABLE deposits, иначе каскад
            // снёс бы пополнения; всё в одной транзакции — при сбое не остаётся полуживой схемы
            let rebuilt = format!("BEGIN;\n{rebuilt}\nCOMMIT;");
            conn.execute_batch(&rebuilt)?;
        }
        let sql = format!("BEGIN;\nPRAGMA user_version = {LATEST_VERSION};\nCOMMIT;");
        if let Err(e) = conn.execute_batch(&sql) { let _ = conn.execute_batch("ROLLBACK;"); return Err(e.into()); }
    }
    if v < 14 {
        // Вклады: принадлежность (владелец, страна, банк) и дата досрочного закрытия;
        // движения по вкладу теперь могут быть отрицательными (частичное снятие),
        // поэтому CHECK на amount_minor > 0 меняем на <> 0. Таблицы пересоздаём.
        let cols = columns_of(conn, "deposits")?;
        if !cols.is_empty() {
            let rebuilt = r#"
CREATE TABLE deposits_v14 (
    id              INTEGER PRIMARY KEY AUTOINCREMENT,
    name            TEXT NOT NULL,
    currency        TEXT NOT NULL CHECK (currency IN ('KZT','USD','EUR','RUB')),
    principal_minor INTEGER NOT NULL CHECK (principal_minor > 0),
    rate_bp         INTEGER NOT NULL CHECK (rate_bp >= 0 AND rate_bp <= 100000),
    start_date      TEXT NOT NULL CHECK (start_date GLOB '[0-9][0-9][0-9][0-9]-[0-9][0-9]-[0-9][0-9]'),
    term_months     INTEGER NOT NULL CHECK (term_months BETWEEN 1 AND 600),
    accrual_months  INTEGER NOT NULL CHECK (accrual_months IN (0,1,3,6,12)),
    capitalize      INTEGER NOT NULL DEFAULT 1 CHECK (capitalize IN (0,1)),
    payout_first    INTEGER NOT NULL DEFAULT 0 CHECK (payout_first IN (0,1)),
    owner_id        INTEGER REFERENCES owners(id) ON DELETE SET NULL,
    bank_id         INTEGER REFERENCES banks(id) ON DELETE SET NULL,
    region          TEXT NOT NULL DEFAULT 'KZ' CHECK (region IN ('RU','KZ')),
    closed_on       TEXT CHECK (closed_on IS NULL OR closed_on GLOB '[0-9][0-9][0-9][0-9]-[0-9][0-9]-[0-9][0-9]'),
    created_at      TEXT NOT NULL DEFAULT (datetime('now'))
);
INSERT INTO deposits_v14(id, name, currency, principal_minor, rate_bp, start_date, term_months, accrual_months, capitalize, payout_first, region, created_at)
    SELECT id, name, currency, principal_minor, rate_bp, start_date, term_months, accrual_months, capitalize, payout_first, 'KZ', created_at FROM deposits;
-- архив движений без внешних ключей и до DROP TABLE deposits: иначе каскад снёс бы их
CREATE TABLE deposit_topups_v14 (
    id           INTEGER PRIMARY KEY AUTOINCREMENT,
    deposit_id   INTEGER NOT NULL,
    date         TEXT NOT NULL,
    amount_minor INTEGER NOT NULL,
    created_at   TEXT
);
INSERT INTO deposit_topups_v14(id, deposit_id, date, amount_minor, created_at)
    SELECT id, deposit_id, date, amount_minor, created_at FROM deposit_topups;
DROP TABLE deposit_topups;
DROP TABLE deposits;
ALTER TABLE deposits_v14 RENAME TO deposits;
CREATE TABLE deposit_topups (
    id           INTEGER PRIMARY KEY AUTOINCREMENT,
    deposit_id   INTEGER NOT NULL REFERENCES deposits(id) ON DELETE CASCADE,
    date         TEXT NOT NULL CHECK (date GLOB '[0-9][0-9][0-9][0-9]-[0-9][0-9]-[0-9][0-9]'),
    amount_minor INTEGER NOT NULL CHECK (amount_minor <> 0),
    created_at   TEXT NOT NULL DEFAULT (datetime('now'))
);
INSERT INTO deposit_topups(id, deposit_id, date, amount_minor, created_at)
    SELECT id, deposit_id, date, amount_minor, created_at FROM deposit_topups_v14;
DROP TABLE deposit_topups_v14;
CREATE INDEX IF NOT EXISTS idx_topup_deposit ON deposit_topups(deposit_id);
"#;
            // порядок в SQL важен: детей отцепляем до DROP TABLE deposits, иначе каскад
            // снёс бы движения; всё в одной транзакции — при сбое не остаётся полуживой схемы
            let rebuilt = format!("BEGIN;\n{rebuilt}\nCOMMIT;");
            conn.execute_batch(&rebuilt)?;
        }
        let sql = format!("BEGIN;\nPRAGMA user_version = {LATEST_VERSION};\nCOMMIT;");
        if let Err(e) = conn.execute_batch(&sql) { let _ = conn.execute_batch("ROLLBACK;"); return Err(e.into()); }
    }
    Ok(())
}

fn columns_of(conn: &Connection, table: &str) -> Result<Vec<String>> {
    let mut st = conn.prepare("SELECT name FROM pragma_table_info(?1)")?;
    Ok(st.query_map(params![table], |r| r.get::<_, String>(0))?.collect::<std::result::Result<Vec<_>, _>>()?)
}

/// Если в базе уже есть таблица loans старой/экспериментальной формы (без principal_minor),
/// переносим её вместе с loan_payments в *_pre_v7 (данные сохраняются) и создаём чистые таблицы.
/// Возвращает true, если что-то перенесли (нужно пересоздать таблицы).
fn v7_surgery(conn: &Connection) -> Result<bool> {
    let loans = columns_of(conn, "loans")?;
    if loans.is_empty() || loans.iter().any(|c| c == "principal_minor") {
        return Ok(false);
    }
    conn.execute_batch("DROP TABLE IF EXISTS loan_payments_pre_v7; DROP TABLE IF EXISTS loans_pre_v7;")?;
    if !columns_of(conn, "loan_payments")?.is_empty() {
        conn.execute_batch("ALTER TABLE loan_payments RENAME TO loan_payments_pre_v7;")?;
    }
    conn.execute_batch("ALTER TABLE loans RENAME TO loans_pre_v7;")?;
    Ok(true)
}

const SCHEMA_V1: &str = r#"
CREATE TABLE balance_snapshots (
    id           INTEGER PRIMARY KEY AUTOINCREMENT,
    date         TEXT NOT NULL CHECK (date GLOB '[0-9][0-9][0-9][0-9]-[0-9][0-9]-[0-9][0-9]'),
    currency     TEXT NOT NULL CHECK (currency IN ('KZT','USD','EUR','RUB')),
    amount_minor INTEGER NOT NULL,
    created_at   TEXT NOT NULL DEFAULT (datetime('now'))
);
CREATE UNIQUE INDEX uq_snapshot_date_currency ON balance_snapshots(date, currency);
CREATE INDEX idx_snapshot_date ON balance_snapshots(date);

CREATE TABLE categories (
    id          INTEGER PRIMARY KEY AUTOINCREMENT,
    name        TEXT NOT NULL,
    type        TEXT NOT NULL CHECK (type IN ('income','expense')),
    is_interest INTEGER NOT NULL DEFAULT 0 CHECK (is_interest IN (0,1))
);

CREATE TABLE operations (
    id           INTEGER PRIMARY KEY AUTOINCREMENT,
    date         TEXT NOT NULL CHECK (date GLOB '[0-9][0-9][0-9][0-9]-[0-9][0-9]-[0-9][0-9]'),
    type         TEXT NOT NULL CHECK (type IN ('income','expense')),
    currency     TEXT NOT NULL CHECK (currency IN ('KZT','USD','EUR','RUB')),
    amount_minor INTEGER NOT NULL CHECK (amount_minor > 0),
    category_id  INTEGER REFERENCES categories(id) ON DELETE RESTRICT,
    comment      TEXT,
    created_at   TEXT NOT NULL DEFAULT (datetime('now'))
);
CREATE INDEX idx_op_date ON operations(date);

CREATE TABLE exchange_rates (
    resolved_for_date TEXT NOT NULL,
    currency          TEXT NOT NULL CHECK (currency IN ('KZT','USD','EUR','RUB')),
    source_date       TEXT NOT NULL,
    rate_scaled       INTEGER NOT NULL CHECK (rate_scaled > 0),
    quant             INTEGER NOT NULL DEFAULT 1 CHECK (quant > 0),
    source            TEXT NOT NULL CHECK (source IN ('nbrk','nbrk_prev')),
    needs_recheck     INTEGER NOT NULL DEFAULT 0 CHECK (needs_recheck IN (0,1)),
    PRIMARY KEY (resolved_for_date, currency)
);

CREATE TABLE debts (
    id              INTEGER PRIMARY KEY AUTOINCREMENT,
    kind            TEXT NOT NULL CHECK (kind IN ('deposit','loan')),
    name            TEXT NOT NULL,
    currency        TEXT NOT NULL CHECK (currency IN ('KZT','USD','EUR','RUB')),
    principal_minor INTEGER NOT NULL CHECK (principal_minor > 0),
    rate_bp         INTEGER NOT NULL CHECK (rate_bp >= 0 AND rate_bp <= 100000),
    start_date      TEXT NOT NULL CHECK (start_date GLOB '[0-9][0-9][0-9][0-9]-[0-9][0-9]-[0-9][0-9]'),
    end_date        TEXT CHECK (end_date IS NULL OR end_date GLOB '[0-9][0-9][0-9][0-9]-[0-9][0-9]-[0-9][0-9]'),
    interest_type   TEXT NOT NULL CHECK (interest_type IN ('simple','compound_monthly','compound_daily','annuity')),
    accrual_mode    TEXT NOT NULL CHECK (accrual_mode IN ('monthly','at_maturity')),
    comment         TEXT,
    created_at      TEXT NOT NULL DEFAULT (datetime('now'))
);
"#;

const SCHEMA_V2: &str = r#"
CREATE TABLE banks (
    id   INTEGER PRIMARY KEY AUTOINCREMENT,
    name TEXT NOT NULL
);

CREATE TABLE balance_lines (
    id       INTEGER PRIMARY KEY AUTOINCREMENT,
    owner    TEXT NOT NULL DEFAULT '',
    kind     TEXT NOT NULL CHECK (kind IN ('bank','cash')),
    bank_id  INTEGER REFERENCES banks(id) ON DELETE RESTRICT,
    name     TEXT NOT NULL,
    currency TEXT NOT NULL CHECK (currency IN ('KZT','USD','EUR','RUB')),
    CHECK ((kind = 'bank' AND bank_id IS NOT NULL) OR (kind = 'cash' AND bank_id IS NULL))
);

CREATE TABLE balance_snapshots_v2 (
    id           INTEGER PRIMARY KEY AUTOINCREMENT,
    line_id      INTEGER NOT NULL REFERENCES balance_lines(id) ON DELETE CASCADE,
    date         TEXT NOT NULL CHECK (date GLOB '[0-9][0-9][0-9][0-9]-[0-9][0-9]-[0-9][0-9]'),
    amount_minor INTEGER NOT NULL,
    created_at   TEXT NOT NULL DEFAULT (datetime('now'))
);

INSERT INTO banks(name) SELECT 'Не указан' WHERE EXISTS (SELECT 1 FROM balance_snapshots);
INSERT INTO balance_lines(owner, kind, bank_id, name, currency)
SELECT DISTINCT '', 'bank', (SELECT id FROM banks WHERE name = 'Не указан'), 'Основной ' || currency, currency
FROM balance_snapshots;

INSERT INTO balance_snapshots_v2(line_id, date, amount_minor, created_at)
SELECT l.id, s.date, s.amount_minor, s.created_at
FROM balance_snapshots s JOIN balance_lines l ON l.currency = s.currency;

DROP TABLE balance_snapshots;
ALTER TABLE balance_snapshots_v2 RENAME TO balance_snapshots;
CREATE UNIQUE INDEX uq_snapshot_line_date ON balance_snapshots(line_id, date);
CREATE INDEX idx_snapshot_date ON balance_snapshots(date);
"#;

const SCHEMA_V3: &str = r#"
CREATE TABLE owners (
    id   INTEGER PRIMARY KEY AUTOINCREMENT,
    name TEXT NOT NULL
);
INSERT INTO owners(name) SELECT DISTINCT owner FROM balance_lines WHERE owner <> '';
ALTER TABLE balance_lines ADD COLUMN owner_id INTEGER REFERENCES owners(id) ON DELETE RESTRICT;
ALTER TABLE balance_lines ADD COLUMN region TEXT NOT NULL DEFAULT 'KZ' CHECK (region IN ('RU','KZ'));
UPDATE balance_lines SET owner_id = (SELECT id FROM owners WHERE owners.name = balance_lines.owner);
ALTER TABLE balance_lines DROP COLUMN owner;
"#;

const SCHEMA_V4: &str = r#"
ALTER TABLE balance_snapshots ADD COLUMN is_draft INTEGER NOT NULL DEFAULT 0 CHECK (is_draft IN (0,1));
"#;

const SCHEMA_V5: &str = r#"
ALTER TABLE balance_lines ADD COLUMN is_deposit INTEGER NOT NULL DEFAULT 0 CHECK (is_deposit IN (0,1));
ALTER TABLE balance_lines ADD COLUMN is_tax INTEGER NOT NULL DEFAULT 0 CHECK (is_tax IN (0,1));
ALTER TABLE balance_lines ADD COLUMN interest_rate_bps INTEGER NOT NULL DEFAULT 0;
"#;

const SCHEMA_V6: &str = r#"
ALTER TABLE balance_lines ADD COLUMN deposit_start_date TEXT;
ALTER TABLE balance_lines ADD COLUMN deposit_end_date TEXT;
ALTER TABLE balance_lines ADD COLUMN deposit_payout_mode TEXT DEFAULT 'monthly' CHECK (deposit_payout_mode IN ('monthly','at_maturity'));
"#;

/// IF NOT EXISTS — чтобы миграция сходилась и в случае, если таблицы уже созданы
/// прерванным прошлым запуском (создание прошло, user_version не записан).
const SCHEMA_V7: &str = r#"
CREATE TABLE IF NOT EXISTS loans (
    id              INTEGER PRIMARY KEY AUTOINCREMENT,
    name            TEXT NOT NULL,
    currency        TEXT NOT NULL CHECK (currency IN ('KZT','USD','EUR','RUB')),
    principal_minor INTEGER NOT NULL CHECK (principal_minor > 0),
    rate_bp         INTEGER NOT NULL CHECK (rate_bp >= 0 AND rate_bp <= 100000),
    start_date      TEXT NOT NULL CHECK (start_date GLOB '[0-9][0-9][0-9][0-9]-[0-9][0-9]-[0-9][0-9]'),
    term_months     INTEGER NOT NULL CHECK (term_months BETWEEN 1 AND 600),
    kind            TEXT NOT NULL CHECK (kind IN ('annuity','differentiated')),
    created_at      TEXT NOT NULL DEFAULT (datetime('now'))
);

CREATE TABLE IF NOT EXISTS loan_payments (
    id             INTEGER PRIMARY KEY AUTOINCREMENT,
    loan_id        INTEGER NOT NULL REFERENCES loans(id) ON DELETE CASCADE,
    date           TEXT NOT NULL CHECK (date GLOB '[0-9][0-9][0-9][0-9]-[0-9][0-9]-[0-9][0-9]'),
    amount_minor   INTEGER NOT NULL CHECK (amount_minor > 0),
    mode           TEXT NOT NULL CHECK (mode IN ('payment','term')),
    created_at     TEXT NOT NULL DEFAULT (datetime('now'))
);
CREATE INDEX IF NOT EXISTS idx_payment_loan ON loan_payments(loan_id);
"#;

/// Вклады: тело, пополнения, период начисления, капитализация или выплата процентов.
const SCHEMA_V8: &str = r#"
CREATE TABLE IF NOT EXISTS deposits (
    id              INTEGER PRIMARY KEY AUTOINCREMENT,
    name            TEXT NOT NULL,
    currency        TEXT NOT NULL CHECK (currency IN ('KZT','USD','EUR','RUB')),
    principal_minor INTEGER NOT NULL CHECK (principal_minor > 0),
    rate_bp         INTEGER NOT NULL CHECK (rate_bp >= 0 AND rate_bp <= 100000),
    start_date      TEXT NOT NULL CHECK (start_date GLOB '[0-9][0-9][0-9][0-9]-[0-9][0-9]-[0-9][0-9]'),
    term_months     INTEGER NOT NULL CHECK (term_months BETWEEN 1 AND 600),
    accrual_months  INTEGER NOT NULL CHECK (accrual_months IN (1,3,6,12)), -- v13 расширяет до (0,1,3,6,12)
    capitalize      INTEGER NOT NULL DEFAULT 1 CHECK (capitalize IN (0,1)),
    created_at      TEXT NOT NULL DEFAULT (datetime('now'))
);

CREATE TABLE IF NOT EXISTS deposit_topups (
    id           INTEGER PRIMARY KEY AUTOINCREMENT,
    deposit_id   INTEGER NOT NULL REFERENCES deposits(id) ON DELETE CASCADE,
    date         TEXT NOT NULL CHECK (date GLOB '[0-9][0-9][0-9][0-9]-[0-9][0-9]-[0-9][0-9]'),
    amount_minor INTEGER NOT NULL CHECK (amount_minor > 0),
    created_at   TEXT NOT NULL DEFAULT (datetime('now'))
);
CREATE INDEX IF NOT EXISTS idx_topup_deposit ON deposit_topups(deposit_id);
"#;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn migrate_to_v7_and_idempotent() {
        let c = Connection::open_in_memory().unwrap();
        migrate(&c).unwrap();
        let v: i64 = c.query_row("PRAGMA user_version", [], |r| r.get(0)).unwrap();
        assert_eq!(v, LATEST_VERSION);
        migrate(&c).unwrap(); // повторный вызов ничего не делает
    }

    #[test]
    fn migrate_v7_converges_when_tables_preexist() {
        // Симуляция прерванной миграции: таблицы v7 уже есть, но user_version остался на 6
        let c = Connection::open_in_memory().unwrap();
        migrate(&c).unwrap();
        c.execute_batch("PRAGMA user_version = 6;").unwrap();
        migrate(&c).unwrap(); // должно пройти без «table loans already exists»
        let v: i64 = c.query_row("PRAGMA user_version", [], |r| r.get(0)).unwrap();
        assert_eq!(v, LATEST_VERSION);
        let n: i64 = c.query_row("SELECT count(*) FROM sqlite_master WHERE name IN ('loans','loan_payments','idx_payment_loan')", [], |r| r.get(0)).unwrap();
        assert_eq!(n, 3);
    }

    #[test]
    fn migrate_v8_creates_deposit_tables() {
        let c = Connection::open_in_memory().unwrap();
        migrate(&c).unwrap(); // свежая база проходит все версии, в т.ч. v8
        let n: i64 = c.query_row("SELECT count(*) FROM sqlite_master WHERE name IN ('deposits','deposit_topups','idx_topup_deposit')", [], |r| r.get(0)).unwrap();
        assert_eq!(n, 3);
        migrate(&c).unwrap(); // идемпотентно
        let v: i64 = c.query_row("PRAGMA user_version", [], |r| r.get(0)).unwrap();
        assert_eq!(v, LATEST_VERSION);
    }

    #[test]
    fn migrate_v9_adds_recurrence_columns() {
        let c = Connection::open_in_memory().unwrap();
        migrate(&c).unwrap(); // v1..v9
        // откатим флаг версии на 8: блоки v9 должны заново добавиться поверх существующих колонок без ошибок
        c.execute_batch("PRAGMA user_version = 8;").unwrap();
        migrate(&c).unwrap();
        let cols = columns_of(&c, "operations").unwrap();
        for want in ["recurrence", "recurrence_count", "recurrence_end", "series_id"] {
            assert!(cols.iter().any(|x| x == want), "{want}: {cols:?}");
        }
        migrate(&c).unwrap();
        let v: i64 = c.query_row("PRAGMA user_version", [], |r| r.get(0)).unwrap();
        assert_eq!(v, LATEST_VERSION);
    }

    #[test]
    fn migrate_v7_survives_foreign_loans_table() {
        // Старая «loans» из эксперимента с другими колонками: не должна ломать миграцию,
        // данные сохраняются в loans_pre_v7; то же чинит и уже «мигрированную» базу (v=7)
        for v in [6i64, 7] {
            let c = Connection::open_in_memory().unwrap();
            migrate(&c).unwrap(); // полная база: есть operations и пр.
            c.execute_batch(
                "DROP TABLE loan_payments; DROP TABLE loans;
                 CREATE TABLE loans (id INTEGER PRIMARY KEY, principal_scaled INTEGER, rate_bps INTEGER, loan_type TEXT);
                 CREATE TABLE loan_payments (id INTEGER PRIMARY KEY, loan_id INTEGER, paid INTEGER);",
            )
            .unwrap();
            c.execute_batch(&format!("PRAGMA user_version = {v};")).unwrap();
            migrate(&c).unwrap();
            let cols = columns_of(&c, "loans").unwrap();
            assert!(cols.iter().any(|x| x == "principal_minor"), "v{v}: {cols:?}");
            assert!(columns_of(&c, "loans_pre_v7").unwrap().iter().any(|x| x == "principal_scaled"));
            let got: i64 = c.query_row("PRAGMA user_version", [], |r| r.get(0)).unwrap();
            assert_eq!(got, LATEST_VERSION);
            // повторный migrate ничего больше не переносит
            migrate(&c).unwrap();
            assert_eq!(columns_of(&c, "loans").unwrap().len(), cols.len());
        }
    }

    #[test]
    fn migrate_v10_creates_op_rules() {
        let c = Connection::open_in_memory().unwrap();
        migrate(&c).unwrap(); // полностью до v10
        c.execute_batch("DROP TABLE op_rules; PRAGMA user_version = 9;").unwrap();
        migrate(&c).unwrap(); // v10 заново: правила пересозданы, ALTER/индексы — пережиты
        let n: i64 = c.query_row("SELECT count(*) FROM sqlite_master WHERE name IN ('op_rules','idx_op_rule','idx_rule_due')", [], |r| r.get(0)).unwrap();
        assert_eq!(n, 3);
        assert!(columns_of(&c, "operations").unwrap().iter().any(|x| x == "rule_id"));
        migrate(&c).unwrap();
        let v: i64 = c.query_row("PRAGMA user_version", [], |r| r.get(0)).unwrap();
        assert_eq!(v, LATEST_VERSION);
    }

    #[test]
    fn migrate_v13_rebuilds_deposits_and_keeps_data() {
        let c = Connection::open_in_memory().unwrap();
        migrate(&c).unwrap();
        c.execute_batch("PRAGMA user_version = 12;").unwrap();
        c.execute(
            "INSERT INTO deposits(name, currency, principal_minor, rate_bp, start_date, term_months, accrual_months, capitalize)
             VALUES ('Старый','KZT',1000,1200,'2026-01-01',12,3,1)",
            [],
        )
        .unwrap();
        c.execute("INSERT INTO deposit_topups(deposit_id, date, amount_minor) VALUES (1,'2026-02-01',500)", []).unwrap();
        migrate(&c).unwrap();
        let cols = columns_of(&c, "deposits").unwrap();
        assert!(cols.iter().any(|x| x == "payout_first"), "{cols:?}");
        let (n, topups): (i64, i64) = c.query_row(
            "SELECT (SELECT count(*) FROM deposits WHERE name='Старый' AND payout_first=0),
                    (SELECT count(*) FROM deposit_topups WHERE deposit_id=(SELECT id FROM deposits WHERE name='Старый'))",
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .unwrap();
        assert_eq!((n, topups), (1, 1)); // данные и пополнения на месте
        // новый CHECK принимает начисление «в конце срока» и выплату 1-го числа
        c.execute(
            "INSERT INTO deposits(name, currency, principal_minor, rate_bp, start_date, term_months, accrual_months, capitalize, payout_first)
             VALUES ('До конца','KZT',1000,1200,'2026-01-01',12,0,0,1)",
            [],
        )
        .unwrap();
        migrate(&c).unwrap();
        let v: i64 = c.query_row("PRAGMA user_version", [], |r| r.get(0)).unwrap();
        assert_eq!(v, LATEST_VERSION);
    }

    #[test]
    fn migrate_v14_adds_attribution_and_signed_movements() {
        let c = Connection::open_in_memory().unwrap();
        migrate(&c).unwrap();
        c.execute_batch("PRAGMA user_version = 13;").unwrap();
        c.execute(
            "INSERT INTO deposits(name, currency, principal_minor, rate_bp, start_date, term_months, accrual_months, capitalize, payout_first)
             VALUES ('Было','KZT',1000,1200,'2026-01-01',12,3,1,0)",
            [],
        )
        .unwrap();
        c.execute("INSERT INTO deposit_topups(deposit_id, date, amount_minor) VALUES (1,'2026-02-01',500)", []).unwrap();
        c.execute("INSERT INTO owners(name) VALUES ('Анна')", []).unwrap();
        c.execute("INSERT INTO banks(name) VALUES ('Kaspi')", []).unwrap();
        migrate(&c).unwrap();

        let cols = columns_of(&c, "deposits").unwrap();
        for want in ["owner_id", "bank_id", "region", "closed_on"] {
            assert!(cols.iter().any(|x| x == want), "{want}: {cols:?}");
        }
        // старые данные и движения целы, регион по умолчанию KZ
        let (n, mv): (i64, i64) = c.query_row(
            "SELECT (SELECT count(*) FROM deposits WHERE name='Было' AND region='KZ'),
                    (SELECT count(*) FROM deposit_topups WHERE amount_minor=500)",
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .unwrap();
        assert_eq!((n, mv), (1, 1));
        // снятие теперь проходит CHECK (amount_minor <> 0), ноль — нет
        c.execute("INSERT INTO deposit_topups(deposit_id, date, amount_minor) VALUES (1,'2026-03-01',-300)", []).unwrap();
        assert!(c.execute("INSERT INTO deposit_topups(deposit_id, date, amount_minor) VALUES (1,'2026-03-01',0)", []).is_err());
        c.execute(
            "UPDATE deposits SET owner_id = (SELECT id FROM owners WHERE name='Анна'), bank_id = (SELECT id FROM banks WHERE name='Kaspi'), region='KZ', closed_on='2026-06-01' WHERE name='Было'",
            [],
        )
        .unwrap();
        migrate(&c).unwrap();
        let v: i64 = c.query_row("PRAGMA user_version", [], |r| r.get(0)).unwrap();
        assert_eq!(v, LATEST_VERSION);
    }
}
