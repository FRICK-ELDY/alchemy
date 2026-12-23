//! Linux x86_64 向け自己サンドボックス（`setrlimit` + `PDEATHSIG` + Landlock + seccomp-bpf）。

use std::ffi::CString;
use std::io;
use std::os::unix::ffi::OsStrExt;
use std::path::Path;

use super::config::{SandboxConfig, SandboxError};

// Linux x86_64 Landlock syscall 番号（Linux 5.13+ ABI）。
const SYS_LANDLOCK_CREATE_RULESET: libc::c_long = 444;
const SYS_LANDLOCK_ADD_RULE: libc::c_long = 445;
const SYS_LANDLOCK_RESTRICT_SELF: libc::c_long = 446;

const LANDLOCK_RULE_PATH_BENEATH: u32 = 1;

// Landlock ABI v1 FS アクセスビットマスク。
const LANDLOCK_ACCESS_FS_EXECUTE: u64 = 1 << 0;
const LANDLOCK_ACCESS_FS_WRITE_FILE: u64 = 1 << 1;
const LANDLOCK_ACCESS_FS_READ_FILE: u64 = 1 << 2;
const LANDLOCK_ACCESS_FS_READ_DIR: u64 = 1 << 3;
const LANDLOCK_ACCESS_FS_REMOVE_DIR: u64 = 1 << 4;
const LANDLOCK_ACCESS_FS_REMOVE_FILE: u64 = 1 << 5;
const LANDLOCK_ACCESS_FS_MAKE_CHAR: u64 = 1 << 6;
const LANDLOCK_ACCESS_FS_MAKE_DIR: u64 = 1 << 7;
const LANDLOCK_ACCESS_FS_MAKE_REG: u64 = 1 << 8;
const LANDLOCK_ACCESS_FS_MAKE_SOCK: u64 = 1 << 9;
const LANDLOCK_ACCESS_FS_MAKE_FIFO: u64 = 1 << 10;
const LANDLOCK_ACCESS_FS_MAKE_BLOCK: u64 = 1 << 11;
const LANDLOCK_ACCESS_FS_MAKE_SYM: u64 = 1 << 12;

const LANDLOCK_HANDLED_FS_V1: u64 = LANDLOCK_ACCESS_FS_EXECUTE
    | LANDLOCK_ACCESS_FS_WRITE_FILE
    | LANDLOCK_ACCESS_FS_READ_FILE
    | LANDLOCK_ACCESS_FS_READ_DIR
    | LANDLOCK_ACCESS_FS_REMOVE_DIR
    | LANDLOCK_ACCESS_FS_REMOVE_FILE
    | LANDLOCK_ACCESS_FS_MAKE_CHAR
    | LANDLOCK_ACCESS_FS_MAKE_DIR
    | LANDLOCK_ACCESS_FS_MAKE_REG
    | LANDLOCK_ACCESS_FS_MAKE_SOCK
    | LANDLOCK_ACCESS_FS_MAKE_FIFO
    | LANDLOCK_ACCESS_FS_MAKE_BLOCK
    | LANDLOCK_ACCESS_FS_MAKE_SYM;

#[repr(C)]
struct LandlockRulesetAttr {
    handled_access_fs: u64,
}

#[repr(C, packed)]
struct LandlockPathBeneathAttr {
    allowed_access: u64,
    parent_fd: i32,
}

// seccomp-bpf 定数（Linux x86_64）。
const AUDIT_ARCH_X86_64: u32 = 0xC000_003E;
const SECCOMP_MODE_FILTER: libc::c_ulong = 2;
const SECCOMP_RET_KILL_PROCESS: u32 = 0x8000_0000;
const SECCOMP_RET_ALLOW: u32 = 0x7FFF_0000;
const SECCOMP_RET_ERRNO: u32 = 0x0005_0000;

const BPF_LD: u16 = 0x00;
const BPF_W: u16 = 0x00;
const BPF_ABS: u16 = 0x20;
const BPF_JMP: u16 = 0x05;
const BPF_JEQ: u16 = 0x10;
const BPF_K: u16 = 0x00;
const BPF_RET: u16 = 0x06;

// `struct seccomp_data` のフィールドオフセット。
const OFFSET_NR: u32 = 0;
const OFFSET_ARCH: u32 = 4;

// 遮断対象 syscall 番号（Linux x86_64）。
// `io_uring_*` は IORING_OP_SOCKET / IORING_OP_CONNECT によるネットワーク迂回を防ぐため必須遮断。
const BLOCKED_SYSCALLS: &[u32] = &[
    41,  // socket
    42,  // connect
    43,  // accept
    44,  // sendto
    45,  // recvfrom
    46,  // sendmsg
    47,  // recvmsg
    49,  // bind
    50,  // listen
    53,  // socketpair
    57,  // fork
    58,  // vfork
    59,  // execve
    101, // ptrace
    155, // pivot_root
    161, // chroot
    165, // mount
    166, // umount2
    175, // init_module
    288, // accept4
    304, // open_by_handle_at
    310, // process_vm_readv
    311, // process_vm_writev
    313, // finit_module
    321, // bpf
    322, // execveat
    323, // userfaultfd
    425, // io_uring_setup
    426, // io_uring_enter
    427, // io_uring_register
];

#[repr(C)]
#[derive(Clone, Copy)]
struct SockFilter {
    code: u16,
    jt: u8,
    jf: u8,
    k: u32,
}

#[repr(C)]
struct SockFprog {
    len: u16,
    filter: *const SockFilter,
}

pub fn apply_linux_sandbox(
    allowed_model_path: &Path,
    config: SandboxConfig,
) -> Result<(), SandboxError> {
    enable_parent_death_signal()?;
    apply_rlimits(config)?;
    enable_no_new_privs()?;
    apply_landlock(allowed_model_path)?;
    apply_seccomp()?;
    Ok(())
}

fn enable_parent_death_signal() -> Result<(), SandboxError> {
    // SAFETY: `PR_SET_PDEATHSIG` はシグナル番号（整数）を受け取るのみでポインタ参照しない。
    let rc = unsafe { libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGKILL, 0, 0, 0) };
    if rc != 0 {
        return Err(SandboxError(format!(
            "prctl(PR_SET_PDEATHSIG) failed: {}",
            io::Error::last_os_error()
        )));
    }
    Ok(())
}

fn apply_rlimits(config: SandboxConfig) -> Result<(), SandboxError> {
    if config.max_address_space_bytes == 0 {
        return Err(SandboxError(
            "max_address_space_bytes must be > 0".to_string(),
        ));
    }
    set_rlimit_clamped(libc::RLIMIT_CORE, 0, "RLIMIT_CORE")?;
    set_rlimit_clamped(libc::RLIMIT_FSIZE, 0, "RLIMIT_FSIZE")?;
    set_rlimit_clamped(libc::RLIMIT_NOFILE, config.max_open_files, "RLIMIT_NOFILE")?;
    set_rlimit_clamped(libc::RLIMIT_AS, config.max_address_space_bytes, "RLIMIT_AS")?;
    Ok(())
}

fn set_rlimit_clamped(
    resource: libc::__rlimit_resource_t,
    desired: u64,
    name: &str,
) -> Result<(), SandboxError> {
    let mut current = libc::rlimit {
        rlim_cur: 0,
        rlim_max: 0,
    };
    // SAFETY: `current` は初期化済みの有効な `libc::rlimit` への可変ポインタ。
    let get_rc = unsafe { libc::getrlimit(resource, &mut current) };
    if get_rc != 0 {
        return Err(SandboxError(format!(
            "getrlimit({name}) failed: {}",
            io::Error::last_os_error()
        )));
    }

    // 非特権プロセスがハードリミットを引き上げて EPERM にならないよう現行上限以下へクランプする。
    let clamped = desired.min(current.rlim_max);
    let lim = libc::rlimit {
        rlim_cur: clamped,
        rlim_max: clamped,
    };
    // SAFETY: `lim` は有効な初期化済み `libc::rlimit` であり、`setrlimit` は読み取るのみ。
    let rc = unsafe { libc::setrlimit(resource, &lim) };
    if rc != 0 {
        return Err(SandboxError(format!(
            "setrlimit({name}) failed: {}",
            io::Error::last_os_error()
        )));
    }
    Ok(())
}

fn enable_no_new_privs() -> Result<(), SandboxError> {
    // SAFETY: `PR_SET_NO_NEW_PRIVS` はポインタ引数を取らず、プロセス属性を設定するのみ。
    let rc = unsafe { libc::prctl(libc::PR_SET_NO_NEW_PRIVS, 1, 0, 0, 0) };
    if rc != 0 {
        return Err(SandboxError(format!(
            "prctl(PR_SET_NO_NEW_PRIVS) failed: {}",
            io::Error::last_os_error()
        )));
    }
    Ok(())
}

fn apply_landlock(allowed_model_path: &Path) -> Result<(), SandboxError> {
    let attr = LandlockRulesetAttr {
        handled_access_fs: LANDLOCK_HANDLED_FS_V1,
    };
    // SAFETY: `attr` は `#[repr(C)]` の有効な構造体であり、`size_of::<LandlockRulesetAttr>()` と一致する。
    let ruleset_fd = unsafe {
        libc::syscall(
            SYS_LANDLOCK_CREATE_RULESET,
            &attr as *const LandlockRulesetAttr,
            std::mem::size_of::<LandlockRulesetAttr>(),
            0u32,
        )
    };
    if ruleset_fd < 0 {
        return Err(SandboxError(format!(
            "landlock_create_ruleset failed: {}",
            io::Error::last_os_error()
        )));
    }
    let ruleset_fd = ruleset_fd as i32;

    let add_result = add_model_read_rule(ruleset_fd, allowed_model_path);
    if let Err(err) = add_result {
        // SAFETY: `ruleset_fd` は直前にカーネルから返された有効な FD。
        unsafe {
            libc::close(ruleset_fd);
        }
        return Err(err);
    }

    // SAFETY: `ruleset_fd` は有効な Landlock ルールセット FD。
    let restrict_rc = unsafe { libc::syscall(SYS_LANDLOCK_RESTRICT_SELF, ruleset_fd, 0u32) };
    // SAFETY: `ruleset_fd` を閉じる。
    unsafe {
        libc::close(ruleset_fd);
    }
    if restrict_rc != 0 {
        return Err(SandboxError(format!(
            "landlock_restrict_self failed: {}",
            io::Error::last_os_error()
        )));
    }

    Ok(())
}

fn add_model_read_rule(ruleset_fd: i32, allowed_model_path: &Path) -> Result<(), SandboxError> {
    let c_path = CString::new(allowed_model_path.as_os_str().as_bytes())
        .map_err(|_| SandboxError("model path contains interior NUL byte".to_string()))?;

    // SAFETY: `c_path` は NUL 終端済み C 文字列。`O_PATH | O_CLOEXEC | O_NOFOLLOW` でシンボリックリンク追従を禁止して開く。
    let path_fd = unsafe {
        libc::open(
            c_path.as_ptr(),
            libc::O_PATH | libc::O_CLOEXEC | libc::O_NOFOLLOW,
        )
    };
    if path_fd < 0 {
        return Err(SandboxError(format!(
            "failed to open model path for Landlock rule: {}",
            io::Error::last_os_error()
        )));
    }

    let path_beneath = LandlockPathBeneathAttr {
        allowed_access: LANDLOCK_ACCESS_FS_READ_FILE,
        parent_fd: path_fd,
    };

    // SAFETY: `ruleset_fd` と `path_beneath` は有効。カーネルは `path_beneath` を読み取るのみ。
    let rc = unsafe {
        libc::syscall(
            SYS_LANDLOCK_ADD_RULE,
            ruleset_fd,
            LANDLOCK_RULE_PATH_BENEATH,
            &path_beneath as *const LandlockPathBeneathAttr,
            0u32,
        )
    };
    // SAFETY: `path_fd` を閉じる。
    unsafe {
        libc::close(path_fd);
    }
    if rc != 0 {
        return Err(SandboxError(format!(
            "landlock_add_rule failed: {}",
            io::Error::last_os_error()
        )));
    }

    Ok(())
}

fn apply_seccomp() -> Result<(), SandboxError> {
    let mut filters = Vec::with_capacity(BLOCKED_SYSCALLS.len() + 6);

    // 1. アーキテクチャを x86_64 に固定（互換 ABI 経由の syscall 番号すり替えを防止）。
    filters.push(SockFilter {
        code: BPF_LD | BPF_W | BPF_ABS,
        jt: 0,
        jf: 0,
        k: OFFSET_ARCH,
    });
    filters.push(SockFilter {
        code: BPF_JMP | BPF_JEQ | BPF_K,
        jt: 1,
        jf: 0,
        k: AUDIT_ARCH_X86_64,
    });
    filters.push(SockFilter {
        code: BPF_RET | BPF_K,
        jt: 0,
        jf: 0,
        k: SECCOMP_RET_KILL_PROCESS,
    });

    // 2. syscall 番号をロード。
    filters.push(SockFilter {
        code: BPF_LD | BPF_W | BPF_ABS,
        jt: 0,
        jf: 0,
        k: OFFSET_NR,
    });

    // 3. 遮断対象 syscall は末尾の EPERM 返却命令へジャンプさせる。
    let remaining_after_checks = 1usize; // ALLOW 命令 1 つを飛び越えて EPERM へ
    for (idx, &nr) in BLOCKED_SYSCALLS.iter().enumerate() {
        let jump_to_deny = (BLOCKED_SYSCALLS.len() - 1 - idx) + remaining_after_checks;
        let jt = u8::try_from(jump_to_deny)
            .map_err(|_| SandboxError("seccomp filter jump offset overflow".to_string()))?;
        filters.push(SockFilter {
            code: BPF_JMP | BPF_JEQ | BPF_K,
            jt,
            jf: 0,
            k: nr,
        });
    }

    // 4. 既定許可 / 遮断時 EPERM。
    filters.push(SockFilter {
        code: BPF_RET | BPF_K,
        jt: 0,
        jf: 0,
        k: SECCOMP_RET_ALLOW,
    });
    filters.push(SockFilter {
        code: BPF_RET | BPF_K,
        jt: 0,
        jf: 0,
        k: SECCOMP_RET_ERRNO | (libc::EPERM as u32),
    });

    let prog_len = u16::try_from(filters.len())
        .map_err(|_| SandboxError("seccomp filter too large".to_string()))?;
    let prog = SockFprog {
        len: prog_len,
        filter: filters.as_ptr(),
    };

    // SAFETY: `prog` は有効な `SockFilter` 配列を指し、`prctl` 実行中に生存している。
    let rc = unsafe {
        libc::prctl(
            libc::PR_SET_SECCOMP,
            SECCOMP_MODE_FILTER,
            &prog as *const SockFprog,
            0,
            0,
        )
    };
    if rc != 0 {
        return Err(SandboxError(format!(
            "prctl(PR_SET_SECCOMP) failed: {}",
            io::Error::last_os_error()
        )));
    }
    Ok(())
}
