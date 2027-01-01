#![cfg(target_os = "linux")]

use std::{
    fs,
    io::{ErrorKind, Read, Write},
    net::TcpListener,
    os::{
        fd::OwnedFd,
        linux::net::SocketAddrExt,
        unix::net::{SocketAddr, UnixDatagram, UnixListener, UnixStream},
    },
    path::Path,
    process::{Child, Command, Stdio},
    time::Duration,
};

fn cli(home: &Path) -> Command {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_yapsb"));
    cmd.env_clear().env("HOME", home).current_dir(home);
    cmd
}

struct Pool(Child);

impl Drop for Pool {
    fn drop(&mut self) {
        let _ = self.0.kill();
        self.0.wait().unwrap();
    }
}

#[test]
fn page_burst_queues_behind_busy_workers() {
    let lab = tempfile::tempdir().unwrap();
    let home = lab.path();
    let run = |args: &[&str]| {
        let output = cli(home).args(["-C", "lab"]).args(args).output().unwrap();
        assert!(output.status.success());
        String::from_utf8(output.stdout).unwrap()
    };
    run(&["init"]);
    fs::write(home.join("demo.txt"), "abc").unwrap();
    let key = run(&["put", "demo.txt"]);
    let row = format!(r#"{{"type":"File","data":{{"blob":{key}}}}}"#);
    fs::write(home.join("file.json"), row).unwrap();
    let id = run(&["local", "file.json"]);
    let headers = format!("CONTENT_LENGTH\x000\0SCGI\x001\0REQUEST_METHOD\0GET\0REQUEST_URI\0/media/{}/file/download\0MEDIA_ACTION\0native\0", id.trim());
    let request = format!("{}:{headers},", headers.len());

    let path = home.join("preview.sock");
    let listener = UnixListener::bind(&path).unwrap();
    let _pool = Pool(
        cli(home)
            .args(["-C", "lab", "preview-scgi", "--workers", "2"])
            .stdin(OwnedFd::from(listener))
            .spawn()
            .unwrap(),
    );
    // A page of 40 valid requests plus one stalled, malformed request.
    let mut clients: Vec<_> = (0..41)
        .map(|_| UnixStream::connect(&path).unwrap())
        .collect();
    // Leave the first two requests unfinished. Even a ready third must wait.
    for client in &mut clients[2..] {
        client.write_all(request.as_bytes()).unwrap();
    }
    clients[2]
        .set_read_timeout(Some(Duration::from_millis(200)))
        .unwrap();
    assert!(matches!(
        clients[2].read(&mut [0]).unwrap_err().kind(),
        ErrorKind::WouldBlock | ErrorKind::TimedOut
    ));
    clients[0].write_all(request.as_bytes()).unwrap();
    let mut held = clients.remove(1);
    for mut client in clients {
        client
            .set_read_timeout(Some(Duration::from_secs(5)))
            .unwrap();
        let mut response = String::new();
        client.read_to_string(&mut response).unwrap();
        assert!(response.starts_with("Status: 200 OK\r\n") && response.ends_with("\r\n\r\nabc"));
    }
    held.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
    held.write_all(b"!").unwrap();
    let mut response = String::new();
    held.read_to_string(&mut response).unwrap();
    assert!(response.starts_with("Status: 400 Bad Request\r\n"));
}

#[test]
fn rejects_bad_modes_and_non_filesystem_listeners() {
    let lab = tempfile::tempdir().unwrap();
    let home = lab.path();
    let reject = |args: &[&str], input: Stdio| {
        let output = Command::new("/usr/bin/timeout")
            .env_clear()
            .env("HOME", home)
            .current_dir(home)
            .args(["5s", env!("CARGO_BIN_EXE_yapsb")])
            .args(args)
            .stdin(input)
            .output()
            .unwrap();
        assert!(matches!(output.status.code(), Some(1 | 2)), "{args:?}");
        assert!(output.stdout.is_empty());
    };
    let listener = UnixListener::bind(home.join("test.sock")).unwrap();
    let stdin = || OwnedFd::from(listener.try_clone().unwrap()).into();
    for n in ["0", "9", "x", "-1"] {
        reject(&["-C", "lab", "preview-scgi", "--workers", n], stdin());
    }
    reject(&["preview-scgi", "--workers", "2"], stdin());
    let args = ["-C", "lab", "preview-scgi", "--workers", "1"];
    reject(&args, Stdio::null());
    let tcp = TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, 0)).unwrap();
    reject(&args, OwnedFd::from(tcp).into());
    let address =
        SocketAddr::from_abstract_name(format!("preview-{}", std::process::id())).unwrap();
    reject(
        &args,
        OwnedFd::from(UnixListener::bind_addr(&address).unwrap()).into(),
    );
    let datagram = UnixDatagram::bind(home.join("dgram.sock")).unwrap();
    reject(&args, OwnedFd::from(datagram).into());
    let _client = UnixStream::connect(home.join("test.sock")).unwrap();
    reject(&args, OwnedFd::from(listener.accept().unwrap().0).into());
}
