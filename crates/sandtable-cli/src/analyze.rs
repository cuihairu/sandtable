//! Analysis script execution surface (todo "data analysis surface" step ②,
//! 2026-10-27).
//!
//! Contract (scripts/scripting-design.md §5, the security authority):
//! CPython has no true sandbox, so safety rests on **process isolation and
//! execution policy**, not the language layer. This subcommand is the
//! explicit execution surface for the §5 table row "local author running
//! their own scripts (trusted default)", with three policies:
//! - Print the script path and content hash (SHA-256) before execution,
//!   leaving an execution audit trail;
//! - Data paths declared via `--data` are treated as read-only inputs: a
//!   content manifest is taken before and after execution, and any mismatch
//!   at the end fails the run — read-only means "detect + fail" (this host
//!   has no privilege for a real read-only mount; we do not impersonate
//!   language-level write protection);
//! - On timeout (default 600s) the whole process tree is killed (exit code
//!   124, the GNU timeout convention), leaving no orphans. Platform
//!   differences: unix uses a separate process group + killpg; windows uses
//!   a Job Object (kill-on-close) where TerminateJobObject covers all
//!   descendants — TerminateProcess only kills the direct child, and
//!   grandchild processes spawned by python would leak.
//!
//! Hard line (§5): this project does not run a hosted "run other people's
//! scripts" service; server / multi-tenant scenarios require the user to
//! set up their own container isolation. The script interpreter is an
//! external process (default python3); the CLI binary does not embed
//! CPython (§2 option C rejected).

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use anyhow::{bail, Context};

use crate::project::sha256_hex;

/// Timeout exit code (GNU timeout convention).
pub const EXIT_TIMEOUT: i32 = 124;

/// Recursively collect a content manifest of the data paths: absolute path
/// → SHA-256. Only regular files are collected; symbolic links are always
/// skipped (the link target may reach outside the declared paths; not
/// followed).
fn collect_manifest(data: &[PathBuf]) -> anyhow::Result<BTreeMap<PathBuf, String>> {
    let mut manifest = BTreeMap::new();
    for root in data {
        let root = root
            .canonicalize()
            .with_context(|| format!("只读数据路径不存在: {}", root.display()))?;
        collect_one(&root, &mut manifest)?;
    }
    Ok(manifest)
}

fn collect_one(path: &Path, manifest: &mut BTreeMap<PathBuf, String>) -> anyhow::Result<()> {
    let meta = std::fs::metadata(path).with_context(|| format!("读取 {} 失败", path.display()))?;
    if meta.is_file() {
        let bytes = std::fs::read(path).with_context(|| format!("读取 {} 失败", path.display()))?;
        manifest.insert(path.to_path_buf(), sha256_hex(&bytes));
        return Ok(());
    }
    if !meta.is_dir() {
        bail!("只读数据路径既非文件也非目录: {}", path.display());
    }
    let mut entries: Vec<_> = std::fs::read_dir(path)
        .with_context(|| format!("遍历 {} 失败", path.display()))?
        .collect::<Result<_, _>>()
        .with_context(|| format!("遍历 {} 失败", path.display()))?;
    entries.sort_by_key(|e| e.file_name());
    for e in entries {
        // Skip symbolic links: the target may lie outside the declared
        // paths; not followed, not hashed
        if e.file_type()
            .with_context(|| format!("读取 {} 类型失败", e.path().display()))?
            .is_symlink()
        {
            continue;
        }
        collect_one(&e.path(), manifest)?;
    }
    Ok(())
}

fn find_python() -> anyhow::Result<PathBuf> {
    for cand in ["python3", "python"] {
        if Command::new(cand).arg("--version").output().is_ok() {
            return Ok(PathBuf::from(cand));
        }
    }
    bail!("未找到 python3 / python 解释器,请用 --python 指定")
}

/// Process-tree carrier (I-028): unix = separate process group; windows =
/// Job Object whose handle lives with the carrier and is closed on timeout
/// termination (kill-on-close backstop).
struct GroupChild {
    child: std::process::Child,
    #[cfg(windows)]
    job: windows_sys::Win32::Foundation::HANDLE,
}

impl GroupChild {
    fn try_wait(&mut self) -> std::io::Result<Option<std::process::ExitStatus>> {
        self.child.try_wait()
    }

    fn wait(&mut self) -> std::io::Result<std::process::ExitStatus> {
        self.child.wait()
    }
}

#[cfg(unix)]
fn spawn_in_group(command: &mut Command) -> std::io::Result<GroupChild> {
    use std::os::unix::process::CommandExt;
    // Separate process group: a timeout kills the whole group, leaving no
    // orphaned python children
    command.process_group(0);
    Ok(GroupChild {
        child: command.spawn()?,
    })
}

#[cfg(windows)]
fn spawn_in_group(command: &mut Command) -> std::io::Result<GroupChild> {
    use std::os::windows::io::AsRawHandle;
    use windows_sys::Win32::Foundation::CloseHandle;
    use windows_sys::Win32::System::JobObjects::{
        AssignProcessToJobObject, CreateJobObjectW, JobObjectExtendedLimitInformation,
        SetInformationJobObject, JOBOBJECT_EXTENDED_LIMIT_INFORMATION,
        JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
    };

    let child = command.spawn()?;
    let job = unsafe { CreateJobObjectW(std::ptr::null(), std::ptr::null()) };
    if job.is_null() {
        let mut child = child;
        let _ = child.kill();
        return Err(std::io::Error::last_os_error());
    }
    // kill-on-close: any abnormal exit of the process or handle backstops
    // with whole-tree termination (the windows-sys struct is Clone/Copy
    // only, so zero-value construction goes through mem::zeroed; all fields
    // are integers/pointers, so zero initialization is valid)
    let mut info: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = unsafe { std::mem::zeroed() };
    info.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
    let ok = unsafe {
        SetInformationJobObject(
            job,
            JobObjectExtendedLimitInformation,
            &info as *const _ as *const core::ffi::c_void,
            std::mem::size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
        ) != 0
            && AssignProcessToJobObject(job, child.as_raw_handle() as _) != 0
    };
    if !ok {
        let mut child = child;
        let _ = child.kill();
        unsafe { CloseHandle(job) };
        return Err(std::io::Error::last_os_error());
    }
    Ok(GroupChild { child, job })
}

#[cfg(unix)]
fn kill_group(g: &mut GroupChild) {
    // Negative pid = kill the whole process group; SIGKILL needs no process
    // cooperation
    unsafe {
        libc::kill(-(g.child.id() as i32), libc::SIGKILL);
    }
    let _ = g.child.kill();
}

#[cfg(windows)]
fn kill_group(g: &mut GroupChild) {
    // Job termination covers all descendants: the direct child may already
    // have exited while grandchildren still run; TerminateProcess
    // (child.kill) only kills the former and leaves stragglers
    use windows_sys::Win32::Foundation::CloseHandle;
    use windows_sys::Win32::System::JobObjects::TerminateJobObject;
    unsafe {
        TerminateJobObject(g.job, 1);
        CloseHandle(g.job);
    }
    let _ = g.child.kill();
}

/// Execute the analysis script, returning the child's exit code (timeout
/// returns [`EXIT_TIMEOUT`]).
pub fn run(
    script: &Path,
    data: &[PathBuf],
    timeout_secs: u64,
    python: Option<&Path>,
    script_args: &[String],
) -> anyhow::Result<i32> {
    if !script.is_file() {
        bail!("分析脚本不存在: {}", script.display());
    }
    let bytes = std::fs::read(script).with_context(|| format!("读 {} 失败", script.display()))?;

    // Execution policy header (§5 rule ②): path + content hash hit stdout
    // before anything is touched
    println!("分析脚本: {}", script.display());
    println!("内容哈希(SHA-256): {}", sha256_hex(&bytes));
    for p in data {
        println!("只读数据路径: {}", p.display());
    }

    let before = collect_manifest(data)?;

    let interp = match python {
        Some(p) => p.to_path_buf(),
        None => find_python()?,
    };
    println!("解释器: {}", interp.display());
    println!("超时: {timeout_secs}s");
    println!("---");

    let mut cmd = Command::new(&interp);
    cmd.arg(script).args(script_args);
    cmd.env("SANDTABLE_ANALYZE_SCRIPT", script);
    if !data.is_empty() {
        // join_paths joins and escapes with the platform separator; the
        // script side splits with the matching API
        cmd.env("SANDTABLE_ANALYZE_DATA", std::env::join_paths(data)?);
    }
    cmd.env("SANDTABLE_ANALYZE_TIMEOUT", timeout_secs.to_string());
    cmd.stdin(Stdio::inherit())
        .stdout(Stdio::inherit())
        .stderr(Stdio::inherit());

    let mut child: GroupChild =
        spawn_in_group(&mut cmd).with_context(|| format!("启动 {} 失败", interp.display()))?;

    let deadline = Instant::now() + Duration::from_secs(timeout_secs);
    let status = loop {
        match child.try_wait().context("等待子进程失败")? {
            Some(s) => break s,
            None => {
                if Instant::now() >= deadline {
                    kill_group(&mut child);
                    let _ = child.wait();
                    eprintln!("分析脚本超时({timeout_secs}s),已终止进程组");
                    return Ok(EXIT_TIMEOUT);
                }
                std::thread::sleep(Duration::from_millis(50));
            }
        }
    };

    // Read-only contract: the post-execution manifest must match the
    // pre-execution one file by file (content / additions / deletions)
    let after = collect_manifest(data)?;
    if before != after {
        let mut diffs: Vec<String> = Vec::new();
        for (k, v) in &before {
            match after.get(k) {
                None => diffs.push(format!("  删除 {}", k.display())),
                Some(a) if a != v => diffs.push(format!("  修改 {}", k.display())),
                Some(_) => {}
            }
        }
        for k in after.keys() {
            if !before.contains_key(k) {
                diffs.push(format!("  新增 {}", k.display()));
            }
        }
        bail!(
            "只读数据路径在执行中被改动(违反 analyze 只读口径):\n{}",
            diffs.join("\n")
        );
    }

    Ok(status.code().unwrap_or(1))
}
