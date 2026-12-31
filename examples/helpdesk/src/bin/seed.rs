use chyabrung::prelude::*;

#[tokio::main]
async fn main() -> Result<()> {
    chyabrung::config::load_dotenv();
    let db = Db::try_connect_env().await?;
    helpdesk::seeders::run(&db).await
}
