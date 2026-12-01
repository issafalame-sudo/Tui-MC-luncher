//! Platform information from lightweight native sources only: `/proc`,
//! `/sys`, `/etc/os-release` and `statvfs`. No subprocess is started; values
//! that cannot be read are `None` ("unavailable"), never guessed. Java
//! runtimes and a real sandbox probe are opt-in (they start processes).
use serde::Serialize;
use std::path::Path;

#[derive(Debug, Serialize)]
pub struct Gpu {
    /// PCI vendor id, e.g. `0x10de`.
    pub vendor_id: Option<String>,
    pub vendor: Option<&'static str>,
    pub device_id: Option<String>,
    /// Kernel driver bound to the device (`amdgpu`, `i915`, `nvidia`, …).
    pub driver: Option<String>,
    pub driver_version: Option<String>,
    pub card: String,
    /// Names from the local PCI ID database (hwdata `pci.ids`), when present.
    pub vendor_name: Option<String>,
    pub device_name: Option<String>,
}
#[derive(Debug, Serialize)]
pub struct Disk {
    pub path: String,
    pub available_bytes: Option<u64>,
    pub total_bytes: Option<u64>,
}
#[derive(Debug, Serialize)]
pub struct SandboxSupport {
    pub bwrap: bool,
    pub prlimit: bool,
    /// `/proc/sys/user/max_user_namespaces` > 0, when readable.
    pub user_namespaces: Option<bool>,
    /// Debian/Ubuntu `kernel.unprivileged_userns_clone`, when present.
    pub unprivileged_userns_clone: Option<bool>,
    /// Result of a real bubblewrap probe (only with `--probe`).
    pub probe: Option<Result<(), String>>,
}
#[derive(Debug, Serialize)]
pub struct SystemInfo {
    pub os: &'static str,
    pub architecture: &'static str,
    pub available_parallelism: Option<usize>,
    pub distribution: Option<String>,
    pub distribution_id: Option<String>,
    pub kernel: Option<String>,
    pub cpu_model: Option<String>,
    pub logical_cpus: Option<usize>,
    pub physical_cores: Option<usize>,
    pub memory_total_bytes: Option<u64>,
    pub memory_available_bytes: Option<u64>,
    pub gpus: Vec<Gpu>,
    pub session_type: Option<String>,
    pub desktop: Option<String>,
    pub disks: Vec<Disk>,
    pub sandbox: SandboxSupport,
    pub zlib_ng: Option<String>,
}

fn read_small(path: &Path) -> Option<String> {
    let f = std::fs::File::open(path).ok()?;
    let mut s = String::new();
    std::io::Read::read_to_string(&mut std::io::Read::take(f, 1024 * 1024), &mut s).ok()?;
    Some(s)
}
fn clean(s: &str) -> String {
    s.trim()
        .chars()
        .filter(|c| !c.is_control())
        .take(256)
        .collect()
}

/// Parse `/proc/cpuinfo`: model, logical count and unique physical cores.
pub fn parse_cpuinfo(text: &str) -> (Option<String>, Option<usize>, Option<usize>) {
    let mut model = None;
    let mut logical = 0;
    let mut cores = std::collections::BTreeSet::new();
    let mut physical = None;
    for block in text.split("\n\n") {
        let mut core = None;
        for line in block.lines() {
            let Some((k, v)) = line.split_once(':') else {
                continue;
            };
            match k.trim() {
                "processor" => logical += 1,
                "model name" | "Model" | "cpu model" if model.is_none() => model = Some(clean(v)),
                "physical id" => physical = Some(v.trim().to_owned()),
                "core id" => core = Some(v.trim().to_owned()),
                _ => {}
            }
        }
        if let Some(c) = core {
            cores.insert((physical.clone().unwrap_or_default(), c));
        }
    }
    (
        model,
        (logical > 0).then_some(logical),
        (!cores.is_empty()).then_some(cores.len()),
    )
}
/// `/proc/meminfo` total and available bytes.
pub fn parse_meminfo(text: &str) -> (Option<u64>, Option<u64>) {
    let get = |key: &str| {
        text.lines()
            .find_map(|l| l.strip_prefix(key))
            .and_then(|v| v.trim().trim_end_matches("kB").trim().parse::<u64>().ok())
            .map(|kib| kib * 1024)
    };
    (get("MemTotal:"), get("MemAvailable:"))
}
/// `/etc/os-release` PRETTY_NAME and ID.
pub fn parse_os_release(text: &str) -> (Option<String>, Option<String>) {
    let get = |key: &str| {
        text.lines()
            .find_map(|l| l.strip_prefix(key))
            .map(|v| clean(v.trim_matches('"')))
    };
    (get("PRETTY_NAME="), get("ID="))
}
fn vendor(id: &str) -> Option<&'static str> {
    match id {
        "0x10de" => Some("NVIDIA"),
        "0x1002" => Some("AMD"),
        "0x8086" => Some("Intel"),
        "0x1af4" => Some("Red Hat (virtio)"),
        "0x15ad" => Some("VMware"),
        _ => None,
    }
}
/// The dotted version in the first line of `/proc/driver/nvidia/version`.
pub fn nvidia_version(line: &str) -> Option<String> {
    line.split_whitespace()
        .find(|w| {
            w.split('.').count() >= 2
                && w.split('.')
                    .all(|p| !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit()))
        })
        .map(str::to_owned)
}
const PCI_IDS: &[&str] = &[
    "/usr/share/hwdata/pci.ids",
    "/usr/share/misc/pci.ids",
    "/usr/share/pci.ids",
];

/// Resolve `(vendor, device)` names from a `pci.ids` text, streaming lines.
/// Vendor lines are `vvvv  Name`; device lines are `\tdddd  Name`.
pub fn pci_names(text: &str, vendor: &str, device: &str) -> (Option<String>, Option<String>) {
    let (vendor, device) = (
        vendor.trim_start_matches("0x").to_ascii_lowercase(),
        device.trim_start_matches("0x").to_ascii_lowercase(),
    );
    let mut vendor_name = None;
    for line in text.lines() {
        if line.starts_with('#') || line.is_empty() {
            continue;
        }
        if !line.starts_with('\t') {
            if vendor_name.is_some() {
                break; // next vendor: device not listed
            }
            if line.len() > 6 && line[..4].eq_ignore_ascii_case(&vendor) && &line[4..6] == "  " {
                vendor_name = Some(clean(&line[6..]));
            }
            continue;
        }
        if vendor_name.is_some() && !line.starts_with("\t\t") {
            let l = &line[1..];
            if l.len() > 6 && l[..4].eq_ignore_ascii_case(&device) && &l[4..6] == "  " {
                return (vendor_name, Some(clean(&l[6..])));
            }
        }
    }
    (vendor_name, None)
}
fn pci_database() -> Option<String> {
    PCI_IDS.iter().find_map(|p| {
        let f = std::fs::File::open(p).ok()?;
        let mut s = String::new();
        std::io::Read::read_to_string(&mut std::io::Read::take(f, 8 * 1024 * 1024), &mut s).ok()?;
        Some(s)
    })
}

fn gpus() -> Vec<Gpu> {
    let mut out = Vec::new();
    let Ok(entries) = std::fs::read_dir("/sys/class/drm") else {
        return out;
    };
    let mut cards: Vec<String> = entries
        .filter_map(|e| e.ok()?.file_name().into_string().ok())
        .filter(|n| n.starts_with("card") && !n.contains('-'))
        .collect();
    cards.sort();
    for card in cards {
        let dev = Path::new("/sys/class/drm").join(&card).join("device");
        let vendor_id = read_small(&dev.join("vendor")).map(|s| clean(&s));
        let driver = std::fs::read_link(dev.join("driver"))
            .ok()
            .and_then(|p| p.file_name().map(|n| n.to_string_lossy().into_owned()));
        let driver_version = match driver.as_deref() {
            Some("nvidia") => read_small(Path::new("/proc/driver/nvidia/version"))
                .and_then(|t| t.lines().next().and_then(nvidia_version)),
            Some(d) => {
                read_small(&Path::new("/sys/module").join(d).join("version")).map(|s| clean(&s))
            }
            None => None,
        };
        out.push(Gpu {
            vendor_name: None,
            device_name: None,
            vendor: vendor_id.as_deref().and_then(vendor),
            vendor_id,
            device_id: read_small(&dev.join("device")).map(|s| clean(&s)),
            driver,
            driver_version,
            card,
        });
    }
    if !out.is_empty()
        && let Some(db) = pci_database()
    {
        for g in &mut out {
            if let (Some(v), Some(d)) = (&g.vendor_id, &g.device_id) {
                (g.vendor_name, g.device_name) = pci_names(&db, v, d);
            }
        }
    }
    out
}
/// Free bytes on the filesystem holding `path` (or its nearest existing
/// ancestor); `None` where unavailable (non-Unix, or unreadable).
pub fn free_space(path: &Path) -> Option<u64> {
    let mut p = path;
    while !p.exists() {
        p = p.parent()?;
    }
    disk(p).available_bytes
}
fn disk(path: &Path) -> Disk {
    #[cfg(unix)]
    let (available, total) = match rustix::fs::statvfs(path) {
        Ok(s) => (
            Some(s.f_bavail.saturating_mul(s.f_frsize)),
            Some(s.f_blocks.saturating_mul(s.f_frsize)),
        ),
        Err(_) => (None, None),
    };
    #[cfg(not(unix))]
    let (available, total) = (None, None);
    Disk {
        path: path.display().to_string(),
        available_bytes: available,
        total_bytes: total,
    }
}

impl SystemInfo {
    /// `data_dirs` are reported for free space (the nearest existing ancestor).
    pub fn detect_with(data_dirs: &[&Path]) -> Self {
        let (cpu_model, logical, physical) = read_small(Path::new("/proc/cpuinfo"))
            .map(|t| parse_cpuinfo(&t))
            .unwrap_or_default();
        let (total, available) = read_small(Path::new("/proc/meminfo"))
            .map(|t| parse_meminfo(&t))
            .unwrap_or_default();
        let (distribution, distribution_id) = read_small(Path::new("/etc/os-release"))
            .map(|t| parse_os_release(&t))
            .unwrap_or_default();
        let env = |k: &str| {
            std::env::var(k)
                .ok()
                .map(|v| clean(&v))
                .filter(|v| !v.is_empty())
        };
        let session_type = env("XDG_SESSION_TYPE").or_else(|| {
            if std::env::var_os("WAYLAND_DISPLAY").is_some() {
                Some("wayland".into())
            } else if std::env::var_os("DISPLAY").is_some() {
                Some("x11".into())
            } else {
                None
            }
        });
        let mut disks = Vec::new();
        for d in data_dirs {
            let mut p = d.to_path_buf();
            while !p.exists() {
                if !p.pop() {
                    break;
                }
            }
            if !disks
                .iter()
                .any(|x: &Disk| x.path == p.display().to_string())
                && p.exists()
            {
                disks.push(disk(&p));
            }
        }
        let flag = |p: &str| read_small(Path::new(p)).and_then(|v| v.trim().parse::<u64>().ok());
        Self {
            os: std::env::consts::OS,
            architecture: std::env::consts::ARCH,
            available_parallelism: std::thread::available_parallelism().ok().map(usize::from),
            distribution,
            distribution_id,
            kernel: read_small(Path::new("/proc/sys/kernel/osrelease")).map(|s| clean(&s)),
            cpu_model,
            logical_cpus: logical,
            physical_cores: physical,
            memory_total_bytes: total,
            memory_available_bytes: available,
            gpus: gpus(),
            session_type,
            desktop: env("XDG_CURRENT_DESKTOP"),
            disks,
            sandbox: SandboxSupport {
                bwrap: Path::new("/usr/bin/bwrap").is_file(),
                prlimit: Path::new("/usr/bin/prlimit").is_file(),
                user_namespaces: flag("/proc/sys/user/max_user_namespaces").map(|n| n > 0),
                unprivileged_userns_clone: flag("/proc/sys/kernel/unprivileged_userns_clone")
                    .map(|n| n > 0),
                probe: None,
            },
            zlib_ng: crate::zlib::system_zlib_ng().map(|p| p.display().to_string()),
        }
    }
    pub fn detect() -> Self {
        Self::detect_with(&[])
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn parses_proc_and_os_release_formats() {
        let cpu = "processor\t: 0\nmodel name\t: Test CPU 9000\nphysical id\t: 0\ncore id\t: 0\n\nprocessor\t: 1\nmodel name\t: Test CPU 9000\nphysical id\t: 0\ncore id\t: 0\n\nprocessor\t: 2\nphysical id\t: 0\ncore id\t: 1\n";
        assert_eq!(
            parse_cpuinfo(cpu),
            (Some("Test CPU 9000".into()), Some(3), Some(2))
        );
        assert_eq!(
            parse_cpuinfo("processor : 0\n"),
            (None, Some(1), None),
            "no topology → unavailable, not guessed"
        );
        assert_eq!(
            parse_meminfo("MemTotal:       16384 kB\nMemAvailable:    8192 kB\n"),
            (Some(16_777_216), Some(8_388_608))
        );
        assert_eq!(parse_meminfo(""), (None, None));
        assert_eq!(
            parse_os_release("NAME=\"Fedora\"\nPRETTY_NAME=\"Fedora Linux 44\"\nID=fedora\n"),
            (Some("Fedora Linux 44".into()), Some("fedora".into()))
        );
        assert_eq!(nvidia_version("NVRM version: NVIDIA UNIX Open Kernel Module for x86_64  555.12.34  Release Build  (dvs@x)  Mon Jan  1 00:00:00 UTC 2024").as_deref(), Some("555.12.34"));
        let db = "# comment\n10de  NVIDIA Corporation\n\t1234  Example GPU [Synthetic 100]\n\t\t1043 8888  Subsystem\n1002  Advanced Micro Devices, Inc. [AMD/ATI]\n\t1234  Not NVIDIA\n";
        assert_eq!(
            pci_names(db, "0x10de", "0x1234"),
            (
                Some("NVIDIA Corporation".into()),
                Some("Example GPU [Synthetic 100]".into())
            )
        );
        assert_eq!(
            pci_names(db, "0x10de", "0x9999"),
            (Some("NVIDIA Corporation".into()), None)
        );
        assert_eq!(pci_names(db, "0xffff", "0x2882"), (None, None));
        let live = SystemInfo::detect_with(&[Path::new("/nonexistent/prism/child")]);
        assert!(live.disks.iter().all(|d| d.path == "/"));
    }
}
