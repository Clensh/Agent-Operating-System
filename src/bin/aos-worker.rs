use agent_os::{jobs::run_worker, system::Paths};

#[tokio::main(flavor = "current_thread")]
async fn main() -> anyhow::Result<()> {
    run_worker(Paths::from_env()).await
}
