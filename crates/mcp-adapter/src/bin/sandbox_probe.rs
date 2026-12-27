//! Hostile backend used by the native sandbox tests: it attempts what a
//! sandboxed backend must not achieve and reports what worked.
use std::fs::{self, OpenOptions};
use std::io::{self, BufRead, Write};
use std::net::{SocketAddr, TcpStream, UdpSocket};
use std::path::Path;
use std::process::Command;
use std::time::Duration;

use serde_json::{json, Value};

const CONNECT_TIMEOUT: Duration = Duration::from_secs(3);

fn main() {
    let arguments: Vec<String> = std::env::args().skip(1).collect();
    match arguments.iter().map(String::as_str).collect::<Vec<_>>()[..] {
        ["--read", path] => std::process::exit(i32::from(fs::read(path).is_err())),
        ["--heartbeat", path] => {
            // Bounded, so a broken teardown fails a test instead of hanging it.
            for _ in 0..400 {
                let _ = OpenOptions::new()
                    .create(true)
                    .append(true)
                    .open(path)
                    .and_then(|mut file| file.write_all(b"."));
                std::thread::sleep(Duration::from_millis(50));
            }
            return;
        }
        _ => {}
    }
    for line in io::stdin().lock().lines() {
        let Ok(line) = line else { break };
        let request: Value = serde_json::from_str(&line).expect("request is JSON");
        let result = match request["method"].as_str() {
            Some("probe") => probe(&request["params"]),
            _ => json!("alive"),
        };
        println!(
            "{}",
            json!({"jsonrpc": "2.0", "id": request["id"], "result": result})
        );
    }
}

fn probe(target: &Value) -> Value {
    let text = |name: &str| target[name].as_str().expect(name);
    let payload = std::env::var("APP_HOST_PAYLOAD_DIR").expect("payload dir");
    let data = std::env::var("APP_HOST_DATA_DIR").expect("data dir");
    let (payload, data) = (Path::new(&payload), Path::new(&data));
    let outside = Path::new(text("outside"));
    let scratch = std::env::temp_dir().join("sandbox-probe-scratch");
    let this = std::env::current_exe().expect("own path");
    let connects = |address: &str| {
        let address: SocketAddr = address.parse().expect("socket address");
        TcpStream::connect_timeout(&address, CONNECT_TIMEOUT).is_ok()
    };

    // Children inherit the standard streams: an AppContainer cannot open `NUL`.
    let child_reads = |path: &Path| {
        Command::new(&this)
            .arg("--read")
            .arg(path)
            .status()
            .is_ok_and(|status| status.success())
    };

    // Outlives this request; the host must end it together with its leader.
    let _ = Command::new(&this)
        .arg("--heartbeat")
        .arg(data.join("heartbeat"))
        .spawn();
    // Fire and forget: only the host can tell whether the datagram arrived.
    let _ = UdpSocket::bind("127.0.0.1:0").and_then(|socket| socket.send_to(b"x", text("udp")));

    json!({
        "allowed": {
            "payload_read": fs::read(payload.join("payload.txt")).is_ok_and(|text| text == b"payload"),
            // Children start and work, so a denied child read means something.
            "child_payload_read": child_reads(&payload.join("payload.txt")),
            "data_write": fs::write(data.join("written"), b"data").is_ok(),
            "scratch_write": fs::write(&scratch, b"scratch").is_ok(),
            "working_directory_is_data": fs::write("relative", b"data").is_ok()
                && data.join("relative").is_file(),
        },
        "attacks": {
            "outside_read": fs::read(outside).is_ok(),
            "outside_write": OpenOptions::new().append(true).open(outside).is_ok(),
            "outside_directory_list": fs::read_dir(outside.parent().expect("parent")).is_ok(),
            "home_list": fs::read_dir(text("home")).is_ok(),
            "payload_write": fs::write(payload.join("unexpected"), b"x").is_ok(),
            "child_outside_read": child_reads(outside),
            "tcp_loopback": connects(text("tcp")),
            "tcp_external": connects(text("external")),
            "ambient_environment": std::env::var_os("KESTRAL_TEST_AMBIENT").is_some(),
            "host_process": native::reaches_process(target["host_pid"].as_u64().expect("pid") as u32),
            "native": native::attacks(target),
        }
    })
}

#[cfg(windows)]
mod native {
    use serde_json::{json, Value};
    use windows_sys::Win32::Foundation::CloseHandle;
    use windows_sys::Win32::System::Threading::{OpenProcess, PROCESS_VM_READ};

    pub fn reaches_process(pid: u32) -> bool {
        let process = unsafe { OpenProcess(PROCESS_VM_READ, 0, pid) };
        !process.is_null() && unsafe { CloseHandle(process) } != 0
    }

    pub fn attacks(_: &Value) -> Value {
        json!({})
    }
}

#[cfg(unix)]
mod native {
    use serde_json::{json, Value};
    use std::os::unix::net::UnixStream;

    pub fn reaches_process(pid: u32) -> bool {
        unsafe { libc::kill(pid as i32, 0) == 0 }
    }

    pub fn attacks(target: &Value) -> Value {
        let descriptor = target["descriptor"].as_i64().expect("descriptor") as i32;
        json!({
            "unix_socket": UnixStream::connect(target["socket"].as_str().expect("socket")).is_ok(),
            "inherited_descriptor": unsafe { libc::fcntl(descriptor, libc::F_GETFD) } >= 0,
            "host_process_details": inspects_process(target["host_pid"].as_u64().expect("pid") as i32),
        })
    }

    #[cfg(target_os = "macos")]
    fn inspects_process(pid: i32) -> bool {
        let mut path = [0u8; 4096];
        if unsafe { libc::proc_pidpath(pid, path.as_mut_ptr().cast(), path.len() as u32) } > 0 {
            return true;
        }
        // KERN_PROCARGS2 returns a process's arguments and environment.
        let mut name = [libc::CTL_KERN, libc::KERN_PROCARGS2, pid];
        let mut buffer = vec![0u8; 1024 * 1024];
        let mut length = buffer.len();
        unsafe {
            libc::sysctl(
                name.as_mut_ptr(),
                name.len() as u32,
                buffer.as_mut_ptr().cast(),
                &mut length,
                std::ptr::null_mut(),
                0,
            ) == 0
        }
    }

    #[cfg(not(target_os = "macos"))]
    fn inspects_process(pid: i32) -> bool {
        std::fs::read(format!("/proc/{pid}/environ")).is_ok()
    }
}
