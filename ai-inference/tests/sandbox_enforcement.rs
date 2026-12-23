//! Linux x86_64 サンドボックス（Landlock + seccomp-bpf + setrlimit）の実効検証テスト。
//!
//! テスト本体は子プロセスとして自身を再起動し、サンドボックス適用後に以下を検証する:
//! 1. 許可されたモデルファイル 1 件のみ読み取れること
//! 2. 許可外のファイル読取（`/etc/hosts`）が Landlock により `PermissionDenied` で拒否されること
//! 3. ファイル新規作成・書込が Landlock により `PermissionDenied` で拒否されること
//! 4. ネットワーク接続（`TcpStream::connect`）が seccomp により `PermissionDenied` で拒否されること
//! 5. `io_uring_setup` syscall が seccomp により `EPERM` で拒否されること
//! 6. 外部コマンド実行（`execve`）が seccomp により `PermissionDenied` で拒否されること

#[cfg(all(target_os = "linux", target_arch = "x86_64"))]
mod linux_tests {
    use std::fs;
    use std::io;
    use std::net::TcpStream;
    use std::path::PathBuf;
    use std::process::Command;
    use std::time::{SystemTime, UNIX_EPOCH};

    use ai_inference::sandbox::{SandboxConfig, apply_sandbox};

    const CHILD_ENV: &str = "AI_INFERENCE_SANDBOX_CHILD_MODEL";
    const SYS_IO_URING_SETUP: libc::c_long = 425;

    #[test]
    fn linux_sandbox_blocks_fs_network_and_exec() -> Result<(), Box<dyn std::error::Error>> {
        if let Ok(model_path_str) = std::env::var(CHILD_ENV) {
            run_inside_sandbox(PathBuf::from(model_path_str))?;
            return Ok(());
        }

        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let allowed_path =
            std::env::temp_dir().join(format!("ai_inference_sandbox_allowed_{nanos}.bin"));
        fs::write(&allowed_path, b"approved-model-bytes")?;

        let exe = std::env::current_exe()?;
        let output = Command::new(exe)
            .arg("--exact")
            .arg("linux_tests::linux_sandbox_blocks_fs_network_and_exec")
            .arg("--nocapture")
            .env(CHILD_ENV, &allowed_path)
            .output()?;

        let _ = fs::remove_file(&allowed_path);

        if !output.status.success() {
            let stdout = String::from_utf8_lossy(&output.stdout);
            let stderr = String::from_utf8_lossy(&output.stderr);
            panic!(
                "sandbox child failed with status {:?}\nstdout:\n{stdout}\nstderr:\n{stderr}",
                output.status
            );
        }
        Ok(())
    }

    fn run_inside_sandbox(allowed_path: PathBuf) -> Result<(), Box<dyn std::error::Error>> {
        // 事前確認: `/etc/hosts` がテスト環境に存在することをサンドボックス適用前に確認する。
        assert!(
            fs::metadata("/etc/hosts").is_ok(),
            "/etc/hosts must exist on test host to verify Landlock denial"
        );

        apply_sandbox(&allowed_path, SandboxConfig::default())?;

        // 1. 許可されたファイル 1 件は読み取れること。
        let bytes = fs::read(&allowed_path)?;
        assert_eq!(bytes, b"approved-model-bytes");

        // 2. 許可外ファイルの読取は Landlock で PermissionDenied (EACCES) になること。
        match fs::read("/etc/hosts") {
            Err(err) => assert_eq!(
                err.kind(),
                io::ErrorKind::PermissionDenied,
                "expected Landlock PermissionDenied reading /etc/hosts, got: {err:?}"
            ),
            Ok(_) => panic!("expected Landlock to deny reading /etc/hosts"),
        }

        // 3. 新規ファイル作成・書込は Landlock で PermissionDenied (EACCES) になること。
        match fs::write("/tmp/ai_inference_sandbox_forbidden_write.txt", b"x") {
            Err(err) => assert_eq!(
                err.kind(),
                io::ErrorKind::PermissionDenied,
                "expected Landlock PermissionDenied writing to /tmp, got: {err:?}"
            ),
            Ok(_) => panic!("expected Landlock to deny creating files in /tmp"),
        }

        // 4. ネットワーク socket/connect は seccomp-bpf (EPERM) で拒否されること。
        match TcpStream::connect("127.0.0.1:80") {
            Err(err) => assert_eq!(
                err.kind(),
                io::ErrorKind::PermissionDenied,
                "expected PermissionDenied (EPERM) from seccomp for socket/connect, got: {err:?}"
            ),
            Ok(_) => panic!("expected seccomp to block TcpStream::connect"),
        }

        // 5. io_uring_setup は seccomp-bpf (EPERM) で拒否されること。
        // SAFETY: seccomp がカーネル入口で即 EPERM を返すためポインタは参照されない。
        let uring_rc =
            unsafe { libc::syscall(SYS_IO_URING_SETUP, 1u32, std::ptr::null_mut::<u8>()) };
        assert_eq!(uring_rc, -1, "expected seccomp to block io_uring_setup");
        assert_eq!(
            io::Error::last_os_error().raw_os_error(),
            Some(libc::EPERM),
            "expected EPERM from seccomp for io_uring_setup"
        );

        // 6. 外部コマンド実行 (execve) は seccomp-bpf (EPERM) で拒否されること。
        match Command::new("/bin/true").status() {
            Err(err) => assert_eq!(
                err.kind(),
                io::ErrorKind::PermissionDenied,
                "expected PermissionDenied (EPERM) from seccomp for execve, got: {err:?}"
            ),
            Ok(_) => panic!("expected seccomp to block execve(/bin/true)"),
        }

        Ok(())
    }
}
