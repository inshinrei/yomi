use crate::{Migration, MigrationPlan, PlanError, USER_VERSION_LIMIT, plan};

const SQL: &str = "CREATE TABLE t(id INTEGER);";
const SQL_TWO: &str = "CREATE TABLE u(id INTEGER);";

fn step(version: u32, sql: &'static str) -> Migration {
    Migration { version, sql }
}

#[test]
fn too_new_disk_is_too_new() {
    let steps = [step(1, SQL)];
    assert_eq!(
        plan(2, 1, &steps),
        Err(PlanError::TooNew {
            disk: 2,
            supported: 1
        })
    );
}

#[test]
fn matching_disk_is_current() {
    let steps = [step(1, SQL)];
    assert_eq!(plan(1, 1, &steps), Ok(MigrationPlan::Current));
}

#[test]
fn zero_disk_applies_the_step() {
    let steps = [step(1, SQL)];
    assert_eq!(plan(0, 1, &steps), Ok(MigrationPlan::Apply(&steps)));
}

#[test]
fn mid_disk_applies_the_suffix() {
    let steps = [step(1, SQL), step(2, SQL_TWO)];
    assert_eq!(plan(1, 2, &steps), Ok(MigrationPlan::Apply(&steps[1..])));
}

#[test]
fn bad_step_lists_are_invalid() {
    let zero = [step(0, SQL)];
    let gap = [step(1, SQL), step(3, SQL_TWO)];
    let duplicate = [step(1, SQL), step(1, SQL)];
    let short = [step(1, SQL)];
    assert_eq!(plan(0, 1, &zero), Err(PlanError::Invalid));
    assert_eq!(plan(0, 2, &gap), Err(PlanError::Invalid));
    assert_eq!(plan(0, 2, &duplicate), Err(PlanError::Invalid));
    assert_eq!(plan(0, 2, &short), Err(PlanError::Invalid));
}

#[test]
fn current_above_signed_max_is_invalid() {
    assert_eq!(
        plan(0, USER_VERSION_LIMIT + 1, &[]),
        Err(PlanError::Invalid)
    );
}

#[test]
fn gapped_list_is_not_too_new() {
    let steps = [step(1, SQL), step(3, SQL_TWO)];
    assert_eq!(plan(9, 2, &steps), Err(PlanError::Invalid));
}

#[test]
fn control_sql_is_invalid() {
    let begin = [step(1, "BEGIN; CREATE TABLE t(id INTEGER);")];
    let pragma = [step(1, "PRAGMA foreign_keys = ON;")];
    let version = [step(1, "CREATE TABLE t(user_version INTEGER);")];
    let lower = [step(1, "  begin;")];
    assert_eq!(plan(0, 1, &begin), Err(PlanError::Invalid));
    assert_eq!(plan(0, 1, &pragma), Err(PlanError::Invalid));
    assert_eq!(plan(0, 1, &version), Err(PlanError::Invalid));
    assert_eq!(plan(0, 1, &lower), Err(PlanError::Invalid));
}

#[test]
fn empty_sql_is_invalid() {
    let steps = [step(1, "")];
    assert_eq!(plan(0, 1, &steps), Err(PlanError::Invalid));
}

#[test]
fn trigger_sql_is_allowed() {
    let steps = [step(
        1,
        "CREATE TRIGGER t BEFORE INSERT ON x WHEN NEW.a = 1 BEGIN SELECT RAISE(ABORT, 'x'); END;",
    )];
    assert_eq!(plan(0, 1, &steps), Ok(MigrationPlan::Apply(&steps)));
}
