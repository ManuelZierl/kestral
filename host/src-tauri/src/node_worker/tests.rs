use super::*;
use std::fs;

fn fixture(script: &str) -> (NodeWorkerProcess<String>, PathBuf) {
    let node = Command::new("node")
        .args(["-p", "process.execPath"])
        .output()
        .unwrap();
    assert!(node.status.success());
    let path = env::temp_dir().join(format!("worker-{}.cjs", uuid::Uuid::new_v4()));
    fs::write(&path, script).unwrap();
    let paths = WorkerPaths {
        node: String::from_utf8(node.stdout).unwrap().trim().into(),
        worker: path.clone(),
    };
    let worker = NodeWorkerProcess::<String>::spawn(&paths, "fixture").unwrap();
    assert_eq!(worker.recv(Duration::from_secs(5)).unwrap(), "ready");
    (worker, path)
}

#[test]
fn stalled_input_obeys_deadline_and_cancellation() {
    for cancel in [false, true] {
        let (mut worker, path) = fixture(r#"console.log('"ready"'); setInterval(()=>{},1000)"#);
        let start = Instant::now();
        let error = worker
            .send_until(
                vec![0; 4 * 1024 * 1024],
                start + Duration::from_millis(300),
                &|| cancel && start.elapsed() >= Duration::from_millis(25),
            )
            .unwrap_err();
        assert!(error.contains(if cancel { "cancelled" } else { "timed out" }));
        drop(worker);
        assert!(start.elapsed() < Duration::from_secs(2));
        fs::remove_file(path).unwrap();
    }
}

#[test]
fn flood_cannot_block_teardown_or_extend_exit_deadline() {
    let (mut worker, path) =
        fixture(r#"console.log('"ready"'); for (;;) require('fs').writeSync(1, '"event"\n')"#);
    let start = Instant::now();
    assert!(worker
        .wait_for_exit(Duration::from_millis(200))
        .unwrap_err()
        .contains("timed out"));
    drop(worker);
    assert!(start.elapsed() < Duration::from_secs(2));
    fs::remove_file(path).unwrap();
}

#[test]
fn inherited_pipes_close_when_worker_leader_exits() {
    let (mut worker, path) = fixture(
        r#"
        require('child_process').spawn(process.execPath, ['-e', 'setTimeout(()=>{},10000)'],
            {stdio:'inherit'}).unref();
        console.log('"ready"');
    "#,
    );
    worker.wait_for_exit(Duration::from_secs(3)).unwrap();
    fs::remove_file(path).unwrap();
}
