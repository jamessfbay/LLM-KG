use clap::Parser;
use std::path::PathBuf;

#[derive(Parser)]
#[command(about = "NOX 3.5 loopback context provider")]
struct Args {
    #[arg(long, env = "NOX_ENGINE_RPC_HOST", default_value = "127.0.0.1")]
    host: String,
    #[arg(long, env = "NOX_ENGINE_RPC_PORT", default_value_t = 7402)]
    port: u16,
    #[arg(long, env = "LLM_KG_WORKSPACE", default_value = ".")]
    workspace: PathBuf,
}
#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let args = Args::parse();
    llm_kg::rpc::serve(
        &args.host,
        args.port,
        args.workspace,
        &std::env::var("NOX_ENGINE_RPC_TOKEN").unwrap_or_default(),
    )
    .await
}
