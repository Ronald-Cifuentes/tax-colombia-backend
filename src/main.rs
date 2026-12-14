#[tokio::main]
async fn main() -> std::process::ExitCode {
    dian_server::run().await
}
