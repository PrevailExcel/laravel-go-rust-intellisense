use laravel::db::Transaction;

pub async fn migrate(tx: &mut Transaction<'_>) -> laravel::Result<()> {
    tx.schema()
        .create("posts", |table| {
            table.id();
            table.string("slug").unique();
            table.timestamps();
        })
        .await?;
    tx.schema().create("categories", |table| { table.id(); }).await
}
