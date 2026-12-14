use dian::catalog::{
    self, Catalog, Code, Department, DocumentType, IdentificationType, ItemIdentificationType,
    Municipality, Row, Tax,
};
use sqlx::{MySql, MySqlPool, QueryBuilder};

use crate::colombian_time;

#[cfg(test)]
mod tests;

const CHUNK: usize = 500;

pub async fn prepare(database: &MySqlPool) -> Result<(), sqlx::Error> {
    let mut guard = database.acquire().await?;
    sqlx::query_scalar::<_, i64>("SELECT IF(GET_LOCK('dian_server_schema', 300) = 1, 1, NULL)")
        .fetch_one(&mut *guard)
        .await?;
    let prepared = async {
        dian_db::MIGRATOR.run(database).await?;
        seed(database).await
    }
    .await;
    sqlx::query("DO RELEASE_LOCK('dian_server_schema')")
        .execute(&mut *guard)
        .await?;
    prepared
}

enum Cell {
    Number(u32),
    Text(&'static str),
    Optional(&'static str),
}

trait Seeded: Row + 'static {
    fn cells(&self) -> Vec<Cell>;
}

impl Seeded for Code {
    fn cells(&self) -> Vec<Cell> {
        vec![
            Cell::Number(self.id),
            Cell::Text(self.name),
            Cell::Text(self.code),
        ]
    }
}

impl Seeded for Department {
    fn cells(&self) -> Vec<Cell> {
        vec![
            Cell::Number(self.id),
            Cell::Number(self.country_id),
            Cell::Text(self.name),
            Cell::Text(self.code),
        ]
    }
}

impl Seeded for Municipality {
    fn cells(&self) -> Vec<Cell> {
        vec![
            Cell::Number(self.id),
            Cell::Number(self.department_id),
            Cell::Text(self.name),
            Cell::Text(self.code),
            Cell::Optional(self.facturador_code),
        ]
    }
}

impl Seeded for Tax {
    fn cells(&self) -> Vec<Cell> {
        vec![
            Cell::Number(self.id),
            Cell::Text(self.name),
            Cell::Text(self.description),
            Cell::Text(self.code),
        ]
    }
}

impl Seeded for IdentificationType {
    fn cells(&self) -> Vec<Cell> {
        vec![
            Cell::Number(self.id),
            Cell::Text(self.name),
            Cell::Text(self.code),
            Cell::Optional(self.rips_code),
        ]
    }
}

impl Seeded for DocumentType {
    fn cells(&self) -> Vec<Cell> {
        vec![
            Cell::Number(self.id),
            Cell::Text(self.name),
            Cell::Optional(self.code),
            Cell::Optional(self.algorithm),
            Cell::Optional(self.prefix),
        ]
    }
}

impl Seeded for ItemIdentificationType {
    fn cells(&self) -> Vec<Cell> {
        vec![
            Cell::Number(self.id),
            Cell::Text(self.name),
            Cell::Text(self.code),
            Cell::Optional(self.agency_code),
        ]
    }
}

async fn fill<T: Seeded>(
    database: &MySqlPool,
    count: &'static str,
    insert: &'static str,
    rows: &'static Catalog<T>,
) -> Result<(), sqlx::Error> {
    let stored: i64 = sqlx::query_scalar(count).fetch_one(database).await?;
    let expected = rows.iter().count();
    if usize::try_from(stored).unwrap_or_default() >= expected {
        return Ok(());
    }
    let now = colombian_time::now();
    let all: Vec<&T> = rows.iter().collect();
    for chunk in all.chunks(CHUNK) {
        let mut builder = QueryBuilder::<MySql>::new(insert);
        builder.push_values(chunk, |mut tuple, row| {
            for cell in row.cells() {
                match cell {
                    Cell::Number(number) => tuple.push_bind(number),
                    Cell::Text(text) => tuple.push_bind(text),
                    Cell::Optional(text) => tuple.push_bind((!text.is_empty()).then_some(text)),
                };
            }
            tuple.push_bind(now).push_bind(now);
        });
        builder.build().execute(database).await?;
    }
    Ok(())
}

async fn seed(database: &MySqlPool) -> Result<(), sqlx::Error> {
    macro_rules! codes {
        ($($table:literal => $catalog:expr),+ $(,)?) => {
            $(
                fill(
                    database,
                    concat!("SELECT COUNT(*) FROM ", $table),
                    concat!("INSERT IGNORE INTO ", $table, " (id, name, code, created_at, updated_at) "),
                    $catalog,
                )
                .await?;
            )+
        };
    }
    codes! {
        "countries" => catalog::countries(),
        "credit_note_discrepancy_responses" => catalog::credit_note_discrepancy_responses(),
        "credit_note_discrepancy_responses_sd" => catalog::credit_note_discrepancy_responses_sd(),
        "debit_note_discrepancy_responses" => catalog::debit_note_discrepancy_responses(),
        "discounts" => catalog::discounts(),
        "events" => catalog::events(),
        "health_type_document_identifications" => catalog::health_type_document_identifications(),
        "incoterms" => catalog::incoterms(),
        "languages" => catalog::languages(),
        "payment_forms" => catalog::payment_forms(),
        "payment_methods" => catalog::payment_methods(),
        "prepaid_payment_types" => catalog::prepaid_payment_types(),
        "reference_prices" => catalog::reference_prices(),
        "type_currencies" => catalog::type_currencies(),
        "type_discounts" => catalog::type_discounts(),
        "type_environments" => catalog::type_environments(),
        "type_generation_transmitions" => catalog::type_generation_transmitions(),
        "type_liabilities" => catalog::type_liabilities(),
        "type_operations" => catalog::type_operations(),
        "type_organizations" => catalog::type_organizations(),
        "type_regimes" => catalog::type_regimes(),
        "type_rejections" => catalog::type_rejections(),
        "type_spds" => catalog::type_spds(),
        "unit_measures" => catalog::unit_measures(),
    }
    fill(
        database,
        "SELECT COUNT(*) FROM departments",
        "INSERT IGNORE INTO departments (id, country_id, name, code, created_at, updated_at) ",
        catalog::departments(),
    )
    .await?;
    fill(
        database,
        "SELECT COUNT(*) FROM municipalities",
        "INSERT IGNORE INTO municipalities (id, department_id, name, code, codefacturador, created_at, updated_at) ",
        catalog::municipalities(),
    )
    .await?;
    fill(
        database,
        "SELECT COUNT(*) FROM taxes",
        "INSERT IGNORE INTO taxes (id, name, description, code, created_at, updated_at) ",
        catalog::taxes(),
    )
    .await?;
    fill(
        database,
        "SELECT COUNT(*) FROM type_document_identifications",
        "INSERT IGNORE INTO type_document_identifications (id, name, code, code_rips, created_at, updated_at) ",
        catalog::type_document_identifications(),
    )
    .await?;
    fill(
        database,
        "SELECT COUNT(*) FROM type_documents",
        "INSERT IGNORE INTO type_documents (id, name, code, cufe_algorithm, prefix, created_at, updated_at) ",
        catalog::type_documents(),
    )
    .await?;
    fill(
        database,
        "SELECT COUNT(*) FROM type_item_identifications",
        "INSERT IGNORE INTO type_item_identifications (id, name, code, code_agency, created_at, updated_at) ",
        catalog::type_item_identifications(),
    )
    .await
}
