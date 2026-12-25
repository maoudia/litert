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
    /// The Neural Engine is powered, by this app or another. macOS says no
    /// more than that without admin rights.
    pub npu_busy: Option<bool>,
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

#[cfg(any(test, target_os = "macos"))]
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

#[cfg(any(test, target_os = "macos"))]
/// The first `"key"=number` in `ioreg` output.
fn ioreg_number(ioreg: &str, key: &str) -> Option<u64> {
    let rest = ioreg.split_once(&format!("\"{key}\"="))?.1;
    let digits: String = rest.chars().take_while(char::is_ascii_digit).collect();
    digits.parse().ok()
}

/// How [`Readings::npu_busy`] reads on screen.
pub fn npu_state(busy: bool) -> &'static str {
    if busy { "active" } else { "idle" }
}

#[cfg(any(test, target_os = "macos"))]
/// Whether the Neural Engine's driver says it is powered.
fn npu_powered(ioreg: &str) -> Option<bool> {
    ioreg_number(ioreg, "CurrentPowerState").map(|state| state > 0)
}

#[cfg(any(test, target_os = "macos"))]
/// `ps` gives one percentage per process, where 100 is one core.
fn cpu_percent(ps: &str, cores: usize) -> u64 {
    let total: f64 = ps
        .lines()
        .filter_map(|l| l.trim().parse::<f64>().ok())
        .sum();
    (total / cores.max(1) as f64).round().min(100.) as u64
}

#[cfg(target_os = "macos")]
fn host(r: &mut Readings) {
    r.ram_total = output("sysctl", &["-n", "hw.memsize"]).and_then(|s| s.trim().parse().ok());
    r.ram_used = output("vm_stat", &[]).and_then(|s| used_memory(&s));
    let gpu = output("ioreg", &["-r", "-d", "1", "-c", "IOAccelerator"]).unwrap_or_default();
    r.gpu_percent = ioreg_number(&gpu, "Device Utilization %");
    r.gpu_bytes = ioreg_number(&gpu, "In use system memory");
    r.npu_busy =
        output("ioreg", &["-r", "-d", "1", "-c", "H11ANEIn", "-w0"]).and_then(|s| npu_powered(&s));
    r.cpu_percent = output("ps", &["-A", "-o", "%cpu="]).map(|s| {
        cpu_percent(
            &s,
            std::thread::available_parallelism().map_or(1, |n| n.get()),
        )
    });
    r.milliwatts = output("ioreg", &["-rw0", "-c", "AppleSmartBattery"]).and_then(|s| power(&s));
}

// The other platforms have no unprivileged source for these yet.
#[cfg(not(target_os = "macos"))]
fn host(_: &mut Readings) {}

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
    host(&mut r);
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

/// The power drawn, in milliwatts; a battery that reports none says zero.
#[cfg(target_os = "macos")]
fn power(ioreg: &str) -> Option<u64> {
    ioreg_number(ioreg, "SystemLoad").filter(|mw| *mw > 0)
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
        assert_eq!([npu_state(true), npu_state(false)], ["active", "idle"]);
        let power = |state| npu_powered(&format!("{{\"CurrentPowerState\"={state},\"x\"=1}}"));
        assert_eq!([power(0), power(1)], [Some(false), Some(true)]);
        assert_eq!(npu_powered("no such driver"), None);
        assert_eq!(gigabytes(3 << 30), "3.0 GB");
    }
}

#[cfg(test)]
mod reading_tests {
    use super::*;
    #[cfg(target_os = "macos")]
    #[test]
    fn a_battery_that_draws_nothing_reports_no_power() {
        assert_eq!(power("\"SystemLoad\"=0"), None);
        assert_eq!(power("\"SystemLoad\"=1"), Some(1));
    }

    #[test]
    fn a_live_process_and_the_host_are_read() {
        #[cfg_attr(not(unix), allow(unused_variables))]
        let r = read(Some(std::process::id()));
        #[cfg(unix)]
        {
            assert!(r.server_bytes.unwrap() > 1 << 20);
            assert!(r.uptime.unwrap().contains(':'));
        }
        #[cfg(target_os = "macos")]
        {
            assert!(r.ram_used.unwrap() < r.ram_total.unwrap());
            assert!(r.cpu_percent.unwrap() <= 100);
        }
        assert_eq!(read(None).server_bytes, None);
        assert_eq!(output("false", &[]), None);
    }

    #[test]
    fn sizes_switch_unit_at_one_gigabyte() {
        assert_eq!(gigabytes(512 << 20), "512 MB");
        assert_eq!(gigabytes(1 << 30), "1.0 GB");
    }

    #[test]
    fn unreadable_reports_give_nothing() {
        assert_eq!(used_memory("page size of x bytes"), None);
        assert_eq!(used_memory("page size of "), None);
        assert_eq!(used_memory("page size of 4096 bytes"), None);
        assert_eq!(ioreg_number("{}", "SystemLoad"), None);
        assert_eq!(cpu_percent("900\nnot a number\n", 0), 100);
    }
}
