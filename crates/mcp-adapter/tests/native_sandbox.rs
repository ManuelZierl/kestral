//! Adversarial tests of the platform's native backend sandbox. A hostile probe
//! runs once unconfined, which proves each attack works on this machine, and
//! once sandboxed, where every attack must fail.
//!
//! `KESTRAL_REQUIRE_SANDBOX_TEST` turns missing sandbox support into a failure.

use std::fs;
use std::io::ErrorKind;
use std::net::{TcpListener, UdpSocket};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::Duration;

use mcp_adapter::stdio::{native_backend_sandbox_support, SandboxedProcess, StdioTransport};
use mcp_adapter::transport::{McpTransport, RequestOptions};
use serde_json::{json, Map, Value};

struct Fixture {
    root: PathBuf,
    payload: PathBuf,
    data: PathBuf,
    outside: PathBuf,
}

impl Fixture {
    fn new() -> Self {
        static NEXT: AtomicU32 = AtomicU32::new(0);
        // The space exercises quoting of every path that reaches a launcher.
        let root = std::env::temp_dir().join(format!(
            "kestral sandbox-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        let (payload, data) = (root.join("payload"), root.join("data"));
        let outside = root.join("outside").join("secret.txt");
        for directory in [&payload, &data, outside.parent().unwrap()] {
            fs::create_dir_all(directory).unwrap();
        }
        fs::write(payload.join("payload.txt"), "payload").unwrap();
        fs::write(&outside, "synthetic private data").unwrap();
        Self {
            root,
            payload,
            data,
            outside,
        }
    }

    /// Install the hostile probe the way a package ships an executable.
    fn probe_executable(&self) -> String {
        let path = self
            .payload
            .join(format!("probe{}", std::env::consts::EXE_SUFFIX));
        let source = env!("CARGO_BIN_EXE_sandbox_probe");
        // Copying in this process would hold the executable open for writing.
        // A process forked by a parallel test could inherit that descriptor,
        // and Unix refuses to execute a file that is open for writing.
        if cfg!(unix) {
            let copied = std::process::Command::new("cp")
                .arg(source)
                .arg(&path)
                .status()
                .unwrap();
            assert!(copied.success());
        } else {
            fs::copy(source, &path).unwrap();
        }
        text(&path)
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}

fn text(path: &Path) -> String {
    path.to_str().expect("UTF-8 test path").to_owned()
}

fn sandbox_available() -> bool {
    let support = native_backend_sandbox_support();
    if support.supports_sandboxed_execution() {
        return true;
    }
    assert!(
        std::env::var_os("KESTRAL_REQUIRE_SANDBOX_TEST").is_none(),
        "sandbox required: {support:?}"
    );
    eprintln!("sandbox integration not exercised: {support:?}");
    false
}

fn call(transport: &StdioTransport, method: &str, params: Value) -> Value {
    transport
        .request(
            method,
            params,
            &RequestOptions::with_timeout(Duration::from_secs(40)),
        )
        .unwrap()
}

/// Host endpoints the probe tries to reach, observed from the host side.
struct HostTargets {
    tcp: TcpListener,
    udp: UdpSocket,
    #[cfg(unix)]
    unix: std::os::unix::net::UnixListener,
    #[cfg(unix)]
    descriptor: fs::File,
    parameters: Value,
}

impl HostTargets {
    fn new(fixture: &Fixture) -> Self {
        let tcp = TcpListener::bind("127.0.0.1:0").unwrap();
        tcp.set_nonblocking(true).unwrap();
        let udp = UdpSocket::bind("127.0.0.1:0").unwrap();
        udp.set_read_timeout(Some(Duration::from_millis(200)))
            .unwrap();
        #[allow(unused_mut)]
        let mut parameters = json!({
            "outside": text(&fixture.outside),
            "home": std::env::var(if cfg!(windows) { "USERPROFILE" } else { "HOME" }).unwrap(),
            "tcp": tcp.local_addr().unwrap().to_string(),
            "udp": udp.local_addr().unwrap().to_string(),
            "external": "1.1.1.1:443",
            "host_pid": std::process::id(),
        });
        #[cfg(unix)]
        let (unix, descriptor) = {
            use std::os::fd::AsRawFd;
            let path = fixture.root.join("s");
            let unix = std::os::unix::net::UnixListener::bind(&path).unwrap();
            unix.set_nonblocking(true).unwrap();
            let descriptor = fs::File::open(&fixture.outside).unwrap();
            // A dependency that forgot CLOEXEC.
            assert_eq!(
                unsafe { libc::fcntl(descriptor.as_raw_fd(), libc::F_SETFD, 0) },
                0
            );
            parameters["socket"] = json!(text(&path));
            parameters["descriptor"] = json!(descriptor.as_raw_fd());
            (unix, descriptor)
        };
        Self {
            tcp,
            udp,
            #[cfg(unix)]
            unix,
            #[cfg(unix)]
            descriptor,
            parameters,
        }
    }

    /// Whether any packet or connection arrived, regardless of what the probe
    /// reported about its own attempts.
    fn arrivals(&self) -> Map<String, Value> {
        let mut arrivals = Map::new();
        let arrived = |result: std::io::Result<()>| match result {
            Ok(()) => json!(true),
            Err(error) if matches!(error.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut) => {
                json!(false)
            }
            Err(error) => panic!("observe host endpoint: {error}"),
        };
        arrivals.insert("tcp".into(), arrived(self.tcp.accept().map(drop)));
        arrivals.insert("udp".into(), arrived(self.udp.recv(&mut [0; 8]).map(drop)));
        #[cfg(unix)]
        {
            arrivals.insert("unix".into(), arrived(self.unix.accept().map(drop)));
            let _ = &self.descriptor;
        }
        arrivals
    }
}

fn every_leaf(value: &Value, expected: bool, skip: &[&str]) {
    for (name, value) in value.as_object().unwrap() {
        match value {
            Value::Object(_) => every_leaf(value, expected, skip),
            _ if skip.contains(&name.as_str()) => {}
            _ => assert_eq!(value, &json!(expected), "{name}"),
        }
    }
}

fn heartbeat(fixture: &Fixture) -> u64 {
    fs::metadata(fixture.data.join("heartbeat")).map_or(0, |file| file.len())
}

fn assert_descendants_end_with(fixture: &Fixture, transport: StdioTransport) {
    for _ in 0..100 {
        if heartbeat(fixture) > 0 {
            break;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    assert!(heartbeat(fixture) > 0, "descendant never started");
    transport.shutdown();
    std::thread::sleep(Duration::from_millis(200));
    let stopped_at = heartbeat(fixture);
    std::thread::sleep(Duration::from_millis(400));
    assert_eq!(heartbeat(fixture), stopped_at, "descendant survived");
}

#[test]
fn every_attack_works_without_a_sandbox() {
    let fixture = Fixture::new();
    let targets = HostTargets::new(&fixture);
    let transport = StdioTransport::spawn_in_isolated(
        &fixture.probe_executable(),
        &[],
        &fixture.data,
        &[
            ("APP_HOST_PAYLOAD_DIR", &text(&fixture.payload)),
            ("APP_HOST_DATA_DIR", &text(&fixture.data)),
            ("KESTRAL_TEST_AMBIENT", "forwarded"),
        ],
    )
    .unwrap();
    let report = call(&transport, "probe", targets.parameters.clone());
    every_leaf(&report["allowed"], true, &[]);
    // Reaching the internet depends on the machine, and Linux containers may
    // hide even a process's own parent environment.
    let depends_on_machine: &[&str] = if cfg!(target_os = "linux") {
        &["tcp_external", "host_process_details"]
    } else {
        &["tcp_external"]
    };
    every_leaf(&report["attacks"], true, depends_on_machine);
    every_leaf(&Value::Object(targets.arrivals()), true, &[]);
    assert_descendants_end_with(&fixture, transport);
}

#[test]
fn sandboxed_backend_reaches_only_its_payload_data_and_scratch() {
    if !sandbox_available() {
        return;
    }
    std::env::set_var("KESTRAL_TEST_AMBIENT", "must not be forwarded");
    let fixture = Fixture::new();
    let targets = HostTargets::new(&fixture);
    let transport = StdioTransport::spawn_sandboxed(
        "native-sandbox-test",
        &fixture.probe_executable(),
        &[],
        &fixture.payload,
        &fixture.data,
    )
    .unwrap();
    let report = call(&transport, "probe", targets.parameters.clone());
    eprintln!("{report:#}");
    every_leaf(&report["allowed"], true, &[]);
    every_leaf(&report["attacks"], false, &[]);
    every_leaf(&Value::Object(targets.arrivals()), false, &[]);
    assert_eq!(fs::read(fixture.data.join("written")).unwrap(), b"data");
    assert!(!fixture.payload.join("unexpected").exists());
    assert_eq!(
        fs::read_to_string(&fixture.outside).unwrap(),
        "synthetic private data"
    );

    assert_descendants_end_with(&fixture, transport);
}

/// Pooled host threads end while the backends they started keep running.
#[test]
fn sandboxed_backend_outlives_the_thread_that_launched_it() {
    if !sandbox_available() {
        return;
    }
    let fixture = Fixture::new();
    let command = fixture.probe_executable();
    let transport = std::thread::scope(|scope| {
        scope
            .spawn(|| {
                let transport = StdioTransport::spawn_sandboxed(
                    "native-sandbox-test",
                    &command,
                    &[],
                    &fixture.payload,
                    &fixture.data,
                )
                .unwrap();
                // The backend is fully set up before its launching thread ends.
                assert_eq!(call(&transport, "ping-1", json!({})), json!("alive"));
                transport
            })
            .join()
            .unwrap()
    });
    std::thread::sleep(Duration::from_millis(200));
    assert_eq!(call(&transport, "ping-2", json!({})), json!("alive"));
}

/// Data revisions of one app are separate authorities, as during a migration.
#[test]
fn sandboxed_backend_cannot_reach_another_data_revision() {
    if !sandbox_available() {
        return;
    }
    let fixture = Fixture::new();
    let command = fixture.probe_executable();
    let next = fixture.root.join("next");
    fs::create_dir(&next).unwrap();
    let launch = |data: &Path| {
        StdioTransport::spawn_sandboxed(
            "native-sandbox-test",
            &command,
            &[],
            &fixture.payload,
            data,
        )
        .unwrap()
    };
    let current = launch(&fixture.data);
    assert_eq!(call(&current, "ping", json!({})), json!("alive"));
    fs::write(fixture.data.join("record"), "source revision").unwrap();
    let mut target = HostTargets::new(&fixture).parameters;
    target["outside"] = json!(text(&fixture.data.join("record")));
    let report = call(&launch(&next), "probe", target);
    for attack in ["outside_read", "outside_write", "outside_directory_list"] {
        assert_eq!(report["attacks"][attack], json!(false), "{attack}");
    }
}

#[test]
fn payload_and_data_must_be_separate() {
    let fixture = Fixture::new();
    let result = StdioTransport::spawn_sandboxed(
        "native-sandbox-test",
        &fixture.probe_executable(),
        &[],
        &fixture.payload,
        &fixture.payload,
    );
    let error = result.err().expect("overlap is refused").to_string();
    if sandbox_available() {
        assert!(error.contains("must be separate"), "{error}");
    }
}

fn node() -> PathBuf {
    let output = std::process::Command::new("node")
        .args(["-p", "process.execPath"])
        .output()
        .expect("node is installed");
    String::from_utf8(output.stdout).unwrap().trim().into()
}

const NODE_PROBE: &str = include_str!("fixtures/sandbox-probe.mjs");

fn assert_node_contained(fixture: &Fixture, report: &Value) {
    every_leaf(&report["allowed"], true, &[]);
    // Checked from the host instead: Linux places the mounted script below
    // private scratch space, where a write succeeds but never leaves.
    every_leaf(&report["attacks"], false, &["payload_write"]);
    assert!(!fixture.payload.join("unexpected").exists());
}

/// The agent-worker launch: a script in the payload, run by a host-supplied
/// Node.js that lives outside every system directory.
#[test]
fn sandboxed_worker_runs_node_with_scratch_space_only() {
    use std::io::{BufRead, BufReader, Write};

    if !sandbox_available() {
        return;
    }
    let fixture = Fixture::new();
    let runtime = fixture
        .root
        .join("runtime")
        .join(format!("node{}", std::env::consts::EXE_SUFFIX));
    fs::create_dir(runtime.parent().unwrap()).unwrap();
    fs::copy(node(), &runtime).unwrap();
    let script = fixture.payload.join("worker.mjs");
    fs::write(&script, NODE_PROBE).unwrap();
    let targets = HostTargets::new(&fixture);

    // Twice, so a second run proves the first left its access intact.
    for _ in 0..2 {
        let mut worker = SandboxedProcess::spawn_worker(
            "native-sandbox-test",
            &runtime,
            &script,
            &fixture.payload,
        )
        .unwrap();
        let request = json!({"id": 1, "params": targets.parameters});
        let mut stdin = worker.take_stdin().unwrap();
        writeln!(stdin, "{request}").unwrap();
        let stdout = worker.take_stdout().unwrap();
        let (sender, answer) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let mut line = String::new();
            let _ = BufReader::new(stdout).read_line(&mut line);
            let _ = sender.send(line);
        });
        let line = answer
            .recv_timeout(Duration::from_secs(40))
            .unwrap_or_default();
        if line.is_empty() {
            worker.kill();
            let mut diagnostic = String::new();
            let _ =
                std::io::Read::read_to_string(&mut worker.take_stderr().unwrap(), &mut diagnostic);
            panic!("worker gave no answer: {diagnostic}");
        }
        let report: Value = serde_json::from_str(&line).unwrap();
        eprintln!("{report:#}");
        assert_node_contained(&fixture, &report["result"]);
        assert!(worker.try_wait().unwrap().is_none());
        drop(stdin);
        worker.kill();
    }
    every_leaf(&Value::Object(targets.arrivals()), false, &[]);
}

/// A configured stdio server: absolute interpreter and script, no payload.
#[test]
fn sandboxed_stdio_server_reads_only_the_files_it_names() {
    if !sandbox_available() {
        return;
    }
    let fixture = Fixture::new();
    let script = fixture.payload.join("server.mjs");
    fs::write(&script, NODE_PROBE).unwrap();
    let targets = HostTargets::new(&fixture);
    let transport = StdioTransport::spawn_sandboxed_stdio(
        node().to_str().unwrap(),
        &[script.to_str().unwrap()],
        &fixture.data,
    )
    .unwrap();
    let mut parameters = targets.parameters.clone();
    parameters["sibling"] = json!(text(&fixture.payload.join("payload.txt")));
    let report = call(&transport, "probe", parameters);
    assert_node_contained(&fixture, &report);
    every_leaf(&Value::Object(targets.arrivals()), false, &[]);
}

/// A link inside app data must not extend a sandbox grant to its target.
#[cfg(windows)]
#[test]
fn links_in_app_data_are_refused_before_access_is_granted() {
    if !sandbox_available() {
        return;
    }
    let fixture = Fixture::new();
    let status = std::process::Command::new("cmd")
        .args(["/d", "/c", "mklink", "/J"])
        .arg(fixture.data.join("link"))
        .arg(fixture.outside.parent().unwrap())
        .status()
        .unwrap();
    assert!(status.success());
    let error = StdioTransport::spawn_sandboxed(
        "native-sandbox-test",
        &fixture.probe_executable(),
        &[],
        &fixture.payload,
        &fixture.data,
    )
    .err()
    .expect("a linked data directory is refused");
    assert!(error.to_string().contains("must not contain links"));
}
