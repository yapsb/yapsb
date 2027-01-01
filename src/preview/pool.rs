//! Accept=no, StandardInput=socket. The supervisor owns socket permissions,
//! backlog and service-wide shutdown; the parent never reads a request.
use anyhow::{ensure, Result};
use std::{
    io,
    io::ErrorKind::{ConnectionAborted, Interrupted},
    os::fd::{AsFd, OwnedFd},
    os::unix::net::UnixListener,
    path::Path,
    process::{Command, Stdio},
    thread,
};

pub(super) fn run(root: &Path, workers: u8) -> Result<()> {
    ensure!(cfg!(target_os = "linux"), "--workers requires Linux");
    let root = std::path::absolute(root)?;
    let exe = std::env::current_exe()?;
    ensure!(exe.is_absolute());
    // The clone is close-on-exec; the original fd 0 is replaced for each child.
    let listener = UnixListener::from(io::stdin().as_fd().try_clone_to_owned()?);
    ensure!(
        listener.local_addr()?.as_pathname().is_some(),
        "expected a filesystem Unix listener on stdin"
    );
    listener.set_nonblocking(false)?;
    thread::scope(|scope| {
        for _ in 0..workers {
            scope.spawn(|| {
                if let Err(err) = worker(&listener, &exe, &root) {
                    // Fail the service rather than silently losing a worker.
                    eprintln!("preview worker: {err}");
                    std::process::exit(1);
                }
            });
        }
    });
    Ok(())
}

fn worker(listener: &UnixListener, exe: &Path, root: &Path) -> io::Result<()> {
    loop {
        let socket = match listener.accept() {
            Ok((stream, _)) => OwnedFd::from(stream),
            Err(e) if matches!(e.kind(), Interrupted | ConnectionAborted) => continue,
            Err(e) => return Err(e),
        };
        // Wait before accepting again. A timeout or failed request only ends this exchange.
        Command::new("/usr/bin/timeout")
            .args(["--kill-after=1s", "25s"])
            .arg(exe)
            .arg("-C")
            .arg(root)
            .arg("preview-scgi")
            .stdin(socket.try_clone()?)
            .stdout(socket)
            .stderr(Stdio::null())
            .status()?;
    }
}
