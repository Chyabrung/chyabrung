//! A broker for trying things out on this computer:
//! `cargo run -p chyabrung-mqtt --example broker -- 127.0.0.1:1883`.

use chyabrung_mqtt::Broker;

#[tokio::main]
async fn main() -> chyabrung_core::Result<()> {
    tracing_subscriber::fmt().init();
    let address = std::env::args().nth(1).unwrap_or_else(|| "127.0.0.1:1883".into());
    let broker = Broker::new().listen(address).start().await?;
    chyabrung_core::app::shutdown_signal().await;
    broker.stop().await;
    Ok(())
}
