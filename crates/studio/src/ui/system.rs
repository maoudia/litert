//! Host and server process readings for the Status page. Anything the
//! platform cannot answer stays `None` and renders as a dash.

use std::process::Command;

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Readings {
    /// Resident memory of the server process, in bytes.
    pub server_bytes: Option<u64>,
    /// `ps` elapsed time, `[[dd-]hh:]mm:ss`.
    pub uptime: Option<String>,
    pub ram_used: Option<u64>,
    pub ram_total: Option<u64>,
    pub gpu_percent: Option<u64>,
    /// Unified memory the GPU has in use, in bytes.
    pub gpu_bytes: Option<u64>,
    /// All processes, as a share of all cores.
    pub cpu_percent: Option<u64>,
    /// Whole computer; only laptops report it without admin rights.
    pub milliwatts: Option<u64>,
}

fn output(program: &str, args: &[&str]) -> Option<String> {
    let out = Command::new(program).args(args).output().ok()?;
    out.status
        .success()
        .then(|| String::from_utf8_lossy(&out.stdout).into_owned())
}

/// Active + wired + compressed pages, the way Activity Monitor adds them.
fn used_memory(vm_stat: &str) -> Option<u64> {
    let page: u64 = vm_stat
        .split_once("page size of ")?
        .1
        .split_whitespace()
        .next()?
        .parse()
        .ok()?;
    let pages = |name: &str| -> Option<u64> {
        let line = vm_stat.lines().find(|l| l.starts_with(name))?;
        line.rsplit(' ').next()?.trim_end_matches('.').parse().ok()
    };
    Some(
        (pages("Pages active")?
            + pages("Pages wired down")?
            + pages("Pages occupied by compressor")?)
            * page,
    )
}

/// The first `"key"=number` in `ioreg` output.
fn ioreg_number(ioreg: &str, key: &str) -> Option<u64> {
    let rest = ioreg.split_once(&format!("\"{key}\"="))?.1;
    rest.split(|c: char| !c.is_ascii_digit())
        .next()?
        .parse()
        .ok()
}

/// `ps` gives one percentage per process, where 100 is one core.
fn cpu_percent(ps: &str, cores: usize) -> u64 {
    let total: f64 = ps
        .lines()
        .filter_map(|l| l.trim().parse::<f64>().ok())
        .sum();
    (total / cores.max(1) as f64).round().min(100.) as u64
}

pub fn read(pid: Option<u32>) -> Readings {
    let mut r = Readings::default();
    if let Some(line) = pid.and_then(|p| output("ps", &["-o", "rss=,etime=", "-p", &p.to_string()]))
    {
        let mut parts = line.split_whitespace();
        r.server_bytes = parts
            .next()
            .and_then(|k| k.parse::<u64>().ok())
            .map(|k| k * 1024);
        r.uptime = parts.next().map(String::from);
    }
    if cfg!(target_os = "macos") {
        r.ram_total = output("sysctl", &["-n", "hw.memsize"]).and_then(|s| s.trim().parse().ok());
        r.ram_used = output("vm_stat", &[]).and_then(|s| used_memory(&s));
        if let Some(gpu) = output("ioreg", &["-r", "-d", "1", "-c", "IOAccelerator"]) {
            r.gpu_percent = ioreg_number(&gpu, "Device Utilization %");
            r.gpu_bytes = ioreg_number(&gpu, "In use system memory");
        }
        r.cpu_percent = output("ps", &["-A", "-o", "%cpu="]).map(|s| {
            cpu_percent(
                &s,
                std::thread::available_parallelism().map_or(1, |n| n.get()),
            )
        });
        r.milliwatts = output("ioreg", &["-rw0", "-c", "AppleSmartBattery"])
            .and_then(|s| ioreg_number(&s, "SystemLoad"))
            .filter(|mw| *mw > 0);
    }
    r
}

pub fn gigabytes(bytes: u64) -> String {
    let gb = bytes as f64 / (1u64 << 30) as f64;
    if gb < 1. {
        format!("{:.0} MB", gb * 1024.)
    } else {
        format!("{gb:.1} GB")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_macos_readings() {
        let vm = "Mach Virtual Memory Statistics: (page size of 16384 bytes)\n\
                  Pages free: 10.\nPages active:   100.\nPages wired down:  50.\n\
                  Pages occupied by compressor:  10.\n";
        assert_eq!(used_memory(vm), Some(160 * 16384));
        assert_eq!(
            ioreg_number(
                "{\"Device Utilization %\"=11,\"x\"=2}",
                "Device Utilization %"
            ),
            Some(11)
        );
        assert_eq!(cpu_percent(" 150.0\n  50.0\n", 4), 50);
        assert_eq!(gigabytes(3 << 30), "3.0 GB");
    }
}
