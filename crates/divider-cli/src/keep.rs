//! `divider keep` (specs/006-local-host/contracts/keeper.md): run inside a
//! WSL distro by a hidden `wsl.exe`, it holds the distro awake while its
//! daemon has running sessions, then exits so WSL can idle the distro.

use std::process::ExitCode;
use std::time::Duration;

use divider_client::SessionState;

const POLL: Duration = Duration::from_secs(2);

/// Time without a running session after one more poll.
fn idle_after(idle: Duration, running: bool) -> Duration {
    if running { Duration::ZERO } else { idle + POLL }
}

pub async fn run(grace: Duration) -> ExitCode {
    let paths = match divider_core::paths::Paths::from_env() {
        Ok(p) => p,
        Err(e) => {
            eprintln!("divider keep: {e}");
            return ExitCode::FAILURE;
        }
    };
    if let Err(e) = paths.create() {
        eprintln!("divider keep: {e}");
        return ExitCode::FAILURE;
    }
    // One keeper per instance; a second one has nothing to do.
    let Ok(Some(_lock)) = divider_core::daemon::try_lock(&paths.run.join("keeper.lock")) else {
        return ExitCode::SUCCESS;
    };
    let mut client = None;
    let mut idle = Duration::ZERO;
    loop {
        if client.is_none() {
            client = crate::target::session_client(paths.socket.clone())
                .await
                .ok();
        }
        let running = match &client {
            Some(c) => c
                .list_sessions()
                .await
                .is_ok_and(|s| s.iter().any(|s| s.state == SessionState::Running)),
            None => false,
        };
        idle = idle_after(idle, running);
        if idle >= grace {
            return ExitCode::SUCCESS;
        }
        tokio::time::sleep(POLL).await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_running_session_resets_the_idle_time() {
        let grace = Duration::from_secs(30);
        let mut idle = Duration::ZERO;
        let mut polls = 0;
        while idle < grace {
            idle = idle_after(idle, false);
            polls += 1;
        }
        assert_eq!(polls, 15, "30 s at one poll per 2 s");
        assert_eq!(idle_after(Duration::from_secs(28), true), Duration::ZERO);
        assert!(idle_after(Duration::ZERO, false) >= Duration::from_secs(1));
    }
}
