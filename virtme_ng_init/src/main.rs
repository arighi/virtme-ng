// SPDX-License-Identifier: GPL-3.0

//! virtme-ng-init
//!
//! This program serves as an extremely lightweight init process for `virtme-ng` in order to speed
//! up boot time.
//!
//! Its primary purpose is to perform any necessary initialization in the virtualized environment,
//! such as mounting filesystems, starting essential services, and configuring the system before
//! handing over control to the main user-space processes (typicall a shell session).
//!
//! Author: Andrea Righi <andrea.righi@canonical.com>

use base64::engine::Engine as _;
use base64::engine::general_purpose::STANDARD as BASE64;

use nix::fcntl::{OFlag, open};
use nix::libc;
use nix::sys::reboot;
use nix::sys::stat::Mode;
use nix::sys::utsname::uname;
use nix::sys::wait::wait;
use nix::unistd::sethostname;
use nix::unistd::{AccessFlags, access};
use std::env;
use std::fs::{File, OpenOptions};
use std::io::{self, BufRead, BufReader, BufWriter, Write};
use std::os::fd::{AsRawFd, IntoRawFd, OwnedFd};
use std::os::unix::fs::PermissionsExt;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio, exit, id};
use std::thread;
use std::time::{Duration, Instant};

#[macro_use]
mod utils;

#[cfg(test)]
mod test;

struct MountInfo {
    source: &'static str,
    target: &'static str,
    fs_type: &'static str,
    flags: usize,
    fsdata: &'static str,
}

const KERNEL_MOUNTS: &[MountInfo] = &[
    MountInfo {
        source: "proc",
        target: "/proc",
        fs_type: "proc",
        flags: (libc::MS_NOSUID | libc::MS_NOEXEC | libc::MS_NODEV) as usize,
        fsdata: "",
    },
    MountInfo {
        source: "sys",
        target: "/sys",
        fs_type: "sysfs",
        flags: (libc::MS_NOSUID | libc::MS_NOEXEC | libc::MS_NODEV) as usize,
        fsdata: "",
    },
    MountInfo {
        source: "run",
        target: "/run",
        fs_type: "tmpfs",
        flags: 0,
        fsdata: "mode=0755",
    },
    MountInfo {
        source: "devtmpfs",
        target: "/dev",
        fs_type: "devtmpfs",
        flags: (libc::MS_NOSUID | libc::MS_NOEXEC) as usize,
        fsdata: "",
    },
    MountInfo {
        source: "configfs",
        target: "/sys/kernel/config",
        fs_type: "configfs",
        flags: 0,
        fsdata: "",
    },
    MountInfo {
        source: "debugfs",
        target: "/sys/kernel/debug",
        fs_type: "debugfs",
        flags: 0,
        fsdata: "",
    },
    MountInfo {
        source: "tracefs",
        target: "/sys/kernel/tracing",
        fs_type: "tracefs",
        flags: 0,
        fsdata: "",
    },
    MountInfo {
        source: "securityfs",
        target: "/sys/kernel/security",
        fs_type: "securityfs",
        flags: 0,
        fsdata: "",
    },
];

const SYSTEM_MOUNTS: &[MountInfo] = &[
    MountInfo {
        source: "devpts",
        target: "/dev/pts",
        fs_type: "devpts",
        flags: (libc::MS_NOSUID | libc::MS_NOEXEC) as usize,
        fsdata: "",
    },
    MountInfo {
        source: "tmpfs",
        target: "/dev/shm",
        fs_type: "tmpfs",
        flags: (libc::MS_NOSUID | libc::MS_NODEV) as usize,
        fsdata: "",
    },
    MountInfo {
        source: "tmpfs",
        target: "/var/log",
        fs_type: "tmpfs",
        flags: (libc::MS_NOSUID | libc::MS_NODEV) as usize,
        fsdata: "",
    },
    MountInfo {
        source: "tmpfs",
        target: "/var/tmp",
        fs_type: "tmpfs",
        flags: (libc::MS_NOSUID | libc::MS_NODEV) as usize,
        fsdata: "",
    },
    MountInfo {
        source: "tmpfs",
        target: "/var/spool/rsyslog",
        fs_type: "tmpfs",
        flags: (libc::MS_NOSUID | libc::MS_NODEV) as usize,
        fsdata: "",
    },
    MountInfo {
        source: "tmpfs",
        target: "/var/lib/portables",
        fs_type: "tmpfs",
        flags: (libc::MS_NOSUID | libc::MS_NODEV) as usize,
        fsdata: "",
    },
    MountInfo {
        source: "tmpfs",
        target: "/var/lib/machines",
        fs_type: "tmpfs",
        flags: (libc::MS_NOSUID | libc::MS_NODEV) as usize,
        fsdata: "",
    },
    MountInfo {
        source: "tmpfs",
        target: "/var/lib/private",
        fs_type: "tmpfs",
        flags: (libc::MS_NOSUID | libc::MS_NODEV) as usize,
        fsdata: "",
    },
    MountInfo {
        source: "tmpfs",
        target: "/var/lib/sudo",
        fs_type: "tmpfs",
        flags: (libc::MS_NOSUID | libc::MS_NODEV) as usize,
        fsdata: "",
    },
    MountInfo {
        source: "tmpfs",
        target: "/var/lib/apt",
        fs_type: "tmpfs",
        flags: (libc::MS_NOSUID | libc::MS_NODEV) as usize,
        fsdata: "",
    },
    MountInfo {
        source: "tmpfs",
        target: "/var/cache",
        fs_type: "tmpfs",
        flags: (libc::MS_NOSUID | libc::MS_NODEV) as usize,
        fsdata: "",
    },
    MountInfo {
        source: "tmpfs",
        target: "/var/lib/snapd/cookie",
        fs_type: "tmpfs",
        flags: (libc::MS_NOSUID | libc::MS_NODEV) as usize,
        fsdata: "",
    },
];

const USER_SCRIPT: &str = "/run/tmp/.virtme-script";

fn poweroff() {
    unsafe {
        libc::sync();
    }
    match reboot::reboot(reboot::RebootMode::RB_POWER_OFF) {
        Ok(_) => exit(0),
        Err(err) => {
            log!("error powering off: {}", err);
            exit(1);
        }
    }
}

fn wait_for_child(child: i32) -> Option<i32> {
    loop {
        match wait() {
            Ok(status) => {
                if status.pid().is_some_and(|p| p.as_raw() == child) {
                    use nix::sys::wait::WaitStatus;
                    match status {
                        WaitStatus::Exited(_, code) => return Some(code),
                        WaitStatus::Signaled(_, _, _) => return None,
                        _ => return None,
                    }
                }
            }
            Err(nix::errno::Errno::EINTR) => continue,
            Err(err) => {
                log!("error waiting for child process: {}", err);
                return None;
            }
        }
    }
}

fn configure_environment() {
    let defaults = "/run/current-system/sw/bin:/bin:/sbin:/usr/bin:/usr/sbin:/usr/local/bin";
    let path = match env::var("PATH") {
        Ok(path) if !path.is_empty() => format!("{path}:{defaults}"),
        _ => defaults.to_string(),
    };
    // SAFETY: called at the very beginning of main(), before any other thread is spawned.
    unsafe { env::set_var("PATH", path) };
}

fn get_kernel_version(show_machine: bool) -> String {
    let utsname = match uname() {
        Ok(utsname) => utsname,
        Err(_) => return "None".to_string(),
    };
    let release = utsname.release().to_string_lossy();
    if show_machine {
        let machine = utsname.machine().to_string_lossy();
        format!("{release} {machine}")
    } else {
        release.into_owned()
    }
}

fn get_legacy_active_console() -> Option<String> {
    // See Documentation/filesystems/proc.rst for /proc/consoles documentation.
    match File::open("/proc/consoles") {
        Ok(file) => {
            let reader = BufReader::new(file);

            for line in reader.lines().map_while(Result::ok) {
                if line.chars().nth(27) == Some('C') {
                    let console = line.split(' ').next()?;
                    return Some(format!("/dev/{console}"));
                }
            }
            None
        }
        Err(error) => {
            log!("failed to open /proc/consoles: {}", error);
            None
        }
    }
}

fn get_active_console() -> Option<String> {
    if let Ok(console) = env::var("virtme_console") {
        Some(format!("/dev/{console}"))
    } else {
        get_legacy_active_console()
    }
}

fn configure_limits() {
    if let Ok(nr_open) = env::var("nr_open")
        && let Ok(mut file) = OpenOptions::new().write(true).open("/proc/sys/fs/nr_open")
    {
        file.write_all(nr_open.as_bytes())
            .expect("Failed to write nr_open");
    }
}

fn configure_hostname() {
    if let Ok(hostname) = env::var("virtme_hostname") {
        log!("Setting hostname to {hostname}...");
        if let Err(err) = sethostname(&hostname) {
            log!(
                "sethostname failed ({}), trying /proc/sys/kernel/hostname",
                err
            );
            if let Err(e) = std::fs::write("/proc/sys/kernel/hostname", hostname.as_bytes()) {
                log!("failed to set hostname via /proc: {}", e);
            }
        }
    } else {
        log!("virtme_hostname is not defined");
    }
}

fn run_systemd_tmpfiles() {
    if env::var("virtme_no_tmpfiles").as_deref() == Ok("1") {
        log!("systemd-tmpfiles disabled; skipping tmpfiles setup");
        // The /tmp overlay starts with mode 0755; tmpfiles normally fixes it.
        if let Err(err) = std::fs::set_permissions("/tmp", std::fs::Permissions::from_mode(0o1777))
        {
            log!("failed to set /tmp permissions: {}", err);
        }
        return;
    }

    if id() != 1 {
        return;
    }
    if !Path::new("/etc/systemd").exists() {
        return;
    }
    log!("running systemd-tmpfiles");
    let args: &[&str] = &[
        "--create",
        "--boot",
        "--exclude-prefix=/dev",
        "--exclude-prefix=/root",
    ];
    utils::run_cmd("systemd-tmpfiles", args);
}

fn generate_fstab() -> io::Result<()> {
    utils::create_file("/run/tmp/fstab", 0o0664, "").ok();
    utils::create_file("/etc/fstab", 0o0664, "").ok();
    utils::do_mount(
        "/run/tmp/fstab",
        "/etc/fstab",
        "",
        libc::MS_BIND as usize,
        "",
    );
    Ok(())
}

fn generate_shadow() -> io::Result<()> {
    utils::create_file("/run/tmp/shadow", 0o0644, "").ok();

    let input_file = File::open("/etc/passwd")?;
    let output_file = File::create("/run/tmp/shadow")?;

    let reader = BufReader::new(input_file);
    let mut writer = BufWriter::new(output_file);

    let empty_passwords = env::var("virtme_empty_passwords").unwrap_or(0.to_string());
    let value = if empty_passwords == "1" { "" } else { "!" };

    for line in reader.lines() {
        if let Some((username, _)) = line?.split_once(':') {
            writeln!(writer, "{username}:{value}:::::::")?;
        }
    }
    utils::do_mount(
        "/run/tmp/shadow",
        "/etc/shadow",
        "",
        libc::MS_BIND as usize,
        "",
    );

    Ok(())
}

fn generate_sudoers() -> io::Result<()> {
    let fname = "/run/tmp/sudoers";
    let mut content = String::new();
    content += "root ALL = (ALL) NOPASSWD: ALL\n";
    if let Ok(user) = env::var("virtme_user") {
        content += &format!("{user} ALL = (ALL) NOPASSWD: ALL\n");
    }

    let sudoers_d = Path::new("/etc/sudoers.d");
    let sudoers = Path::new("/etc/sudoers");

    // Check if /etc/sudoers is readable by current user (as the VM runs unprivileged)
    // and includes /etc/sudoers.d
    let sudoers_includes_d = std::fs::read_to_string(sudoers)
        .map(|content| {
            content
                .split("\n")
                .any(|line| line == "@includedir /etc/sudoers.d")
        })
        .unwrap_or(false);

    // Check if the contents of /etc/sudoers.d are readable by current user
    let sudoers_d_readable = std::fs::read_dir(sudoers_d)
        .map(|mut entries| {
            entries.all(|entry| {
                entry
                    .map(|e| e.path())
                    .and_then(|p| access(&p, AccessFlags::R_OK).map_err(Into::into))
                    .is_ok()
            })
        })
        .unwrap_or(false);

    // If /etc/sudoers.d is usable, then create a drop-in instead of overwriting sudoers
    let path = if sudoers_includes_d && sudoers_d_readable {
        &sudoers_d.join("99-virtme")
    } else {
        // Only set a conservative default $PATH if we are writing a full sudoers
        // (if not, we assume it is already configured as intended)
        content += "Defaults secure_path=\"/usr/sbin:/usr/bin:/sbin:/bin\"\n";
        sudoers
    };
    if !path.exists() {
        utils::create_file(path.to_str().unwrap(), 0o0440, "").unwrap_or(());
    }
    utils::create_file(fname, 0o0440, &content).ok();
    utils::do_mount(
        fname,
        path.to_str().unwrap(),
        "",
        libc::MS_BIND as usize,
        "",
    );
    Ok(())
}

// The /etc/lvm is usually only read/write by root. In order to allow commands like pvcreate to be
// run on rootless users just create a dummy directory and bind mount it in the same place.
fn generate_lvm() -> io::Result<()> {
    utils::do_mkdir("/run/tmp/lvm");
    utils::do_mount("/run/tmp/lvm", "/etc/lvm/", "", libc::MS_BIND as usize, "");

    // Create a default lvm.conf file if --systemd was specified
    if id() != 1 && utils::cmd_exists("lvmconfig", &["--version"]) {
        log!("Creating a default lvm.conf file");
        let args: &[&str] = &["--type", "default", "--file", "/etc/lvm/lvm.conf"];
        utils::run_cmd("lvmconfig", args);
    }

    Ok(())
}

fn generate_hosts() -> io::Result<()> {
    if let Ok(hostname) = env::var("virtme_hostname") {
        if Path::new("/etc/hosts").exists() {
            std::fs::copy("/etc/hosts", "/run/tmp/hosts")?;
        } else {
            utils::create_file("/etc/hosts", 0o0644, "")?;
        }
        let mut h = OpenOptions::new()
            .append(true)
            .create(true)
            .open("/run/tmp/hosts")?;
        writeln!(h, "\n127.0.0.1 {hostname}\n::1 {hostname}")?;
        utils::do_mount(
            "/run/tmp/hosts",
            "/etc/hosts",
            "",
            libc::MS_BIND as usize,
            "",
        );
    }
    Ok(())
}

fn override_system_files() {
    generate_fstab().ok();
    generate_shadow().ok();
    generate_sudoers().ok();
    generate_hosts().ok();
    generate_lvm().ok();
}

fn can_run_busybox(path: &str) -> bool {
    let status = Command::new(path)
        .arg("true")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status();
    matches!(status, Ok(status) if status.success())
}

fn find_busybox() -> Option<String> {
    if let Ok(path) = env::var("virtme_busybox")
        && can_run_busybox(&path)
    {
        return Some(path);
    }

    let binaries = ["busybox-static", "busybox"];
    for bin in binaries {
        if can_run_busybox(bin) {
            return Some(bin.to_string());
        }
    }
    None
}

fn set_cwd() {
    if let Ok(dir) = env::var("virtme_chdir")
        && let Err(err) = env::set_current_dir(dir)
    {
        log!("error changing directory: {}", err);
    }
}

fn symlink_fds() {
    let fd_links = [
        ("/proc/self/fd", "/dev/fd"),
        ("/proc/self/fd/0", "/dev/stdin"),
        ("/proc/self/fd/1", "/dev/stdout"),
        ("/proc/self/fd/2", "/dev/stderr"),
    ];

    // Install /proc/self/fd symlinks into /dev if not already present.
    for (src, dst) in &fd_links {
        if !Path::new(dst).exists() {
            utils::do_symlink(src, dst);
        }
    }
}

// Symlinks under /run that must survive the tmpfs mount on /run. On NixOS the whole userland is
// reached through /run/current-system, so losing it breaks PATH, the login shell, etc.
const PRESERVED_RUN_SYMLINKS: &[&str] = &["/run/current-system", "/run/booted-system"];

fn save_run_symlinks() -> Vec<(&'static str, PathBuf)> {
    PRESERVED_RUN_SYMLINKS
        .iter()
        .filter_map(|link| std::fs::read_link(link).ok().map(|target| (*link, target)))
        .collect()
}

fn restore_run_symlinks(links: &[(&'static str, PathBuf)]) {
    for (link, target) in links {
        if let Err(e) = std::os::unix::fs::symlink(target, link) {
            log!("WARNING: failed to restore symlink {link}: {e}");
        }
    }
}

fn mount_kernel_filesystems() {
    for mount_info in KERNEL_MOUNTS {
        // In the case where a rootfs is specified when launching virtme-ng, it
        // mounts /run and /run/virtme/guesttools prior to executing
        // virtme-ng-init. We do not want to re-mount /run, as we will lose
        // access to guesttools, which is required for network setup.
        //
        // Note, get_test_tools_dir() relies on /proc, so that must be mounted
        // prior to /run.

        if (mount_info.target == "/proc" || mount_info.target == "/sys") && id() != 1 {
            continue;
        }

        // The initramfs may have already mounted it.
        if mount_info.target == "/proc" && utils::is_procfs("/proc") {
            continue;
        }

        // The fresh tmpfs hides anything the rootfs kept under /run; save the
        // symlinks the guest userland depends on so they can be restored after.
        let mut saved_run_symlinks = Vec::new();
        if mount_info.target == "/run" {
            if id() != 1 {
                // systemd is the current init, skip mounting /run
                continue;
            }
            if let Some(guest_tools_dir) = get_guest_tools_dir()
                && guest_tools_dir.starts_with("/run")
            {
                log!("/run previously mounted, skipping");
                continue;
            }
            saved_run_symlinks = save_run_symlinks();
        }
        utils::do_mount(
            mount_info.source,
            mount_info.target,
            mount_info.fs_type,
            mount_info.flags,
            mount_info.fsdata,
        );
        if mount_info.target == "/run" {
            restore_run_symlinks(&saved_run_symlinks);
        }
    }
}

fn mount_cgroupfs() {
    if id() != 1 {
        // systemd is the current init, skip mounting cgroup
        return;
    }
    // If SYSTEMD_CGROUP_ENABLE_LEGACY_FORCE=1 is passed we can mimic systemd's behavior and mount
    // the legacy cgroup v1 layout.
    let cmdline = std::fs::read_to_string("/proc/cmdline").unwrap();
    if cmdline.contains("SYSTEMD_CGROUP_ENABLE_LEGACY_FORCE=1") {
        utils::do_mount("cgroup", "/sys/fs/cgroup", "tmpfs", 0, "");
        let subsystems = vec!["cpu", "cpuacct", "blkio", "memory", "devices", "pids"];
        for subsys in &subsystems {
            let target = format!("/sys/fs/cgroup/{subsys}");
            utils::do_mkdir(&target);
            // Don't treat failure as critical here, since the kernel may not
            // support all the legacy cgroups.
            utils::do_mount(subsys, &target, "cgroup", 0, subsys);
        }
    } else {
        utils::do_mount("cgroup2", "/sys/fs/cgroup", "cgroup2", 0, "");
    }
}

fn mount_virtme_overlays() {
    utils::do_mkdir("/run/tmp/");
    for (key, path) in env::vars() {
        if key.starts_with("virtme_rw_overlay") {
            let dir = &format!("/run/tmp/{key}");
            let upperdir = &format!("{dir}/upper");
            let workdir = &format!("{dir}/work");
            let mnt_opts =
                &format!("xino=off,lowerdir={path},upperdir={upperdir},workdir={workdir}");
            utils::do_mkdir(dir);
            utils::do_mkdir(upperdir);
            utils::do_mkdir(workdir);
            let result = utils::do_mount_check(&key, &path, "overlay", 0, mnt_opts);
            if result.is_err() {
                // Old kernels don't support xino=on|off, re-try without this option.
                let mnt_opts = &format!("lowerdir={path},upperdir={upperdir},workdir={workdir}");
                utils::do_mount(&key, &path, "overlay", 0, mnt_opts);
            }
        }
    }
}

fn mount_hostfs(source: &str, target: &str, fstype: &str, access: &str) {
    match fstype {
        "virtiofs" => utils::do_mount(source, target, "virtiofs", 0, access),
        "9p" => {
            utils::do_mount(
                source,
                target,
                "9p",
                0,
                "version=9p2000.L,trans=virtio,access=any,msize=524288",
            );
        }
        _ => log!("unsupported hostfs type: {fstype}"),
    }
}

fn mount_virtme_initmounts() {
    for (key, path) in env::vars() {
        if let Some(suffix) = key.strip_prefix("virtme_initmount") {
            // Ignore per-mount metadata variables such as virtme_initmount0_fstype.
            if !suffix.chars().all(|c| c.is_ascii_digit()) {
                continue;
            }

            let fstype_key = format!("{key}_fstype");
            let access_key = format!("{key}_access");
            let fstype = env::var(fstype_key).unwrap_or_else(|_| "9p".to_string());
            let access = env::var(access_key).unwrap_or_else(|_| "rw".to_string());

            // The guest path might be nested in directories that don't exist
            // in the guest, so create all of them, like virtme-init does.
            utils::do_mkdir_recursive(&path);
            mount_hostfs(&key.replace('_', "."), &path, &fstype, &access);
        }
    }
}

fn mount_kernel_modules() {
    let kver = get_kernel_version(false);
    let mod_dir = format!("/lib/modules/{kver}");

    // Make sure to always have /lib/modules, otherwise we won't be able to configure kmod support
    // properly (this can happen in some container environments, such as docker).
    if !Path::new(&mod_dir).exists() {
        utils::do_mkdir("/lib/modules");
    }

    if env::var("virtme_root_mods").is_ok() {
        // /lib/modules is already set up.
    } else if let Ok(dir) = env::var("virtme_link_mods") {
        utils::do_mount("none", "/lib/modules/", "tmpfs", 0, "");
        utils::do_symlink(&dir, &mod_dir);
    } else if Path::new(&mod_dir).exists() {
        // We have mismatched modules. Mask them off.
        utils::do_mount("disallow_kmod", &mod_dir, "tmpfs", 0, "ro,mode=0000");
    }
}

fn mount_sys_filesystems() {
    utils::do_mkdir("/dev/pts");
    utils::do_mkdir("/dev/shm");
    utils::do_mkdir("/run/dbus");

    for mount_info in SYSTEM_MOUNTS {
        utils::do_mount(
            mount_info.source,
            mount_info.target,
            mount_info.fs_type,
            mount_info.flags,
            mount_info.fsdata,
        );
    }
}

fn fix_dpkg_locks() {
    if !Path::new("/var/lib/dpkg").exists() {
        return;
    }
    let lock_files = [
        "/var/lib/dpkg/lock",
        "/var/lib/dpkg/lock-frontend",
        "/var/lib/dpkg/triggers/Lock",
    ];
    for path in lock_files {
        let fname = Path::new(path)
            .file_name()
            .and_then(|name| name.to_str())
            .unwrap_or("");
        if fname.is_empty() {
            continue;
        }
        let src_file = format!("/run/tmp/{fname}");
        utils::create_file(&src_file, 0o0640, "").ok();
        utils::do_mount(&src_file, path, "", libc::MS_BIND as usize, "");
    }
}

fn fix_packaging_files() {
    fix_dpkg_locks();
}

fn disable_uevent_helper() {
    let uevent_helper_path = "/sys/kernel/uevent_helper";

    if Path::new(uevent_helper_path).exists() {
        // This kills boot performance.
        log!("you have CONFIG_UEVENT_HELPER on; turn it off");
        let mut file = OpenOptions::new().write(true).open(uevent_helper_path).ok();
        match &mut file {
            Some(file) => {
                write!(file, "").ok();
            }
            None => {
                log!("error opening {}", uevent_helper_path);
            }
        }
    }
}

fn find_udevd() -> Option<PathBuf> {
    let static_candidates = [
        PathBuf::from("/usr/lib/systemd/systemd-udevd"),
        PathBuf::from("/lib/systemd/systemd-udevd"),
    ];
    let path = env::var("PATH").unwrap_or_else(|_| String::new());
    let path_candidates = path.split(':').map(|dir| Path::new(dir).join("udevd"));

    static_candidates
        .into_iter()
        .chain(path_candidates)
        .find(|path| path.exists())
}

fn run_udevd() -> Option<thread::JoinHandle<()>> {
    let udevd_path = if env::var("virtme_no_udev").as_deref() == Ok("1") {
        None
    } else {
        find_udevd()
    };
    if let Some(udevd_path) = udevd_path {
        let handle = thread::spawn(move || {
            disable_uevent_helper();
            let args: &[&str] = &["--daemon"];
            utils::run_cmd(udevd_path, args);
            log!("triggering udev coldplug");
            utils::run_cmd("udevadm", &["trigger", "--type=subsystems", "--action=add"]);
            utils::run_cmd("udevadm", &["trigger", "--type=devices", "--action=add"]);
            log!("waiting for udev to settle");
            utils::run_cmd("udevadm", &["settle", "--timeout=300"]);
            log!("udev is done");
        });
        Some(handle)
    } else {
        log!("udev disabled or udevd not found; skipping udev");
        // SAFETY: The only other thread that may be running is the vsock proxy
        // (see setup_socat_console()), which doesn't read the environment itself:
        // it only spawns socat, and std serializes Command::spawn() with
        // set_var()/remove_var() via its internal environment lock.
        unsafe { env::set_var("virtme_no_udev", "1") };
        create_virtio_port_links();
        create_disk_links();
        None
    }
}

// Without udev nothing creates the /dev/virtio-ports/<name> links that the
// script I/O relies on, so do what udev's default rule does:
// SUBSYSTEM=="virtio-ports", KERNEL=="vport*", ATTR{name}=="?*", SYMLINK+="virtio-ports/$attr{name}"
fn create_virtio_port_links() {
    let Ok(entries) = std::fs::read_dir("/sys/class/virtio-ports") else {
        return;
    };
    for entry in entries.flatten() {
        let port = entry.file_name().to_string_lossy().into_owned();
        if !port.starts_with("vport") {
            continue;
        }
        let Ok(name) = std::fs::read_to_string(entry.path().join("name")) else {
            continue;
        };
        let name = name.trim();
        if name.is_empty() {
            continue;
        }
        utils::do_mkdir("/dev/virtio-ports");
        let dst = format!("/dev/virtio-ports/{name}");
        // Repeated scans must tolerate links created by earlier passes.
        match std::os::unix::fs::symlink(format!("../{port}"), &dst) {
            Ok(()) => (),
            Err(err) if err.kind() == io::ErrorKind::AlreadyExists => (),
            Err(err) => log!("failed to create symlink {}: {}", dst, err),
        }
    }
}

// Call ready() every 50 ms until it returns true or the timeout has passed.
// Return whether it did.
fn wait_until(timeout: Duration, mut ready: impl FnMut() -> bool) -> bool {
    let deadline = Instant::now() + timeout;
    loop {
        if ready() {
            return true;
        }
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            return false;
        }
        thread::sleep(remaining.min(Duration::from_millis(50)));
    }
}

// Ports and their name attributes arrive asynchronously. Without udev,
// rescan until all script channels are ready, including the exit status.
fn wait_for_virtio_ports() {
    // Retain the legacy channel set when used with an older host.
    let ports = env::var("virtme_script_ports").unwrap_or_else(|_| {
        "virtme.stdin,virtme.stdout,virtme.stderr,virtme.dev_stdout,virtme.dev_stderr,virtme.ret"
            .to_string()
    });
    let ports: Vec<_> = ports.split(',').filter(|name| !name.is_empty()).collect();
    wait_until(Duration::from_secs(5), || {
        if ports
            .iter()
            .all(|name| Path::new("/dev/virtio-ports").join(name).exists())
        {
            return true;
        }
        create_virtio_port_links();
        false
    });
}

// Sanitize an ID like udev: trim and squeeze whitespace into "_", then
// replace characters that are not allowed in symlink names.
fn udev_id(id: &str) -> String {
    id.split_whitespace()
        .collect::<Vec<_>>()
        .join("_")
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || "#+-.:=@_/".contains(c) {
                c
            } else {
                '_'
            }
        })
        .collect()
}

// Link a block device and its partitions as /dev/disk/by-id/<id>[-partN].
fn link_disk(dev: &Path, id: &str) {
    let Some(name) = dev.file_name().map(|n| n.to_string_lossy().into_owned()) else {
        return;
    };
    let mut targets = vec![(name.clone(), String::new())];
    if let Ok(entries) = std::fs::read_dir(dev) {
        for entry in entries.flatten() {
            let part = entry.file_name().to_string_lossy().into_owned();
            if !part.starts_with(&name) {
                continue;
            }
            if let Ok(num) = std::fs::read_to_string(entry.path().join("partition")) {
                targets.push((part, format!("-part{}", num.trim())));
            }
        }
    }
    // IDs may contain "/", which udev turns into subdirectories.
    let up = "../".repeat(id.matches('/').count());
    for (target, suffix) in targets {
        let dst = format!("/dev/disk/by-id/{id}{suffix}");
        if let Some(parent) = Path::new(&dst).parent() {
            utils::do_mkdir_recursive(&parent.to_string_lossy());
        }
        match std::os::unix::fs::symlink(format!("../../{up}{target}"), &dst) {
            Ok(()) => (),
            Err(err) if err.kind() == io::ErrorKind::AlreadyExists => (),
            Err(err) => log!("failed to create symlink {}: {}", dst, err),
        }
    }
}

// Without udev nothing creates the /dev/disk/by-id links documented for
// --disk and --blk-disk, so do what udev's persistent storage rules do for
// the disks provided by virtme.
fn create_disk_links() {
    let Ok(entries) = std::fs::read_dir("/sys/block") else {
        return;
    };
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        let dev = entry.path();
        if name.starts_with("vd") {
            let Ok(serial) = std::fs::read_to_string(dev.join("serial")) else {
                continue;
            };
            if !serial.is_empty() {
                link_disk(&dev, &format!("virtio-{}", udev_id(&serial)));
            }
        } else if name.starts_with("sd") {
            let read = |attr: &str| std::fs::read(dev.join("device").join(attr)).ok();
            let (Some(vendor), Some(model), Some(page)) =
                (read("vendor"), read("model"), read("vpd_pg80"))
            else {
                continue;
            };
            let vendor = String::from_utf8_lossy(&vendor);
            if vendor.trim() != "virtme" || page.len() <= 4 {
                continue;
            }
            // Skip the 4-byte VPD page header.
            let id = format!(
                "0{} {} {}",
                vendor,
                String::from_utf8_lossy(&model),
                String::from_utf8_lossy(&page[4..])
            );
            link_disk(&dev, &format!("scsi-{}", udev_id(&id)));
        }
    }
}

fn get_guest_tools_dir() -> Option<String> {
    Some(
        env::current_exe()
            .ok()?
            .parent()?
            .parent()?
            .to_str()?
            .to_string(),
    )
}

fn _get_network_devices_from_entries(entries: std::fs::ReadDir) -> Vec<String> {
    let mut vec = Vec::new();

    // .flatten() ignores lines with reading errors
    for entry in entries.flatten() {
        let path = entry.path();
        if !path.is_dir() {
            continue;
        }
        if let Ok(net_entries) = std::fs::read_dir(path.join("net")) {
            // .flatten() ignores lines with reading errors
            if let Some(entry) = net_entries.flatten().next()
                && let Some(fname) = entry.path().file_name()
            {
                vec.push(fname.to_string_lossy().to_string());
            }
        }
    }
    vec
}

fn get_network_devices() -> Vec<String> {
    let devices = wait_for_network_devices(
        Path::new("/sys/bus/virtio/drivers/virtio_net"),
        Duration::from_secs(5),
    );
    if devices.is_empty() {
        log!("no virtio network interfaces found; check that virtio_net is loaded, skipping DHCP");
    }
    devices
}

fn wait_for_network_devices(virtio_net_dir: &Path, timeout: Duration) -> Vec<String> {
    let deadline = Instant::now() + timeout;
    loop {
        if let Ok(entries) = std::fs::read_dir(virtio_net_dir) {
            let devices = _get_network_devices_from_entries(entries);
            if !devices.is_empty() {
                return devices;
            }
        }
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            return Vec::new();
        }
        // Registration can precede device probing. Wait for an interface, but
        // never block boot indefinitely if the driver or device is missing.
        thread::sleep(remaining.min(Duration::from_millis(50)));
    }
}

fn proc_net_dev_lists(content: &str, name: &str) -> bool {
    // "  eth0: <counters>" for each listed interface; the two header lines
    // have no ":", so they never match.
    content
        .lines()
        .any(|line| line.split(':').next().map(str::trim) == Some(name))
}

fn wait_for_interface(proc_net_dev: &Path, name: &str, timeout: Duration) -> bool {
    wait_until(timeout, || {
        std::fs::read_to_string(proc_net_dev)
            .is_ok_and(|content| proc_net_dev_lists(&content, name))
    })
}

fn get_network_handle(
    network_dev: String,
    guest_tools_dir: Option<String>,
    busybox: String,
) -> Option<thread::JoinHandle<()>> {
    log!("setting up network device {}", network_dev);
    Some(thread::spawn(move || {
        // The interface shows in sysfs before the kernel lists it by name:
        // register_netdevice() adds its kobject before list_netdevice(). In
        // that window "ip link" and udhcpc fail with "No such device", and
        // the guest boots with no network. Wait until it is listed.
        if !wait_for_interface(
            Path::new("/proc/net/dev"),
            &network_dev,
            Duration::from_secs(5),
        ) {
            log!(
                "network device {} is not registered; skipping DHCP",
                network_dev
            );
            return;
        }
        utils::run_cmd("ip", &["link", "set", "dev", &network_dev, "up"]);
        let script = format!("{}/virtme-udhcpc-script", guest_tools_dir.unwrap());
        let mut args = vec![
            "udhcpc",
            "-i",
            &network_dev,
            "-n",
            "-q",
            "-f",
            "-s",
            &script,
        ];
        let hostname_opt_val;
        if let Ok(hostname) = env::var("virtme_hostname") {
            hostname_opt_val = format!("hostname:{}", hostname);
            args.extend(["-x", &hostname_opt_val]);
        }
        utils::run_cmd(&busybox, &args);
    }))
}

fn setup_network_lo() -> Option<thread::JoinHandle<()>> {
    Some(thread::spawn(move || {
        utils::run_cmd("ip", &["link", "set", "dev", "lo", "up"]);
    }))
}

fn setup_network() -> Vec<Option<thread::JoinHandle<()>>> {
    let mut vec = vec![setup_network_lo()];

    let cmdline = std::fs::read_to_string("/proc/cmdline").unwrap();
    if cmdline.contains("virtme.dhcp") {
        // Make sure all GIDs are allowed to create raw ICMP sockets (this allows to run ping as
        // regular user).
        if let Ok(mut file) = OpenOptions::new()
            .write(true)
            .open("/proc/sys/net/ipv4/ping_group_range")
        {
            let _ = file.write_all("0 2147483647".as_bytes());
        }

        let busybox = match find_busybox() {
            Some(path) => path,
            None => {
                log!("virtme-init: cannot find busybox (needed for udhcpc)");
                return vec;
            }
        };

        if let Some(guest_tools_dir) = get_guest_tools_dir() {
            for network_dev in get_network_devices() {
                vec.push(get_network_handle(
                    network_dev,
                    Some(guest_tools_dir.clone()),
                    busybox.clone(),
                ));
            }
        }
    }
    vec
}

fn extract_user_script(virtme_script: &str) -> Option<String> {
    let start_marker = "virtme.exec=`";
    let end_marker = '`';

    let (_before, remaining) = virtme_script.split_once(start_marker)?;
    let (encoded_cmd, _after) = remaining.split_once(end_marker)?;
    String::from_utf8(BASE64.decode(encoded_cmd).ok()?).ok()
}

/// Returns true if the script was run (and will poweroff), false if script I/O ports are missing.
// wait_for_child is used to wait for the script process.
#[allow(clippy::zombie_processes)]
fn run_user_script(uid: u32) -> bool {
    if env::var("virtme_no_udev").as_deref() == Ok("1") {
        wait_for_virtio_ports();
    }

    if !Path::new("/dev/virtio-ports/virtme.stdin").exists()
        || !Path::new("/dev/virtio-ports/virtme.stdout").exists()
        || !Path::new("/dev/virtio-ports/virtme.stderr").exists()
        || !Path::new("/dev/virtio-ports/virtme.dev_stdout").exists()
        || !Path::new("/dev/virtio-ports/virtme.dev_stderr").exists()
    {
        log!("virtme-init: cannot find script I/O ports; make sure virtio-serial is available",);
        return false;
    }
    {
        // Re-create stdout/stderr to connect to the virtio-serial ports.
        let io_files = [
            ("/dev/virtio-ports/virtme.ret", "/dev/virtme.ret"),
            ("/dev/virtio-ports/virtme.dev_stdin", "/dev/stdin"),
            ("/dev/virtio-ports/virtme.dev_stdout", "/dev/stdout"),
            ("/dev/virtio-ports/virtme.dev_stderr", "/dev/stderr"),
        ];
        for (src, dst) in &io_files {
            if !Path::new(src).exists() {
                continue;
            }
            if Path::new(dst).exists() {
                utils::do_unlink(dst);
            }
            utils::do_chown(src, uid, None).ok();
            utils::do_symlink(src, dst);
        }

        // Detach the process from the controlling terminal
        let open_tty = |path| {
            open(path, OFlag::O_RDWR, Mode::empty())
                .expect("failed to open console.")
                .into_raw_fd()
        };
        let tty_in = open_tty("/dev/virtio-ports/virtme.stdin");
        let tty_out = open_tty("/dev/virtio-ports/virtme.stdout");
        let tty_err = open_tty("/dev/virtio-ports/virtme.stderr");

        // Determine if we need to switch to a different user, or if we can run the script as root.
        let user = env::var("virtme_user").unwrap_or_else(|_| String::new());
        let (cmd, args) = if user.is_empty() {
            ("/bin/sh", vec![USER_SCRIPT])
        } else {
            ("su", vec!["-c", USER_SCRIPT, "--", user.as_str()])
        };
        clear_virtme_envs();
        log!("starting script");
        unsafe {
            let child = Command::new(cmd)
                .args(&args)
                .pre_exec(move || {
                    libc::setsid();
                    libc::close(libc::STDIN_FILENO);
                    libc::close(libc::STDOUT_FILENO);
                    libc::close(libc::STDERR_FILENO);
                    // Make stdin a controlling tty.
                    let stdin_fd = libc::dup2(tty_in, libc::STDIN_FILENO);
                    libc::ioctl(stdin_fd, libc::TIOCSCTTY, 1);
                    libc::dup2(tty_out, libc::STDOUT_FILENO);
                    libc::dup2(tty_err, libc::STDERR_FILENO);
                    libc::close(tty_in);
                    libc::close(tty_out);
                    libc::close(tty_err);
                    Ok(())
                })
                .spawn()
                .expect("Failed to start user script process");

            libc::close(tty_in);
            libc::close(tty_out);
            libc::close(tty_err);

            let ret = wait_for_child(child.id() as i32);

            // Channel the return code to the host via /dev/virtme.ret
            if let Ok(mut file) = OpenOptions::new().write(true).open("/dev/virtme.ret") {
                // Write the value of output.status.code() to the file
                if let Some(code) = ret {
                    file.write_all(code.to_string().as_bytes())
                        .expect("Failed to write to file");
                } else {
                    // Handle the case where the return code is None
                    file.write_all(b"-1").expect("Failed to write to file");
                }
            }
        }
        poweroff();
    }
    true
}

fn create_user_script(cmd: &str) {
    utils::create_file(USER_SCRIPT, 0o0755, cmd).expect("Failed to create virtme-script file");
}

/// Run the user script with stdin/stdout/stderr on the serial console.
/// Used when virtme.exec is set but script I/O virtio ports are not available (e.g. no PTS on host).
fn run_user_script_on_console(consdev: &str, uid: u32) {
    let flags = OFlag::O_RDWR;
    let mode = Mode::empty();
    let tty_fd = open(consdev, flags, mode)
        .expect("failed to open console for script")
        .into_raw_fd();

    utils::do_chown(consdev, uid, None).ok();

    let user = env::var("virtme_user").unwrap_or_else(|_| String::new());
    let (cmd, args) = if user.is_empty() {
        ("/bin/sh", vec![USER_SCRIPT])
    } else {
        ("su", vec!["-c", USER_SCRIPT, "--", user.as_str()])
    };

    clear_virtme_envs();
    log!("starting script (console fallback)");
    unsafe {
        let ret = Command::new(cmd)
            .args(&args)
            .pre_exec(move || {
                libc::setsid();
                libc::close(libc::STDIN_FILENO);
                libc::close(libc::STDOUT_FILENO);
                libc::close(libc::STDERR_FILENO);
                libc::dup2(tty_fd, libc::STDIN_FILENO);
                libc::ioctl(libc::STDIN_FILENO, libc::TIOCSCTTY, 1);
                libc::dup2(tty_fd, libc::STDOUT_FILENO);
                libc::dup2(tty_fd, libc::STDERR_FILENO);
                libc::close(tty_fd);
                Ok(())
            })
            .output()
            .expect("Failed to execute script on console");

        libc::close(tty_fd);

        if let Some(code) = ret.status.code() {
            log!("script exited with code {}", code);
            if let Ok(mut file) = OpenOptions::new()
                .write(true)
                .open("/dev/virtio-ports/virtme.ret")
            {
                let _ = file.write_all(code.to_string().as_bytes());
            }
        } else if let Ok(mut file) = OpenOptions::new()
            .write(true)
            .open("/dev/virtio-ports/virtme.ret")
        {
            let _ = file.write_all(b"-1");
        }
    }
    poweroff();
}

/// Returns true if we are in script mode but could not run the script (script I/O ports missing).
/// Caller should then run the script on the console and poweroff.
fn setup_user_script(uid: u32) -> bool {
    if let Ok(cmdline) = std::fs::read_to_string("/proc/cmdline")
        && let Some(cmd) = extract_user_script(&cmdline)
    {
        create_user_script(&cmd);
        if env::var("virtme_graphics").is_err() && !run_user_script(uid) {
            return true; // script mode but ports missing
        }
    }
    false
}

fn setup_root_home() {
    // Set up a basic environment (unless virtme-ng is running as root on the host)
    let home = if env::var("virtme_root_user").is_err() {
        utils::do_mkdir("/run/tmp/roothome");
        utils::do_mount("/run/tmp/roothome", "/root", "", libc::MS_BIND as usize, "");
        "/run/tmp/roothome"
    } else {
        "/root"
    };
    // SAFETY: only called after all the service threads have been joined. The only thread that
    // is still running is the vsock proxy (see setup_socat_console()), which doesn't read the
    // environment itself: it only spawns socat, and std serializes Command::spawn() with
    // set_var()/remove_var() via its internal environment lock.
    unsafe { env::set_var("HOME", home) };
}

fn clear_virtme_envs() {
    // Parameters that start with virtme_* shouldn't pollute the environment.
    for (key, _) in env::vars() {
        if key.starts_with("virtme_") {
            // SAFETY: only called after all the service threads have been joined. The only
            // thread that is still running is the vsock proxy (see setup_socat_console()),
            // which doesn't read the environment itself: it only spawns socat, and std
            // serializes Command::spawn() with set_var()/remove_var() via its internal
            // environment lock.
            unsafe { env::remove_var(key) };
        }
    }
}

// Redirect a file descriptor to another.
fn redirect_fd(src_fd: i32, dst_fd: i32) {
    unsafe {
        libc::dup2(src_fd, dst_fd);
    }
}

// Redirect stdout/stderr to a new console device.
fn redirect_console(consdev: &str) {
    let file = OpenOptions::new()
        .write(true)
        .open(consdev)
        .expect("Failed to open console device");

    let owned_fd = OwnedFd::from(file);
    let fd = owned_fd.as_raw_fd();

    let stdout = io::stdout();
    let handle = stdout.lock();
    let stdout_fd = handle.as_raw_fd();
    redirect_fd(fd, stdout_fd);

    let stderr = io::stderr();
    let handle = stderr.lock();
    let stderr_fd = handle.as_raw_fd();
    redirect_fd(fd, stderr_fd);
}

fn configure_terminal(consdev: &str, uid: u32) {
    // Set proper user ownership on the default console device
    utils::do_chown(consdev, uid, None).ok();

    // Redirect stdout/stderr to the new console device.
    redirect_console(consdev);

    if let Ok(params) = env::var("virtme_stty_con") {
        let output = Command::new("stty")
            .args(params.split_whitespace())
            .stdin(File::open(consdev).unwrap())
            .stdout(Stdio::inherit())
            .stderr(Stdio::inherit())
            .output();
        match output {
            Ok(output) => log!("{}", String::from_utf8_lossy(&output.stderr)),
            Err(e) => log!("WARNING: failed to run: stty (error: {})", e),
        }
    }
}

fn detach_from_terminal(tty_fd: libc::c_int) {
    // Detach the process from the controlling terminal
    unsafe {
        libc::setsid();
        libc::close(libc::STDIN_FILENO);
        libc::close(libc::STDOUT_FILENO);
        libc::close(libc::STDERR_FILENO);
        let stdin_fd = libc::dup2(tty_fd, libc::STDIN_FILENO);
        libc::ioctl(stdin_fd, libc::TIOCSCTTY, 1);
        libc::dup2(tty_fd, libc::STDOUT_FILENO);
        libc::dup2(tty_fd, libc::STDERR_FILENO);
        libc::close(tty_fd);
    }
}

// wait_for_child is used to wait for the shell command.
#[allow(clippy::zombie_processes)]
fn run_shell(tty_fd: libc::c_int, cmd: &str, args: &[&str]) {
    unsafe {
        let child = Command::new(cmd)
            .args(args)
            .pre_exec(move || {
                detach_from_terminal(tty_fd);
                Ok(())
            })
            .spawn()
            .expect("Failed to start shell session");
        libc::close(tty_fd);
        wait_for_child(child.id() as i32);
    }
}

fn run_user_gui(tty_fd: libc::c_int) {
    // Generate a bare minimum xinitrc
    let xinitrc = "/run/tmp/.xinitrc";

    // Check if we need to start the sound system.
    let mut pre_exec_cmd: String = String::new();
    if let Ok(cmdline) = std::fs::read_to_string("/proc/cmdline")
        && cmdline.contains("virtme.sound")
        && let Some(guest_tools_dir) = get_guest_tools_dir()
    {
        pre_exec_cmd = format!("{guest_tools_dir}/virtme-sound-script");
    }
    if let Err(err) = utils::create_file(
        xinitrc,
        0o0644,
        &format!("{pre_exec_cmd}\n/bin/bash {USER_SCRIPT}"),
    ) {
        log!("failed to generate {}: {}", xinitrc, err);
        return;
    }

    // Run graphical app using xinit directly
    let mut args = vec!["-l", "-c"];
    let storage;
    if let Ok(user) = env::var("virtme_user") {
        // Try to fix permissions on the virtual consoles, we are starting X
        // directly here so we may need extra permissions on the tty devices.
        utils::run_cmd("/bin/sh", &["-c", &format!("chown {user} /dev/char/*")]);

        // Clean up any previous X11 state.
        utils::run_cmd("/bin/sh", &["-c", "rm -f /tmp/.X11*/* /tmp/.X*-lock"]);

        // Start xinit directly.
        storage = format!("su -c 'xinit /run/tmp/.xinitrc' -- {user}");
        args.push(&storage);
    } else {
        args.push("xinit /run/tmp/.xinitrc");
    }
    run_shell(tty_fd, "/bin/sh", &args);
}

fn init_xdg_runtime_dir(uid: u32) {
    // $XDG_RUNTIME_DIR defines the base directory relative to which user-specific non-essential
    // runtime files and other file objects (such as sockets, named pipes, ...) should be stored.
    let dir = format!("/run/user/{uid}");
    utils::do_mkdir(&dir);
    utils::do_chown(&dir, uid, None).ok();
    // SAFETY: only called after all the service threads have been joined. The only thread that
    // is still running is the vsock proxy (see setup_socat_console()), which doesn't read the
    // environment itself: it only spawns socat, and std serializes Command::spawn() with
    // set_var()/remove_var() via its internal environment lock.
    unsafe { env::set_var("XDG_RUNTIME_DIR", dir) };
}

fn run_user_shell(tty_fd: libc::c_int) {
    let mut args = vec![];

    // Check if a shell override is defined.
    let shell = env::var("virtme_shell").unwrap_or_else(|_| String::new());
    if !shell.is_empty() {
        args.extend(["-s", &shell]);
    }

    let user = env::var("virtme_user").unwrap_or_else(|_| String::new());
    if !user.is_empty() {
        args.extend(["--", &user]);
    }

    print_logo();
    run_shell(tty_fd, "su", &args);
}

fn run_user_session(consdev: &str) {
    let flags = OFlag::O_RDWR | OFlag::O_NONBLOCK;
    let mode = Mode::empty();
    let tty_fd = open(consdev, flags, mode)
        .expect("failed to open console")
        .into_raw_fd();

    if env::var("virtme_graphics").is_ok() {
        run_user_gui(tty_fd);
    } else {
        run_user_shell(tty_fd);
    }
}

fn setup_user_session() {
    let uid = match env::var("virtme_user") {
        Ok(ref user) => match utils::get_user_id(user) {
            Some(id) => id,
            None => {
                log!("user '{}' not found in guest, falling back to root", user);
                // SAFETY: only called after all the service threads have been joined. The only
                // thread that is still running is the vsock proxy (see setup_socat_console()),
                // which doesn't read the environment itself: it only spawns socat, and std
                // serializes Command::spawn() with set_var()/remove_var() via its internal
                // environment lock.
                unsafe { env::remove_var("virtme_user") };
                0
            }
        },
        Err(_) => 0,
    };

    init_xdg_runtime_dir(uid);
    setup_root_home();

    let consdev = if let Some(console) = get_active_console() {
        console
    } else {
        log!("failed to determine console");
        let err = Command::new("/bin/sh").arg("-l").exec();
        log!("failed to exec /bin/sh: {}", err);
        return;
    };

    if setup_user_script(uid) {
        // Script mode but script I/O ports were missing; run script on console and exit.
        run_user_script_on_console(consdev.as_str(), uid);
    }

    configure_terminal(consdev.as_str(), uid);

    log!("initialization done");

    run_user_session(consdev.as_str());
}

fn run_sshd() {
    if let Ok(cmdline) = std::fs::read_to_string("/proc/cmdline")
        && cmdline.contains("virtme.ssh")
        && let Some(guest_tools_dir) = get_guest_tools_dir()
    {
        utils::run_cmd(format!("{guest_tools_dir}/virtme-sshd-script"), &[]);
    }
}

fn run_snapd() {
    if let Ok(cmdline) = std::fs::read_to_string("/proc/cmdline")
        && cmdline.contains("virtme.snapd")
    {
        // If snapd is present in the system try to start it, to properly support snaps.
        let snapd_bin = "/usr/lib/snapd/snapd";
        if !Path::new(snapd_bin).exists() {
            return;
        }
        let snapd_state = "/var/lib/snapd/state.json";
        if !Path::new(snapd_state).exists() {
            return;
        }
        if let Some(guest_tools_dir) = get_guest_tools_dir() {
            utils::run_cmd(format!("{guest_tools_dir}/virtme-snapd-script"), &[]);
        }
        Command::new(snapd_bin)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .ok();
        let snapd_apparmor_bin = "/usr/lib/snapd/snapd-apparmor";
        if Path::new(snapd_apparmor_bin).exists() {
            Command::new(snapd_apparmor_bin)
                .arg("start")
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .output()
                .ok();
        }
    }
}

fn extract_vsock_exec(cmdline: &str) -> Option<String> {
    let start_marker = "virtme.vsockexec=`";
    let end_marker = '`';

    let (_before, remaining) = cmdline.split_once(start_marker)?;
    let (encoded_cmd, _after) = remaining.split_once(end_marker)?;
    Some(encoded_cmd.to_string())
}

fn setup_socat_console() {
    if let Ok(cmdline) = std::fs::read_to_string("/proc/cmdline")
        && let Some(exec) = extract_vsock_exec(&cmdline)
    {
        // Read the environment here: this thread is never joined and keeps running while the user
        // session modifies the environment (see the SAFETY comments on env::set_var() and
        // env::remove_var()), so it must not read the environment itself.
        let key = "virtme_vsockmount";
        let mount = env::var(key).ok().map(|path| {
            let fstype = env::var(format!("{key}_fstype")).unwrap_or_else(|_| "9p".to_string());
            let access = env::var(format!("{key}_access")).unwrap_or_else(|_| "ro".to_string());
            (path, fstype, access)
        });
        thread::spawn(move || {
            log!("setting up vsock proxy executing {}", exec);
            if let Some((path, fstype, access)) = mount {
                utils::do_mkdir(&path);
                mount_hostfs(&key.replace('_', "."), &path, &fstype, &access);
            }

            let from = "VSOCK-LISTEN:1024,reuseaddr,fork";
            let to = format!("EXEC:\"{exec}\",pty,stderr,setsid,sigint,sane,echo=0");
            let args = vec![from, &to];
            utils::run_cmd("socat", &args);
        });
    }
}

fn run_misc_services() -> thread::JoinHandle<()> {
    thread::spawn(|| {
        symlink_fds();
        mount_virtme_initmounts();
        fix_packaging_files();
        override_system_files();
        run_sshd();
        run_snapd();
    })
}

fn print_logo() {
    let logo = r"
          _      _
   __   _(_)_ __| |_ _ __ ___   ___       _ __   __ _
   \ \ / / |  __| __|  _   _ \ / _ \_____|  _ \ / _  |
    \ V /| | |  | |_| | | | | |  __/_____| | | | (_| |
     \_/ |_|_|   \__|_| |_| |_|\___|     |_| |_|\__  |
                                                |___/";
    println!("{}", logo.trim_start_matches('\n'));
    println!("   kernel version: {}", get_kernel_version(true));
    println!("   (CTRL+d to exit)\n");
}

fn main() {
    // Basic system initialization (order is important here).
    configure_environment();
    mount_kernel_filesystems();
    configure_hostname();
    mount_cgroupfs();
    configure_limits();
    mount_virtme_overlays();
    mount_sys_filesystems();
    mount_kernel_modules();
    run_systemd_tmpfiles();
    log!("basic initialization done");

    // Service running in the background for later
    setup_socat_console();

    // Service initialization (some services can be parallelized here).
    let mut handles = vec![run_udevd(), Some(run_misc_services())];
    handles.append(&mut setup_network());

    // Wait for the completion of the detached services.
    for handle in handles.into_iter().flatten() {
        handle.join().unwrap();
    }

    // Start user session (batch or interactive).
    set_cwd();
    setup_user_session();

    // Shutdown the system.
    poweroff();
}
