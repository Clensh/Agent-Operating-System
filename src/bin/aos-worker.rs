use agent_os::{jobs::run_worker, system::Paths};

#[tokio::main(flavor = "current_thread")]
async fn main() -> anyhow::Result<()> {
    let paths = Paths::from_env();
    anyhow::ensure!(paths.mode().ci, "CI is disabled on this host");
    run_worker(paths).await
}
